//! Finding and stopping background commands, which neither harness does for us.
//!
//! Claude Code gives no way to stop one that leaves its subagents stoppable too,
//! but each command runs in a process group of its own and writes to an output
//! file, so whoever writes it can be found.
//!
//! OpenCode reports no exit at all, and writes the file itself. Its commands are
//! found among the descendants of the agent: a `sh -c` of the command, or what
//! that shell became, leading a process group of its own.

use std::path::Path;

/// One line of `ps`.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Proc {
    pid: i32,
    parent: i32,
    group: i32,
    /// When it started, which with the id names it for good.
    started: String,
    command: String,
}

/// A process that was proven to be a command the agent started.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Shell {
    pid: i32,
    started: String,
}

/// The running processes; empty when they cannot be listed.
pub(super) fn snapshot() -> Vec<Proc> {
    let run = |ps: &str| {
        std::process::Command::new(ps)
            .args(["-A", "-ww", "-o", "pid=,ppid=,pgid=,stat=,lstart=,command="])
            .env("LC_ALL", "C")
            .output()
    };
    let Ok(out) = run("/bin/ps").or_else(|_| run("ps")) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(parse)
        .collect()
}

fn parse(line: &str) -> Option<Proc> {
    let mut rest = line;
    let mut field = || {
        let (field, after) = rest.trim_start().split_once(char::is_whitespace)?;
        rest = after;
        Some(field)
    };
    let pid = field()?.parse().ok()?;
    let parent = field()?.parse().ok()?;
    let group = field()?.parse().ok()?;
    // A zombie has ended.
    if field()?.starts_with('Z') {
        return None;
    }
    let started = [field()?, field()?, field()?, field()?, field()?].join(" ");
    Some(Proc {
        pid,
        parent,
        group,
        started,
        command: rest.trim().to_owned(),
    })
}

fn descends(processes: &[Proc], mut pid: i32, from: i32) -> bool {
    // Bounded, in case the listing has a loop in it.
    for _ in 0..64 {
        match processes.iter().find(|p| p.pid == pid) {
            Some(p) if p.parent == from => return true,
            Some(p) if p.parent > 1 => pid = p.parent,
            _ => break,
        }
    }
    false
}

/// Quoting is gone from a process's arguments, so compare without it.
fn bare(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A simple command without what a shell takes out of its arguments.
fn words(command: &str) -> String {
    let mut words = Vec::new();
    let mut skip = false;
    for word in command.split_whitespace() {
        if std::mem::take(&mut skip) {
            continue;
        }
        let redirect = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&');
        if redirect.starts_with(['>', '<']) {
            // `> file` as two words.
            skip = redirect.trim_start_matches(['>', '<']).is_empty();
            continue;
        }
        if words.is_empty()
            && word
                .split_once('=')
                .is_some_and(|(name, _)| !name.is_empty())
        {
            continue;
        }
        words.push(word);
    }
    bare(&words.join(" "))
}

/// The newest process under `agent` that runs `command` and is not `taken`.
pub(super) fn find_shell(
    processes: &[Proc],
    agent: i32,
    command: &str,
    taken: &[Shell],
) -> Option<Shell> {
    let (whole, simple) = (bare(command), words(command));
    if whole.is_empty() {
        return None;
    }
    let runs = |line: &str| {
        let line = bare(line);
        line.ends_with(&format!(" -c {whole}")) || line == simple
    };
    processes
        .iter()
        .filter(|p| p.group == p.pid && p.pid != agent && runs(&p.command))
        .filter(|p| !taken.iter().any(|t| t.pid == p.pid))
        .filter(|p| descends(processes, p.pid, agent))
        .max_by_key(|p| p.pid)
        .map(|p| Shell {
            pid: p.pid,
            started: p.started.clone(),
        })
}

/// Whether it still runs. A listing that failed says nothing.
pub(super) fn alive(processes: &[Proc], shell: &Shell) -> bool {
    processes.is_empty()
        || processes
            .iter()
            .any(|p| p.pid == shell.pid && p.started == shell.started)
}

/// Ends a command and what is in its group, if it is still the one that was
/// found, under `agent`.
pub(super) fn stop_shell(shell: &Shell, agent: i32) -> bool {
    let processes = snapshot();
    let proven = !processes.is_empty()
        && alive(&processes, shell)
        && descends(&processes, shell.pid, agent)
        && processes
            .iter()
            .any(|p| p.pid == shell.pid && p.group == shell.pid);
    // SAFETY: a plain query of this process.
    if !proven || shell.pid <= 1 || shell.pid == unsafe { libc::getpgrp() } {
        return false;
    }
    // SAFETY: signals the group led by a command proven to be the agent's.
    let signal = |signal| unsafe { libc::killpg(shell.pid, signal) };
    signal(libc::SIGTERM);
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if signal(0) != 0 {
            return true;
        }
    }
    signal(libc::SIGKILL);
    true
}

