mod backend;
mod clipboard;
mod config;
mod fixture;
mod fold;
mod keys;
mod margin;
mod mermaid;
mod notify;
mod overlay;
mod persist;
mod project;
mod scroll;
mod selection;
mod terminal;
mod theme;
mod ui;
mod view_state;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui_kit::assets::AllAssets;
use gpui_kit::*;

actions!(lim, [Quit]);

const USAGE: &str = "usage: lim [options]

  --demo              fake data, no server
  --data-dir DIR      default $XDG_DATA_HOME/lim
  --port PORT         default 7340
  --url ws://HOST:PORT  a server elsewhere (its token is read from the data dir)
  --server-bin PATH   default lim-server beside this program, else in PATH
  --fake              start the server with its scripted agent and demo tree";

fn source(args: impl Iterator<Item = String>) -> Result<ui::Source, String> {
    let mut args = args;
    let mut demo = false;
    let mut target = backend::Target {
        data_dir: lim_client::default_data_dir().ok_or("there is no home directory")?,
        port: lim_client::DEFAULT_ADDRESS.port(),
        url: None,
        server_bin: backend::find_server(),
        fake: false,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--demo" => demo = true,
            "--fake" => target.fake = true,
            "--data-dir" => target.data_dir = PathBuf::from(value()?),
            "--port" => target.port = value()?.parse().map_err(|e| format!("--port: {e}"))?,
            "--url" => target.url = Some(value()?),
            "--server-bin" => target.server_bin = PathBuf::from(value()?),
            "-h" | "--help" => return Err(USAGE.into()),
            _ => return Err(format!("unknown argument {arg}\n\n{USAGE}")),
        }
    }
    Ok(if demo {
        ui::Source::Demo
    } else {
        ui::Source::Server(target)
    })
}

fn main() -> ExitCode {
    let started = std::time::Instant::now();
    let source = match source(std::env::args().skip(1)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let (config, problem) = config::load();
    application().with_assets(AllAssets).run(move |cx| {
        init(cx);
        theme::apply(config.dark, &config, cx);
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("ctrl-q", Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = WindowBounds::centered(None, size(px(1440.), px(900.)), cx);
        let options = WindowOptions {
            window_bounds: Some(bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("Lim".into()),
                // The header is drawn in its place.
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(14.), px(14.))),
            }),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),
            ..Default::default()
        };
        open_window(options, cx, move |window, cx| {
            cx.new(|cx| ui::App::new(source, config, problem, started, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
