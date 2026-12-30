//! Starting the server on this machine.

use std::ffi::OsString;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

use lim_proto::{Error, ErrorCode};

use crate::error;

const START_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct LocalServer {
    /// A path, or a name looked up in `PATH`, such as `lim-server`.
    pub binary: PathBuf,
    pub args: Vec<String>,
    /// Set on top of this process's environment.
    pub env: Vec<(OsString, OsString)>,
    /// Where it listens once up.
    pub address: SocketAddr,
}

/// Starts the server unless something already listens on its address, and
/// waits until it does. Returns whether it was started. The server outlives
/// this process. Blocks, so call it off the UI thread.
pub fn ensure_server(server: &LocalServer) -> Result<bool, Error> {
    if listening(server.address) {
        return Ok(false);
    }
    let mut command = Command::new(&server.binary);
    command
        .args(&server.args)
        .envs(server.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    detach(&mut command);
    let mut child = command.spawn().map_err(|e| {
        let binary = server.binary.display();
        error(ErrorCode::Internal, format!("cannot start {binary}: {e}"))
    })?;
    let deadline = Instant::now() + START_TIMEOUT;
    let failure = loop {
        if listening(server.address) {
            // Reaps it, should it exit while we are still running.
            thread::spawn(move || child.wait());
            return Ok(true);
        }
        match child.try_wait() {
            // Another starter may have won the port.
            Ok(Some(_)) if listening(server.address) => return Ok(false),
            Ok(Some(status)) => break format!("the server exited: {status}"),
            _ if Instant::now() > deadline => {
                thread::spawn(move || child.wait());
                break "the server did not start listening".into();
            }
            _ => thread::sleep(Duration::from_millis(20)),
        }
    };
    Err(error(ErrorCode::Internal, failure))
}

/// Stops the `lim-server` listening on a port of this machine, and with it the
/// agents it runs, and waits until the port is free. Blocks.
pub fn stop_server(address: SocketAddr) -> Result<(), Error> {
    let failed = |why: String| error(ErrorCode::Internal, why);
    let filter = format!("-iTCP:{}", address.port());
    let out = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-t", &filter, "-sTCP:LISTEN"])
        .output()
        .map_err(|e| failed(format!("cannot run lsof: {e}")))?;
    for pid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        let name = Command::new("/bin/ps")
            .args(["-o", "comm=", "-p", pid])
            .output()
            .map_err(|e| failed(format!("cannot run ps: {e}")))?;
        let name = String::from_utf8_lossy(&name.stdout);
        // Something else may hold the port; it is not ours to stop.
        if Path::new(name.trim()).file_name() != Some("lim-server".as_ref()) {
            continue;
        }
        if let Ok(pid) = pid.parse::<libc::pid_t>() {
            // SAFETY: sends a signal; no memory is involved.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
    let deadline = Instant::now() + START_TIMEOUT;
    while listening(address) {
        if Instant::now() > deadline {
            return Err(failed("the old server did not stop".into()));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn server_listening(address: SocketAddr) -> bool {
    listening(address)
}

const ENV_START: &[u8] = b"\0__lim_env__\0";
const ENV_END: &[u8] = b"\0__lim_end__\0";
const ENV_TIMEOUT: Duration = Duration::from_secs(5);

/// What the user's login shell exports. An app opened from the Finder gets
/// almost none of it: no API keys, proxies or additions to `PATH`. Empty if
/// the shell fails or takes too long. Blocks.
pub fn login_environment() -> Vec<(OsString, OsString)> {
    use std::os::unix::process::CommandExt;

    let shell = env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let mut command = Command::new(shell);
    command
        .args([
            "-ilc",
            "printf '\\0__lim_env__\\0'; /usr/bin/env -0; printf '\\0__lim_end__\\0'",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: both are async-signal-safe. Without a session of its own an
    // interactive shell stops when it reaches for our terminal.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            reset_signals()
        })
    };
    let Ok(mut child) = command.spawn() else {
        return Vec::new();
    };
    let Some(mut stdout) = child.stdout.take() else {
        return Vec::new();
    };
    let (send, receive) = mpsc::channel();
    // Stops at the end marker: something the shell's startup files left
    // running may hold the pipe open.
    thread::spawn(move || {
        let mut out = Vec::new();
        let mut chunk = [0; 4096];
        while let Ok(read @ 1..) = stdout.read(&mut chunk) {
            out.extend_from_slice(&chunk[..read]);
            if out.ends_with(ENV_END) {
                let _ = send.send(out);
                return;
            }
        }
    });
    let out = receive.recv_timeout(ENV_TIMEOUT).unwrap_or_default();
    // SAFETY: the child leads its own group and has not been reaped.
    unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
    thread::spawn(move || child.wait());
    parse_environment(&out)
}

fn parse_environment(out: &[u8]) -> Vec<(OsString, OsString)> {
    use std::os::unix::ffi::OsStringExt;

    let find = |marker: &[u8]| out.windows(marker.len()).position(|w| w == marker);
    let (Some(start), Some(end)) = (find(ENV_START), find(ENV_END)) else {
        return Vec::new();
    };
    let Some(body) = out.get(start + ENV_START.len()..end) else {
        return Vec::new();
    };
    body.split(|&b| b == 0)
        .filter_map(|entry| {
            let at = entry.iter().position(|&b| b == b'=')?;
            let (name, value) = (&entry[..at], &entry[at + 1..]);
            // Of the probing shell itself, not of the user's setup.
            let own = [&b"PWD"[..], b"OLDPWD", b"SHLVL", b"_", b"TERM"];
            (!name.is_empty() && !own.contains(&name)).then(|| {
                (
                    OsString::from_vec(name.to_vec()),
                    OsString::from_vec(value.to_vec()),
                )
            })
        })
        .collect()
}

/// Puts the server out of reach of signals sent to this process's group, and
/// gives it default signal handling.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    command.process_group(0);
    // SAFETY: `reset_signals` neither allocates nor takes a lock.
    unsafe { command.pre_exec(reset_signals) };
}

/// Both the mask of the calling thread (a macOS dispatch thread, or one started
/// from it, blocks nearly everything) and ignored signals survive an exec: a
/// server would be left that cannot be stopped, and a shell that waits for ever
/// for its children.
#[cfg(unix)]
fn reset_signals() -> std::io::Result<()> {
    // SAFETY: only async-signal-safe calls, on a set that sigemptyset
    // initialises.
    unsafe {
        for signal in [
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGPIPE,
            libc::SIGALRM,
            libc::SIGTERM,
            libc::SIGUSR1,
            libc::SIGUSR2,
            libc::SIGCHLD,
        ] {
            libc::signal(signal, libc::SIG_DFL);
        }
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        if libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

fn listening(address: SocketAddr) -> bool {
    TcpStream::connect_timeout(&address, Duration::from_millis(250)).is_ok()
}

/// Where the server listens unless told otherwise.
pub const DEFAULT_ADDRESS: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7340);

/// `$XDG_DATA_HOME/lim`, or `~/.local/share/lim`.
pub fn default_data_dir() -> Option<PathBuf> {
    // A relative XDG path is to be ignored, says the specification.
    let xdg = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let share = xdg.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/share")));
    share.map(|dir| dir.join("lim"))
}

/// The token the server wants, on loopback too. It is there once the server
/// has started.
pub fn read_token(data_dir: &Path) -> Result<String, Error> {
    let path = data_dir.join("token");
    match fs::read_to_string(&path) {
        Ok(token) => Ok(token.trim().to_owned()),
        Err(e) => {
            let path = path.display();
            Err(error(
                ErrorCode::NotFound,
                format!("cannot read {path}: {e}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_is_read_from_between_the_markers() {
        let out = b"welcome!\n\0__lim_env__\0A=1\0B=two\nlines=x\0PWD=/\0\0__lim_end__\0";
        let pairs = parse_environment(out);
        let expected = [("A", "1"), ("B", "two\nlines=x")];
        assert_eq!(pairs, expected.map(|(k, v)| (k.into(), v.into())));
        assert!(parse_environment(b"A=1").is_empty());
    }
}