/// Ends what writes to `output`. `spare` is the process group of the agent
/// itself, which is never signalled as a whole. Returns whether anything was
/// found to stop.
pub(super) fn stop_writers(output: &Path, spare: Option<i32>) -> bool {
    let found = writers(output);
    let signal = |signal| {
        for &pid in &found {
            // SAFETY: plain signals, to processes holding the command's output.
            unsafe {
                let group = libc::getpgid(pid);
                if group > 1 && Some(group) != spare && group != libc::getpgrp() {
                    libc::killpg(group, signal);
                } else {
                    libc::kill(pid, signal);
                }
            }
        }
    };
    signal(libc::SIGTERM);
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if writers(output).is_empty() {
            return !found.is_empty();
        }
    }
    signal(libc::SIGKILL);
    !found.is_empty()
}

/// The processes with `path` open for writing, without this one.
#[cfg(target_os = "linux")]
fn writers(path: &Path) -> Vec<i32> {
    let Ok(path) = path.canonicalize() else {
        return Vec::new();
    };
    let own = std::process::id() as i32;
    let writes = |pid: i32| {
        let fds = std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
        Some(fds.flatten().any(|fd| {
            if std::fs::read_link(fd.path()).ok().as_deref() != Some(&path) {
                return false;
            }
            let name = fd.file_name();
            let info = format!("/proc/{pid}/fdinfo/{}", name.to_string_lossy());
            let flags = std::fs::read_to_string(info).unwrap_or_default();
            flags
                .lines()
                .find_map(|l| l.strip_prefix("flags:"))
                .and_then(|f| i32::from_str_radix(f.trim(), 8).ok())
                .is_some_and(|f| f & libc::O_ACCMODE != libc::O_RDONLY)
        }))
    };
    let processes = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    processes
        .filter_map(|p| p.file_name().to_str()?.parse().ok())
        .filter(|&pid| pid != own && writes(pid) == Some(true))
        .collect()
}

/// The processes with `path` open for writing, without this one.
#[cfg(not(target_os = "linux"))]
fn writers(path: &Path) -> Vec<i32> {
    let run = |lsof: &str| {
        std::process::Command::new(lsof)
            .args(["-F", "pa", "--"])
            .arg(path)
            .output()
    };
    let Ok(out) = run("/usr/sbin/lsof").or_else(|_| run("lsof")) else {
        return Vec::new();
    };
    let own = std::process::id() as i32;
    let mut found = Vec::new();
    let mut pid = None;
    // One `p<pid>` line, then an `a<mode>` line for each descriptor.
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        match line.split_at_checked(1) {
            Some(("p", id)) => pid = id.parse::<i32>().ok(),
            Some(("a", "w" | "u")) => found.extend(pid.filter(|p| *p != own)),
            _ => {}
        }
    }
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    #[test]
    fn stops_the_group_that_writes_the_file() {
        let path = std::env::temp_dir().join(format!("lim-stop-{}.output", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut child = Command::new("sh")
            .args(["-c", "sleep 60; echo late"])
            .stdout(Stdio::from(file))
            .process_group(0)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        // Reading it does not make this process one to stop.
        let _reader = std::fs::File::open(&path).unwrap();
        assert!(super::stop_writers(&path, None));
        assert!(!child.wait().unwrap().success());
        assert!(!super::stop_writers(&path, None));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn finds_only_commands_under_the_agent() {
        let own = std::process::id() as i32;
        for command in [
            "sleep 61",
            "sleep 62; echo \"late one\"",
            "sleep 63 > /dev/null 2>&1",
        ] {
            let mut child = Command::new("sh")
                .args(["-c", command])
                .stdout(Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            let processes = super::snapshot();
            let shell = super::find_shell(&processes, own, command, &[]).expect(command);
            // Not twice, and not for one that did not start it.
            let taken = std::slice::from_ref(&shell);
            assert_eq!(super::find_shell(&processes, own, command, taken), None);
            let other = child.id() as i32;
            assert_eq!(super::find_shell(&processes, other, command, &[]), None);
            assert!(!super::stop_shell(&shell, other));
            assert!(super::alive(&super::snapshot(), &shell));

            assert!(super::stop_shell(&shell, own));
            assert!(!child.wait().unwrap().success());
            assert!(!super::alive(&super::snapshot(), &shell));
        }
    }
}
