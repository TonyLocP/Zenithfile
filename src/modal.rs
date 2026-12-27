use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

pub enum Modal {
    Zoxide(ZoxideModal),
    Find(FindModal),
    Help(HelpModal),
    Meta(MetaModal),
    Sort(SortModal),
}

pub struct HelpModal {
    pub offset: usize,
    pub filter: String,
    pub filtering: bool,
}

pub struct MetaModal {
    pub offset: usize,
}

pub struct SortModal {
    pub cursor: usize,
}

pub const SORT_OPTIONS: &[&str] = &["Name", "Size", "Date Modified", "Type", "Natural"];

pub const HELP: &[(&str, &str)] = &[
    ("h j k l", "parent, down, up, enter"),
    ("gg / G", "top / bottom"),
    ("H M L", "viewport top/middle/bottom; H/L may be history via hotkeys"),
    ("ctrl+d/u, ctrl+f/b", "half page / full page"),
    ("ctrl+o, ctrl+i", "directory history back / forward"),
    ("gh gc gd gp gt gT gr", "home, config, Downloads, Projects, trash, /tmp, root"),
    ("go, g<space>", "go to a directory (prompt)"),
    ("gf", "follow the hovered symlink"),
    ("g.", "toggle hidden files"),
    ("g/", "fuzzy-filter the panel (Esc clears)"),
    ("v", "visual mode (y/d/x act on the range)"),
    ("dd yy xx", "trash, yank, cut (also d2j, dG, dgg)"),
    ("p", "paste the yank/cut register"),
    ("\"a-z", "use a named register"),
    ("u / ctrl+r", "undo / redo"),
    (".", "repeat the last trash, cut or paste"),
    ("space A Esc", "select one, select all, clear"),
    ("shift+up/down", "select from the cursor (Superfile select mode)"),
    ("a / r", "create (end with / for a directory) / rename"),
    ("e / E / :e", "edit the file, the cwd, or a path"),
    ("Y? cc cd cf cn cw", "copy path, dir, filename, stem, cwd"),
    ("cC cD", "copy file:// URL, directory URL"),
    ("D", "delete permanently after confirmation (no undo)"),
    ("P", "pin or unpin the current directory"),
    ("ctrl+a / ctrl+e", "zip the selection / extract the archive"),
    ("F", "toggle the panel footer"),
    ("J / K", "scroll the preview down / up"),
    ("f", "toggle the preview panel"),
    ("o / R", "sort menu / reverse the sort"),
    ("I", "metadata for the hovered file"),
    ("Q", "quit and cd the shell into the current directory"),
    ("/ n N", "search, next match, previous match"),
    ("m a / ' a", "set / jump to mark a"),
    ("s / z / Z", "fd finder / zoxide / fzf finder"),
    ("ctrl+l / r", "refresh / rename"),
    ("q / Q", "quit (asks first while jobs run)"),
    (":", "command line (:cd :open :split :sort :filter :e ...; other input runs in the shell)"),
    ("> / ctrl+p", "SPF prompt (open/split/cd) / focus the process bar"),
    ("ctrl+n / ctrl+w", "new panel (split) / close panel"),
    ("Tab / shift+Tab", "next / previous panel"),
    ("S", "focus the sidebar (/ filters, r renames a pin)"),
    ("?", "help; / fuzzy-searches the entries, q closes"),
];

impl MetaModal {
    fn new() -> Self {
        Self { offset: 0 }
    }

    fn handle_key(&mut self, key: KeyEvent, max: usize) -> ModalOutcome {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('I') => ModalOutcome::Close,
            KeyCode::Char('j') | KeyCode::Down => {
                self.offset = if self.offset >= max { 0 } else { self.offset + 1 };
                ModalOutcome::None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.offset = if self.offset == 0 { max } else { self.offset - 1 };
                ModalOutcome::None
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.offset = 0;
                ModalOutcome::None
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.offset = max;
                ModalOutcome::None
            }
            _ => ModalOutcome::None,
        }
    }
}

impl SortModal {
    fn new(cursor: usize) -> Self {
        Self {
            cursor: cursor.min(SORT_OPTIONS.len() - 1),
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        let max = SORT_OPTIONS.len() - 1;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('o') => ModalOutcome::Close,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => ModalOutcome::Close,
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
                self.cursor = (self.cursor + 1).min(max);
                ModalOutcome::None
            }
            KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => {
                self.cursor = self.cursor.saturating_sub(1);
                ModalOutcome::None
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.cursor = 0;
                ModalOutcome::None
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.cursor = max;
                ModalOutcome::None
            }
            KeyCode::Enter | KeyCode::Char(' ') => ModalOutcome::Sort(self.cursor),
            _ => ModalOutcome::None,
        }
    }
}

