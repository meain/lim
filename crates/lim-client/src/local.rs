//! Starting the server on this machine.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

/// Puts the server out of reach of signals sent to this process's group, and
/// gives it default signal handling: both the mask of the calling thread (a
/// macOS dispatch thread blocks nearly everything) and ignored signals would
/// otherwise survive the exec, leaving a server that cannot be stopped.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    command.process_group(0);
    let reset = || {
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
    };
    // SAFETY: `reset` neither allocates nor takes a lock.
    unsafe { command.pre_exec(reset) };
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
