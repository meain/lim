//! A started server can be stopped, whatever the starting thread does with
//! signals. This test binary doubles as the server.
#![cfg(unix)]

use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use std::{env, fs, process, ptr, thread};

use lim_client::{LocalServer, ensure_server};

/// The server's side; does nothing in an ordinary test run.
#[test]
fn stand_in_server() {
    let arg = |prefix| env::args().find_map(|a| a.strip_prefix(prefix).map(str::to_owned));
    let (Some(address), Some(pid_file)) = (arg("listen="), arg("pid-file=")) else {
        return;
    };
    let listener = TcpListener::bind(address).unwrap();
    fs::write(pid_file, process::id().to_string()).unwrap();
    // Not for ever, should the test fail to stop it.
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(30));
        process::exit(0);
    });
    // Accepted, or a full backlog would make a live server look dead.
    listener.incoming().for_each(drop);
}

#[test]
fn a_started_server_dies_on_sigterm() {
    // As on a macOS dispatch thread, and worse.
    // SAFETY: plain calls on a zeroed set that sigemptyset initialises.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut());
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
    }
    let address = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap();
    let pid_file = format!("{}/pid-{}", env!("CARGO_TARGET_TMPDIR"), process::id());
    let server = LocalServer {
        binary: env::current_exe().unwrap(),
        args: vec![
            "--exact".into(),
            "stand_in_server".into(),
            format!("listen={address}"),
            format!("pid-file={pid_file}"),
        ],
        env: Vec::new(),
        address,
    };
    assert_eq!(ensure_server(&server), Ok(true));

    let until = |done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        done()
    };
    assert!(until(
        &|| fs::read_to_string(&pid_file).is_ok_and(|p| !p.is_empty())
    ));
    let pid: libc::pid_t = fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    fs::remove_file(&pid_file).unwrap();
    // SAFETY: signals the process just started, which cannot have been reused
    // while it is still running.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let died = until(&|| TcpStream::connect(address).is_err());
    if !died {
        // SAFETY: as above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(died, "the server ignored SIGTERM");
}