impl HelpModal {
    fn new() -> Self {
        Self {
            offset: 0,
            filter: String::new(),
            filtering: false,
        }
    }

    /// The help entries that match the current fuzzy filter.
    pub fn visible(&self) -> Vec<(&'static str, &'static str)> {
        if self.filter.is_empty() {
            return HELP.to_vec();
        }
        HELP.iter()
            .copied()
            .filter(|(key, desc)| {
                fuzzy_matches(key, &self.filter) || fuzzy_matches(desc, &self.filter)
            })
            .collect()
    }

    fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        if self.filtering {
            match key.code {
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.clear();
                    self.offset = 0;
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                    self.offset = 0;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.filter.push(c);
                    self.offset = 0;
                }
                _ => {}
            }
            return ModalOutcome::None;
        }
        let max = self.visible().len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::Enter => {
                ModalOutcome::Close
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                ModalOutcome::Close
            }
            KeyCode::Char('/') => {
                self.filtering = true;
                ModalOutcome::None
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.offset = if self.offset >= max { 0 } else { self.offset + 1 };
                ModalOutcome::None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.offset = if self.offset == 0 { max } else { self.offset - 1 };
                ModalOutcome::None
            }
            KeyCode::Char('d') | KeyCode::PageDown => {
                self.offset = (self.offset + 10).min(max);
                ModalOutcome::None
            }
            KeyCode::Char('u') | KeyCode::PageUp => {
                self.offset = self.offset.saturating_sub(10);
                ModalOutcome::None
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.offset = 0;
                ModalOutcome::None
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.offset = max;
                ModalOutcome::None
            }
            _ => ModalOutcome::None,
        }
    }
}

fn move_cursor_n(cursor: &mut usize, len: usize, step: usize, down: bool) {
    if len == 0 {
        *cursor = 0;
        return;
    }
    *cursor = if down {
        (*cursor + step).min(len - 1)
    } else {
        cursor.saturating_sub(step)
    };
}

fn fuzzy_matches(haystack: &str, needle: &str) -> bool {
    let mut chars = haystack.chars().flat_map(char::to_lowercase);
    needle
        .chars()
        .flat_map(char::to_lowercase)
        .all(|want| chars.any(|c| c == want))
}

pub enum ModalOutcome {
    None,
    Close,
    Goto(PathBuf),
    GotoSelect(PathBuf),
    Sort(usize),
}

impl Modal {
    /// Mouse-wheel scrolling, applied to whichever list the modal shows.
    pub fn scroll(&mut self, up: bool, step: usize) {
        match self {
            Modal::Help(help) => {
                let max = help.visible().len().saturating_sub(1);
                help.offset = if up {
                    help.offset.saturating_sub(step)
                } else {
                    (help.offset + step).min(max)
                };
            }
            Modal::Meta(meta) => {
                meta.offset = if up {
                    meta.offset.saturating_sub(step)
                } else {
                    meta.offset + step
                };
            }
            Modal::Zoxide(z) => move_cursor_n(&mut z.cursor, z.results.len(), step, !up),
            Modal::Find(f) => move_cursor_n(&mut f.cursor, f.results.len(), step, !up),
            Modal::Sort(s) => {
                let max = SORT_OPTIONS.len().saturating_sub(1);
                s.cursor = if up {
                    s.cursor.saturating_sub(step)
                } else {
                    (s.cursor + step).min(max)
                };
            }
        }
    }

    pub fn zoxide() -> Self {
        Modal::Zoxide(ZoxideModal::new())
    }

    pub fn find(cwd: PathBuf, show_hidden: bool) -> Self {
        Modal::Find(FindModal::new(cwd, show_hidden))
    }

    pub fn help() -> Self {
        Modal::Help(HelpModal::new())
    }

    pub fn meta() -> Self {
        Modal::Meta(MetaModal::new())
    }

    pub fn sort(cursor: usize) -> Self {
        Modal::Sort(SortModal::new(cursor))
    }


