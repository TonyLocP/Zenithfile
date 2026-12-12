mod app;
mod config;
mod fs;
mod modal;
mod ui;
mod vim;

use crossterm::event::{
    self, Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use std::io;
use std::time::Duration;

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let enhanced = enable_keyboard_enhancement();
    let mut app = app::App::new();
    let result = run(&mut terminal, &mut app);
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

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut app::App) -> io::Result<()> {
    loop {
        terminal.draw(|frame| ui::draw(frame, app))?;
        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => app.handle_key(key),
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
        app.tick();
        if app.should_quit {
            break;
        }
    }
    Ok(())
}
