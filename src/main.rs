mod app;
mod config;
mod fs;
mod modal;
mod ui;
mod vim;

use crossterm::event::{self, Event, KeyEventKind};
use std::io;
use std::time::Duration;

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let mut app = app::App::new();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    result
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
