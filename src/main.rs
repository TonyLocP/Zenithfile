mod app;
mod clipboard;
mod config;
mod fs;
mod kitty;
mod modal;
mod plugin;
mod sixel;
mod ui;
mod update;
mod vim;
mod yacache;

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen};
use std::io;
use std::process::Command;
use std::time::Duration;

struct Cli {
    paths: Vec<std::path::PathBuf>,
    chooser_file: Option<std::path::PathBuf>,
    cwd_file: Option<std::path::PathBuf>,
    print_last_dir: bool,
    fix_config: bool,
    fix_hotkeys: bool,
}

fn print_paths() {
    println!("{:<14} {}", "config:", config::config_dir().join("config.toml").display());
    println!("{:<14} {}", "hotkeys:", config::config_dir().join("hotkeys.toml").display());
    println!("{:<14} {}", "config dir:", config::config_dir().display());
    println!("{:<14} {}", "data dir:", config::data_dir().display());
    println!("{:<14} {}", "state dir:", config::state_dir().display());
}

fn print_debug_info() {
    println!("zenithfile {}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("System");
    println!("{:<14} {}", "OS:", std::env::consts::OS);
    println!("{:<14} {}", "Arch:", std::env::consts::ARCH);
    println!();
    println!("Configuration");
    for (label, path) in [
        ("Config File", config::config_file_path()),
        ("Hotkeys File", config::hotkey_file_path()),
        ("Theme Folder", config::config_dir().join("theme")),
        ("Log File", config::debug_log_path()),
        ("Data Dir", config::data_dir()),
        ("State Dir", config::state_dir()),
        ("Last Dir File", config::last_dir_file()),
    ] {
        let suffix = if path.exists() { "" } else { " (Not Found)" };
        println!("{label:<14}: {}{}", path.display(), suffix);
    }
    println!();
    println!("Environment");
    for key in [
        "TERM",
        "TERM_PROGRAM",
        "SHELL",
        "EDITOR",
        "VISUAL",
        "XDG_SESSION_TYPE",
        "WAYLAND_DISPLAY",
        "DISPLAY",
    ] {
        println!(
            "{:<14}: {}",
            key,
            std::env::var(key).unwrap_or_else(|_| "Not Set".to_string())
        );
    }
    println!();
    println!("Dependencies");
    for name in [
        "fd", "fzf", "zoxide", "chafa", "bat", "batcat", "exiftool", "xdg-open", "wl-copy",
        "xclip", "xsel",
    ] {
        let status = match std::process::Command::new(name).arg("--version").output() {
            Ok(out) if out.status.success() => "ok".to_string(),
            Ok(out) => format!("exit {}", out.status),
            Err(_) => "not found".to_string(),
        };
        println!("{name:<14}: {status}");
    }
}

fn parse_cli() -> Cli {
    let mut out = Cli {
        paths: Vec::new(),
        chooser_file: None,
        cwd_file: None,
        print_last_dir: false,
        fix_config: false,
        fix_hotkeys: false,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (arg, None),
        };
        let value = |i: &mut usize| -> Option<String> {
            if inline.is_some() {
                inline.clone()
            } else if *i + 1 < args.len() {
                *i += 1;
                Some(args[*i].clone())
            } else {
                None
            }
        };
        match name {
            "-h" | "--help" => {
                println!(
                    "zenithfile {} - terminal file manager\n\nUsage: zenithfile [OPTIONS] [PATH]...\n\n\
                     Options:\n  -c, --config-file PATH    use another config file\n  \
                     -hf, --hotkey-file PATH   use another hotkeys.toml\n  \
                     -wco, --with-config-override KEY=VALUE\n                            \
                     override a config value (repeatable)\n  \
                     -cf, --chooser-file PATH  write the chosen path to PATH, then exit\n  \
                     --cwd-file PATH           write the focused directory on cd-quit\n  \
                     -pld, --print-last-dir    print the focused directory on exit\n  \
                     -ld, --lastdir-file       print the path of the lastdir file\n  \
                     pl, --path-list           print configuration and data paths\n  \
                     -di, --debug-info         print debug information\n  \
                     -fh, --fix-hotkeys        append missing default hotkeys\n  \
                     -fch, --fix-config-file   append missing config fields\n  \
                     --update                  download the newest release and replace this binary\n  \
                     -v, --version             print the version",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            "-v" | "--version" => {
                println!("zenithfile {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-c" | "--config-file" => {
                if let Some(path) = value(&mut i) {
                    std::env::set_var("SPF_CONFIG_FILE", path);
                }
            }
            "-cf" | "--chooser-file" => {
                out.chooser_file = value(&mut i).map(std::path::PathBuf::from);
            }
            "--cwd-file" => {
                out.cwd_file = value(&mut i).map(std::path::PathBuf::from);
            }
            "-pld" | "--print-last-dir" => out.print_last_dir = true,
            "-ld" | "--lastdir-file" => {
                println!("{}", config::last_dir_file().display());
                std::process::exit(0);
            }
            "pl" | "path-list" | "--path-list" => {
                let want_last = args[i + 1..]
                    .iter()
                    .any(|a| a == "--lastdir-file" || a == "-ld");
                if want_last {
                    println!("{}", config::last_dir_file().display());
                } else {
                    print_paths();
                }
                std::process::exit(0);
            }
            "-di" | "--debug-info" => {
                print_debug_info();
                std::process::exit(0);
            }
            "-hf" | "--hotkey-file" => {
                if let Some(path) = value(&mut i) {
                    std::env::set_var("SPF_HOTKEY_FILE", path);
                }
            }
            "-wco" | "--with-config-override" => {
                if let Some(pair) = value(&mut i) {
                    let mut all = std::env::var("SPF_CONFIG_OVERRIDES").unwrap_or_default();
                    if !all.is_empty() {
                        all.push('\n');
                    }
                    all.push_str(&pair);
                    std::env::set_var("SPF_CONFIG_OVERRIDES", all);
                }
            }
            "-fh" | "--fix-hotkeys" => out.fix_hotkeys = true,
            "-fch" | "--fix-config-file" => out.fix_config = true,
            "--update" => match update::run() {
                Ok(update::Outcome::UpToDate(version)) => {
                    println!("zenithfile {version} is already up to date");
                    std::process::exit(0);
                }
                Ok(update::Outcome::Updated { from, to, path }) => {
                    println!("updated zenithfile {from} -> {to} ({})", path.display());
                    std::process::exit(0);
                }
                Err(err) => {
                    eprintln!("zenithfile: update failed: {err}");
                    std::process::exit(1);
                }
            },
            _ if name.starts_with('-') => {
                eprintln!("zenithfile: unknown option {name}\nTry --help.");
                std::process::exit(2);
            }
            _ => out.paths.push(std::path::PathBuf::from(arg)),
        }
        i += 1;
    }
    out
}

fn main() -> io::Result<()> {
    let cli = parse_cli();
    config::init_default_files();
    if cli.fix_config {
        config::fix_config_file();
    }
    if cli.fix_hotkeys {
        config::fix_hotkeys_file();
    }
    let loaded = match config::load() {
        Ok(loaded) => loaded,
        Err(err) => {
            eprintln!("zenithfile: {err}");
            std::process::exit(1);
        }
    };
    config::debug_log(
        &loaded.config,
        &format!(
            "startup version={} debug={} paths={}",
            env!("CARGO_PKG_VERSION"),
            loaded.config.debug,
            cli.paths.len()
        ),
    );
    config::check_for_updates(&loaded.config);
    let mut terminal = ratatui::init();
    let _ = crossterm::execute!(io::stdout(), EnableMouseCapture);
    kitty::detect_cell_aspect();
    // Kitty graphics inside tmux need pane passthrough. Enable it only for a
    // Kitty-family tmux client, and restore the pane option on exit.
    let passthrough_guard = kitty::prepare_tmux_passthrough();
    let enhanced = enable_keyboard_enhancement();
    install_panic_hook(enhanced);
    let mut app = app::App::new(cli.paths, loaded);
    app.chooser_file = cli.chooser_file;
    app.cwd_file = cli.cwd_file;
    app.print_last_dir = cli.print_last_dir;
    let result = run(&mut terminal, &mut app, enhanced);
    app.hide_graphics();
    if let Some(guard) = passthrough_guard {
        guard.restore();
    }
    if enhanced {
        let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    if app.print_last_dir {
        println!("{}", app.panel().cwd.display());
    }
    result
}

/// Ask the terminal to report ambiguous keys distinctly, so that Ctrl+I is not
/// indistinguishable from Tab. Terminals without kitty keyboard protocol ignore
/// the sequence; Ctrl+N is accepted as a forward-history fallback for those.
fn enable_keyboard_enhancement() -> bool {
    let mut out = io::stdout();
    if crossterm::execute!(
        out,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
    .is_err()
    {
        return false;
    }
    true
}

/// Restore the terminal on panic. Keyboard enhancement is only present when the
/// terminal accepted it, but mouse capture is always ours to release.
fn install_panic_hook(enhanced: bool) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
        if enhanced {
            let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
        }
        previous(info);
    }));
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut app::App, enhanced: bool) -> io::Result<()> {
    loop {
        app.begin_graphics();
        terminal.draw(|frame| ui::draw(frame, app))?;
        app.sync_graphics();
        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    config::debug_log(&app.cfg, &format!("key {key:?}"));
                    app.handle_key(key);
                }
                Event::Mouse(mouse) => {
                    config::debug_log(&app.cfg, &format!("mouse {mouse:?}"));
                    app.handle_mouse(mouse);
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
        if let Some(launch) = app.pending_launch.take() {
            app.hide_graphics();
            if launch.capture {
                let mut command = Command::new(&launch.program);
                command.args(&launch.args);
                if let Some(cwd) = &launch.cwd {
                    command.current_dir(cwd);
                }
                match command.output() {
                    Ok(out) => {
                        let code = out.status.code().unwrap_or(-1);
                        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                        text.push_str(&String::from_utf8_lossy(&out.stderr));
                        app.shell_finished(code, text);
                    }
                    Err(err) => app.shell_finished(-1, err.to_string()),
                }
            } else {
                match run_external(terminal, &launch, enhanced) {
                    Ok(output) => {
                        if launch.fzf_select {
                            app.fzf_finished(output);
                        }
                    }
                    Err(err) => app.launch_error(err),
                }
            }
            app.after_external();
        }
        app.tick();
        if app.should_quit {
            break;
        }
    }
    Ok(())
}

/// Leave the alternate screen long enough to run an editor, then rebuild the
/// terminal and force a full redraw of the file manager.
fn run_external(
    terminal: &mut ratatui::DefaultTerminal,
    launch: &app::ExternalLaunch,
    enhanced: bool,
) -> io::Result<String> {
    if enhanced {
        let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
    let _ = disable_raw_mode();
    let _ = crossterm::execute!(io::stdout(), crossterm::terminal::LeaveAlternateScreen);
    let mut command = Command::new(&launch.program);
    command.args(&launch.args);
    if let Some(cwd) = &launch.cwd {
        command.current_dir(cwd);
    }
    let result = if launch.fzf_select {
        command.stdout(std::process::Stdio::piped());
        command
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        command.status().map(|_| String::new())
    };
    enable_raw_mode()?;
    crossterm::execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    if enhanced {
        let _ = crossterm::execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    let _ = crossterm::execute!(io::stdout(), EnableMouseCapture);
    result
}
