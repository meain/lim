//! Stopping a background command. Claude Code gives no way to stop one that
//! leaves its subagents stoppable too, but each command runs in a process group
//! of its own and writes to an output file, so whoever writes it can be found.

use std::path::Path;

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
}
