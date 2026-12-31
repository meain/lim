use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lim_harness::Harness;
use lim_harness::acp::{AcpConfig, AcpHarness, Direction, FrameTap};
use lim_server::{Config, Server, Settings, config, demo};

const USAGE: &str = "usage: lim-server [serve|pair|devices|unpair ID|mcp] [options]

  serve (default)    run the server
  pair               print a link that lets one device in from anywhere, and the
                     URL and token for the same network
  devices            list the paired devices
  unpair ID          forget a device, by the start of its id
  mcp                MCP over stdio for an agent (started by the server)

  --data-dir DIR     default $XDG_DATA_HOME/lim
  --config FILE      default $XDG_CONFIG_HOME/lim/server.toml
  --port PORT        default 7340
  --listen ADDR      also listen on this address (IP or IP:PORT), for LAN or
                     Tailscale; plain ws exposes the token to the network
  --fake             a scripted agent and demo data";

struct Args {
    command: String,
    data_dir: PathBuf,
    config: PathBuf,
    port: Option<u16>,
    listen: Option<String>,
    fake: bool,
    /// Of the device to unpair.
    device: Option<String>,
}

fn args() -> Result<Args, String> {
    let mut parsed = Args {
        command: "serve".into(),
        data_dir: config::default_data_dir(),
        config: config::default_config_path(),
        port: None,
        listen: None,
        fake: false,
        device: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "serve" | "pair" | "devices" | "mcp" => parsed.command = arg,
            "unpair" => {
                parsed.device = Some(value()?);
                parsed.command = arg;
            }
            "--data-dir" => parsed.data_dir = value()?.into(),
            "--config" => parsed.config = value()?.into(),
            "--port" => {
                parsed.port = Some(value()?.parse().map_err(|e| format!("--port: {e}"))?);
            }
            "--listen" => parsed.listen = Some(value()?),
            "--fake" => parsed.fake = true,
            "-h" | "--help" => parsed.command = "help".into(),
            _ => return Err(format!("unknown argument {arg}\n\n{USAGE}")),
        }
    }
    Ok(parsed)
}

fn listen_address(args: &Args) -> Result<SocketAddr, String> {
    let port = args.port.unwrap_or(config::DEFAULT_PORT);
    let Some(listen) = &args.listen else {
        return Ok((Ipv4Addr::LOCALHOST, port).into());
    };
    if let Ok(addr) = listen.parse::<SocketAddr>() {
        return Ok(addr);
    }
    let ip: IpAddr = listen
        .parse()
        .map_err(|_| format!("--listen: {listen} is not an IP address"))?;
    Ok((ip, port).into())
}

fn serve(args: Args) -> Result<(), String> {
    let listen = listen_address(&args)?;
    let token = lim_server::load_token(&args.data_dir).map_err(|e| e.to_string())?;
    let mut settings = Settings::read(&args.config)?;
    extend_path();
    // Tells `lim-cli` that an agent is running it. Terminals drop `LIM_*`, so
    // a person in one is not taken for an agent.
    // SAFETY: called before any thread is started.
    unsafe { std::env::set_var("LIM_AGENT", "1") };
    let mut unavailable = BTreeMap::new();
    let harnesses = if args.fake {
        settings.review_harness = Some("fake-reviewer".into());
        settings.default_harness = Some("fake".into());
        demo::harnesses()
    } else {
        harnesses(&args.data_dir, &settings, &mut unavailable)
    };
    let server = Server::open(
        Config {
            data_dir: args.data_dir.clone(),
            listen,
            token,
            settings,
            mcp_command: None,
            unavailable,
        },
        harnesses,
    )
    .map_err(|e| e.message)?;
    let net = server.start_net().map_err(|e| e.message)?;
    if args.fake {
        demo::seed(&server).map_err(|e| e.message)?;
    }
    for addr in net.addrs() {
        eprintln!("lim-server: listening on ws://{addr}");
        if !addr.ip().is_loopback() {
            eprintln!(
                "lim-server: warning: plain ws on a network exposes the token; use Tailscale"
            );
        }
    }
    eprintln!(
        "lim-server: token in {}",
        args.data_dir.join("token").display()
    );
    // What `pair` tells other devices.
    let reachable = net.addrs().last().map(SocketAddr::to_string);
    let _ = std::fs::write(args.data_dir.join("listen"), reachable.unwrap_or_default());
    let _ = std::fs::write(
        args.data_dir.join("build"),
        lim_proto::BUILD.unwrap_or_default(),
    );
    until_stopped().map_err(|e| e.to_string())?;
    // Ends the agents' processes; they are marked interrupted on the next start.
    drop(net);
    server.shutdown();
    Ok(())
}

/// Waits for Ctrl-C or a request to terminate.
fn until_stopped() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
        Ok(())
    })
}

/// The address others reach this machine at, found without sending anything.
fn outward_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn devices(args: &Args) -> Result<(), String> {
    for device in lim_server::devices(&args.data_dir) {
        println!("{}  {}", &device.id[..16.min(device.id.len())], device.name);
    }
    Ok(())
}