    pub fn tick(&mut self) {
        if let Modal::Find(f) = self {
            f.tick();
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        match self {
            Modal::Zoxide(z) => z.handle_key(key),
            Modal::Find(f) => f.handle_key(key),
            Modal::Help(h) => h.handle_key(key),
            Modal::Meta(m) => m.handle_key(key, 64),
            Modal::Sort(s) => s.handle_key(key),
        }
    }
}

fn move_cursor(cursor: &mut usize, len: usize, forward: bool) {
    if len == 0 {
        *cursor = 0;
        return;
    }
    if forward {
        *cursor = (*cursor + 1).min(len - 1);
    } else {
        *cursor = cursor.saturating_sub(1);
    }
}

fn page_move(cursor: &mut usize, len: usize, visible: usize, forward: bool) {
    if len == 0 {
        *cursor = 0;
        return;
    }
    let step = visible.max(1);
    if forward {
        *cursor = (*cursor + step).min(len - 1);
    } else {
        *cursor = cursor.saturating_sub(step);
    }
}

pub struct ZoxideModal {
    pub query: String,
    pub results: Vec<(f64, PathBuf)>,
    all: Vec<(f64, PathBuf)>,
    pub cursor: usize,
    pub offset: usize,
    pub error: Option<String>,
}

impl ZoxideModal {
    fn new() -> Self {
        let mut modal = Self {
            query: String::new(),
            results: Vec::new(),
            all: Vec::new(),
            cursor: 0,
            offset: 0,
            error: None,
        };
        match std::process::Command::new("zoxide")
            .args(["query", "-l", "-s"])
            .output()
        {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let line = line.trim_start();
                    if line.is_empty() {
                        continue;
                    }
                    let Some(pos) = line.find(char::is_whitespace) else {
                        continue;
                    };
                    let score = line[..pos].parse::<f64>().unwrap_or(0.0);
                    let path = line[pos..].trim_start();
                    if !path.is_empty() {
                        modal.all.push((score, PathBuf::from(path)));
                    }
                }
                modal.refresh();
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                modal.error = Some(if stderr.is_empty() {
                    "zoxide query failed".to_string()
                } else {
                    stderr
                });
            }
            Err(e) => {
                modal.error = Some(format!("zoxide not available: {e}"));
            }
        }
        modal
    }

    fn refresh(&mut self) {
        let terms: Vec<String> = self
            .query
            .split_whitespace()
            .map(|s| s.to_lowercase())
            .collect();
        self.results = self
            .all
            .iter()
            .filter(|(_, p)| {
                let s = p.to_string_lossy().to_lowercase();
                terms.iter().all(|t| s.contains(t))
            })
            .cloned()
            .collect();
        self.cursor = 0;
        self.offset = 0;
    }

    pub fn clamp_offset(&mut self, visible: usize) {
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if visible > 0 && self.cursor >= self.offset + visible {
            self.offset = self.cursor + 1 - visible;
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return ModalOutcome::Close,
            KeyCode::Enter => {
                if let Some((_, path)) = self.results.get(self.cursor) {
                    return ModalOutcome::Goto(path.clone());
                }
                return ModalOutcome::Close;
            }
            KeyCode::Up => move_cursor(&mut self.cursor, self.results.len(), false),
            KeyCode::Down => move_cursor(&mut self.cursor, self.results.len(), true),
            KeyCode::PageUp => page_move(&mut self.cursor, self.results.len(), 10, false),
            KeyCode::PageDown => page_move(&mut self.cursor, self.results.len(), 10, true),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => {
                self.cursor = self.results.len().saturating_sub(1);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.refresh();
            }
            KeyCode::Char('c') if ctrl => return ModalOutcome::Close,
            KeyCode::Char('j') if ctrl => move_cursor(&mut self.cursor, self.results.len(), true),
            KeyCode::Char('k') if ctrl => move_cursor(&mut self.cursor, self.results.len(), false),
            KeyCode::Char('n') if ctrl => move_cursor(&mut self.cursor, self.results.len(), true),
            KeyCode::Char('p') if ctrl => move_cursor(&mut self.cursor, self.results.len(), false),
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.refresh();
            }
            KeyCode::Char('w') if ctrl => {
                while self.query.ends_with(' ') {
                    self.query.pop();
                }
                while let Some(c) = self.query.chars().last() {
                    if c.is_whitespace() {
                        break;
                    }
                    self.query.pop();
                }
                self.refresh();
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.query.push(c);
                self.refresh();
            }
            _ => {}
        }
        ModalOutcome::None
    }
}

pub struct FindHit {
    pub path: PathBuf,
    pub is_dir: bool,
}

struct FdMsg {
    seq: u64,
    hits: Vec<FindHit>,
    error: Option<String>,
}

pub struct FindModal {
    pub query: String,
    pub results: Vec<FindHit>,
    pub cursor: usize,
    pub offset: usize,
    pub error: Option<String>,
    pub loading: bool,
    cwd: PathBuf,
    show_hidden: bool,
    seq: u64,
    rx: Receiver<FdMsg>,
    tx: Sender<FdMsg>,
}

