mod app;
mod clipboard;
mod config;
mod fs;
mod modal;
mod ui;
mod vim;

use crossterm::event::{
    self, Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen};
use std::io;
use std::process::Command;
use std::time::Duration;

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let enhanced = enable_keyboard_enhancement();
    let mut app = app::App::new();
    let result = run(&mut terminal, &mut app, enhanced);
    if enhanced {
        let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    ratatui::restore();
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
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
        previous(info);
    }));
    true
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut app::App, enhanced: bool) -> io::Result<()> {
    loop {
        terminal.draw(|frame| ui::draw(frame, app))?;
        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => app.handle_key(key),
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
        if let Some(launch) = app.pending_launch.take() {
            if let Err(err) = run_external(terminal, &launch, enhanced) {
                app.launch_error(err);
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
) -> io::Result<()> {
    if enhanced {
        let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = disable_raw_mode();
    let _ = crossterm::execute!(io::stdout(), crossterm::terminal::LeaveAlternateScreen);
    let mut command = Command::new(&launch.program);
    command.args(&launch.args);
    if let Some(cwd) = &launch.cwd {
        command.current_dir(cwd);
    }
    let result = command.status();
    enable_raw_mode()?;
    crossterm::execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    if enhanced {
        let _ = crossterm::execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    result.map(|_| ())
}