fn unpair(args: &Args) -> Result<(), String> {
    let id = args.device.as_deref().unwrap_or_default();
    let gone = lim_server::unpair(&args.data_dir, id).map_err(|e| e.to_string())?;
    if gone.is_empty() {
        return Err(format!("no paired device starts with {id:?}"));
    }
    for device in gone {
        println!("unpaired {}", device.name);
    }
    Ok(())
}

fn pair(args: Args) -> Result<(), String> {
    // An agent must not let a device in on its own.
    if std::env::var_os("LIM_AGENT").is_some() {
        return Err("pair is not run from inside an agent".into());
    }
    let invite =
        lim_server::invite(&args.data_dir, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    println!("link:  {}", invite.link());
    if invite.relay.is_none() {
        eprintln!(
            "No relay yet. The link works for 10 minutes and needs a running server \
             of this version."
        );
    }
    let token = lim_server::load_token(&args.data_dir).map_err(|e| e.to_string())?;
    let listen = match args.listen {
        Some(_) => listen_address(&args)?,
        None => std::fs::read_to_string(args.data_dir.join("listen"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .map_or_else(|| listen_address(&args), Ok)?,
    };
    let ip = match listen.ip() {
        ip if ip.is_unspecified() => outward_ip().unwrap_or(ip),
        ip => ip,
    };
    let addr = SocketAddr::new(ip, listen.port());
    println!("url:   ws://{addr}");
    println!("token: {token}");
    if !ip.is_loopback() {
        eprintln!("Plain ws exposes the token on the network; use a Tailscale address.");
    }
    Ok(())
}

/// Adds where command-line tools are usually installed to the end of `PATH`: a
/// server started from the desktop has little more than the system's, and the
/// harnesses and their agents need the user's `claude`, `opencode` and tools.
fn extend_path() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let home = config::expand("~");
    let user = std::env::var("USER").unwrap_or_default();
    let usual = [
        home.join(".local/bin"),
        home.join(".nix-profile/bin"),
        PathBuf::from(format!("/etc/profiles/per-user/{user}/bin")),
        "/run/current-system/sw/bin".into(),
        "/nix/var/nix/profiles/default/bin".into(),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ];
    for dir in usual {
        if dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    if let Ok(joined) = std::env::join_paths(dirs) {
        // SAFETY: called before any thread is started.
        unsafe { std::env::set_var("PATH", joined) };
    }
}

/// The agents this build can drive, the installed ones first. One that is
/// missing is still listed: starting it says how to install it.
fn harnesses(
    data_dir: &Path,
    settings: &Settings,
    unavailable: &mut BTreeMap<String, String>,
) -> Vec<Arc<dyn Harness>> {
    let tap = debug_log(data_dir.join("acp.log"));
    let mut claude = AcpConfig::claude();
    // The environment, then the configuration, then `PATH`, then the adapter
    // of the dev shell this binary was built in.
    if std::env::var_os("LIM_CLAUDE_ACP").is_none() {
        if let Some(path) = &settings.claude_acp {
            claude.command = config::expand(path);
        } else if claude.resolve().is_none()
            && let Some(path) = option_env!("LIM_CLAUDE_ACP_FALLBACK")
            && Path::new(path).is_file()
        {
            claude.command = path.into();
        }
    }
    let mut opencode = AcpConfig::opencode();
    if let Some(path) = &settings.opencode {
        opencode.command = config::expand(path);
    }
    let mut configs = [claude, opencode];
    configs.sort_by_key(|c| c.resolve().is_none());
    configs
        .into_iter()
        .map(|mut config| {
            match config.resolve() {
                None => {
                    let why = format!("not installed: {}", config.install_hint);
                    eprintln!("lim-server: {}: {why}", config.label);
                    unavailable.insert(config.id.clone(), why);
                }
                Some(_) => config.tap = tap.clone(),
            }
            Arc::new(AcpHarness::new(config)) as Arc<dyn Harness>
        })
        .collect()
}

/// Raw ACP frames, for debugging: at most two files of 8 MiB, readable only by
/// the user.
fn debug_log(path: PathBuf) -> Option<FrameTap> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    const MAX: u64 = 8 << 20;
    let open = |path: &Path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
    };
    let file = Mutex::new(open(&path).ok()?);
    Some(Arc::new(move |direction, line| {
        let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
        if file.metadata().is_ok_and(|m| m.len() > MAX) {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
            if let Ok(new) = open(&path) {
                *file = new;
            }
        }
        let arrow = match direction {
            Direction::ToAgent => ">",
            Direction::FromAgent => "<",
        };
        let _ = writeln!(file, "{arrow} {line}");
    }))
}

fn main() -> ExitCode {
    let result = args().and_then(|args| match args.command.as_str() {
        "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "mcp" => lim_server::run_shim(std::io::stdin().lock(), std::io::stdout().lock()),
        "pair" => pair(args),
        "devices" => devices(&args),
        "unpair" => unpair(&args),
        _ => serve(args),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lim-server: {e}");
            ExitCode::FAILURE
        }
    }
}