impl FindModal {
    fn new(cwd: PathBuf, show_hidden: bool) -> Self {
        let (tx, rx) = channel();
        let mut modal = Self {
            query: String::new(),
            results: Vec::new(),
            cursor: 0,
            offset: 0,
            error: None,
            loading: false,
            cwd,
            show_hidden,
            seq: 0,
            rx,
            tx,
        };
        modal.spawn_query();
        modal
    }

    fn spawn_query(&mut self) {
        self.seq += 1;
        let seq = self.seq;
        let tx = self.tx.clone();
        let cwd = self.cwd.clone();
        let query = self.query.clone();
        let show_hidden = self.show_hidden;
        self.loading = true;
        std::thread::spawn(move || {
            let mut cmd = std::process::Command::new("fd");
            cmd.arg("--max-results")
                .arg("200")
                .arg("--color")
                .arg("never");
            if show_hidden {
                cmd.arg("--hidden");
            }
            if !query.is_empty() {
                cmd.arg("--").arg(&query);
            }
            cmd.current_dir(&cwd);
            match cmd.output() {
                Ok(out) if out.status.success() => {
                    let text = String::from_utf8_lossy(&out.stdout);
                    let mut hits = Vec::new();
                    for line in text.lines() {
                        let line = line.trim_end_matches('/');
                        if line.is_empty() {
                            continue;
                        }
                        let path = cwd.join(line);
                        let is_dir = std::fs::metadata(&path)
                            .map(|m| m.is_dir())
                            .unwrap_or(false);
                        hits.push(FindHit { path, is_dir });
                    }
                    let _ = tx.send(FdMsg {
                        seq,
                        hits,
                        error: None,
                    });
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let _ = tx.send(FdMsg {
                        seq,
                        hits: Vec::new(),
                        error: Some(if stderr.is_empty() {
                            "fd failed".to_string()
                        } else {
                            stderr
                        }),
                    });
                }
                Err(e) => {
                    let _ = tx.send(FdMsg {
                        seq,
                        hits: Vec::new(),
                        error: Some(format!(
                            "fd not available: {e} (install fd or set find_file_support)"
                        )),
                    });
                }
            }
        });
    }

    fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            if msg.seq != self.seq {
                continue;
            }
            self.loading = false;
            self.error = msg.error;
            if self.error.is_none() {
                self.results = msg.hits;
                self.cursor = 0;
                self.offset = 0;
            }
        }
    }

    pub fn clamp_offset(&mut self, visible: usize) {
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if visible > 0 && self.cursor >= self.offset + visible {
            self.offset = self.cursor + 1 - visible;
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return ModalOutcome::Close,
            KeyCode::Enter => {
                if let Some(hit) = self.results.get(self.cursor) {
                    return if hit.is_dir {
                        ModalOutcome::Goto(hit.path.clone())
                    } else {
                        ModalOutcome::GotoSelect(hit.path.clone())
                    };
                }
                return ModalOutcome::Close;
            }
            KeyCode::Up => move_cursor(&mut self.cursor, self.results.len(), false),
            KeyCode::Down => move_cursor(&mut self.cursor, self.results.len(), true),
            KeyCode::PageUp => page_move(&mut self.cursor, self.results.len(), 10, false),
            KeyCode::PageDown => page_move(&mut self.cursor, self.results.len(), 10, true),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => {
                self.cursor = self.results.len().saturating_sub(1);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.spawn_query();
            }
            KeyCode::Char('c') if ctrl => return ModalOutcome::Close,
            KeyCode::Char('j') if ctrl => move_cursor(&mut self.cursor, self.results.len(), true),
            KeyCode::Char('k') if ctrl => move_cursor(&mut self.cursor, self.results.len(), false),
            KeyCode::Char('n') if ctrl => move_cursor(&mut self.cursor, self.results.len(), true),
            KeyCode::Char('p') if ctrl => move_cursor(&mut self.cursor, self.results.len(), false),
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.spawn_query();
            }
            KeyCode::Char('w') if ctrl => {
                while self.query.ends_with(' ') {
                    self.query.pop();
                }
                while let Some(c) = self.query.chars().last() {
                    if c.is_whitespace() {
                        break;
                    }
                    self.query.pop();
                }
                self.spawn_query();
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.query.push(c);
                self.spawn_query();
            }
            _ => {}
        }
        ModalOutcome::None
    }
}
