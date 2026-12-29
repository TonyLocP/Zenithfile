use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

pub enum Modal {
    Zoxide(ZoxideModal),
    Find(FindModal),
    Rg(FindModal),
    Help(HelpModal),
    Meta(MetaModal),
    Sort(SortModal),
    OpenWith(OpenWithModal),
    Cd(CdModal),
}

pub struct CdModal {
    pub cwd: PathBuf,
    pub dirs: Vec<PathBuf>,
    pub query: String,
    pub cursor: usize,
    pub offset: usize,
}

impl CdModal {
    fn new(cwd: PathBuf) -> Self {
        let mut dirs = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&cwd) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                }
            }
        }
        dirs.sort_by(|a, b| {
            let an = a.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            let bn = b.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            an.cmp(&bn)
        });
        Self {
            cwd,
            dirs,
            query: String::new(),
            cursor: 0,
            offset: 0,
        }
    }

    pub fn visible_indices(&self) -> Vec<usize> {
        if self.query.is_empty() {
            return (0..self.dirs.len()).collect();
        }
        self.dirs
            .iter()
            .enumerate()
            .filter(|(_, path)| {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let rel = path
                    .strip_prefix(&self.cwd)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| path.to_string_lossy().to_string());
                fuzzy_matches(&name, &self.query) || fuzzy_matches(&rel, &self.query)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn clamp_offset(&mut self, visible: usize, len: usize) {
        if self.cursor >= len {
            self.cursor = len.saturating_sub(1);
        }
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if visible > 0 && self.cursor >= self.offset + visible {
            self.offset = self.cursor + 1 - visible;
        }
    }

    fn target(&self) -> Option<PathBuf> {
        if !self.query.trim().is_empty() {
            let q = self.query.trim();
            let candidate = if Path::new(q).is_absolute() {
                PathBuf::from(q)
            } else {
                self.cwd.join(q)
            };
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        let visible = self.visible_indices();
        visible
            .get(self.cursor)
            .and_then(|&i| self.dirs.get(i).cloned())
    }

    fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let visible_len = self.visible_indices().len();
        match key.code {
            KeyCode::Esc => return ModalOutcome::Close,
            KeyCode::Enter => {
                return match self.target() {
                    Some(path) => ModalOutcome::Goto(path),
                    None => ModalOutcome::Close,
                };
            }
            KeyCode::Up => move_cursor(&mut self.cursor, visible_len, false),
            KeyCode::Down => move_cursor(&mut self.cursor, visible_len, true),
            KeyCode::PageUp => page_move(&mut self.cursor, visible_len, 10, false),
            KeyCode::PageDown => page_move(&mut self.cursor, visible_len, 10, true),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = visible_len.saturating_sub(1),
            KeyCode::Backspace => {
                self.query.pop();
                self.cursor = 0;
                self.offset = 0;
            }
            KeyCode::Char('c') if ctrl => return ModalOutcome::Close,
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.cursor = 0;
                self.offset = 0;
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
                self.cursor = 0;
                self.offset = 0;
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.query.push(c);
                self.cursor = 0;
                self.offset = 0;
            }
            _ => {}
        }
        ModalOutcome::None
    }
}

/// A program that can open the hovered file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramChoice {
    pub name: String,
    pub detail: String,
    pub program: String,
    /// Arguments before the file path. Desktop entries may contain `%f`, `%u`
    /// and other field codes; a missing file code appends the path.
    pub template: Vec<String>,
    pub terminal: bool,
    /// Desktop entry file name, e.g. `org.kde.gwenview.desktop`.
    pub desktop_id: Option<String>,
}

impl ProgramChoice {
    /// Command line to store in `[open_with]`, preserving field codes.
    pub fn command_line(&self) -> String {
        let mut parts = vec![self.program.clone()];
        parts.extend(self.template.iter().cloned());
        parts
            .iter()
            .map(|part| {
                if part.is_empty()
                    || part.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'')
                {
                    format!("\"{}\"", part.replace('\\', "\\\\").replace('"', "\\\""))
                } else {
                    part.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn args_for(&self, target: &Path) -> Vec<String> {
        let path = target.display().to_string();
        let mut out = Vec::new();
        let mut used = false;
        for token in &self.template {
            let mut replaced = String::new();
            let mut chars = token.chars();
            while let Some(c) = chars.next() {
                if c != '%' {
                    replaced.push(c);
                    continue;
                }
                match chars.next() {
                    Some('%') => replaced.push('%'),
                    Some('f') | Some('F') | Some('u') | Some('U') => {
                        replaced.push_str(&path);
                        used = true;
                    }
                    Some(_) => {}
                    None => replaced.push('%'),
                }
            }
            out.push(replaced);
        }
        if !used {
            out.push(path);
        }
        out
    }
}

/// Programs that run inside the terminal. They suspend the TUI and take over
/// the current terminal on top of it, like Yazi.
pub fn is_terminal_program(program: &str) -> bool {
    let name = Path::new(program)
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| program.to_lowercase());
    const TERMINAL: &[&str] = &[
        "nvim", "vim", "vi", "view", "vimdiff", "nvimdiff", "nano", "pico", "micro", "ne",
        "ed", "ex", "emacs", "emacsclient", "hx", "helix", "kak", "kakoune", "joe", "mcedit",
        "less", "more", "man", "tmux", "screen", "ranger", "yazi", "lazygit", "tig", "htop",
        "btop", "top", "ncdu", "lf", "mc", "cmus", "ncmpcpp", "mutt",
    ];
    if TERMINAL.contains(&name.as_str()) {
        return true;
    }
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(value) = std::env::var(var) {
            if let Some(first) = value.split_whitespace().next() {
                let base = Path::new(first)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !base.is_empty() && base == name {
                    return true;
                }
            }
        }
    }
    false
}

/// Split an `[open_with]` command into the program and its arguments for a
/// target file, expanding `%f`/`%u` field codes like desktop entries.
pub fn command_parts(command: &str, target: &Path) -> Option<(String, Vec<String>)> {
    let words = split_exec(command);
    let (program, template) = words.split_first()?;
    if program.trim().is_empty() {
        return None;
    }
    let choice = ProgramChoice {
        name: program.clone(),
        detail: String::new(),
        program: program.clone(),
        template: template.to_vec(),
        terminal: is_terminal_program(program),
        desktop_id: None,
    };
    Some((program.clone(), choice.args_for(target)))
}

pub struct OpenWithModal {
    pub target: PathBuf,
    pub all: Vec<ProgramChoice>,
    pub query: String,
    pub cursor: usize,
    pub offset: usize,
}

impl OpenWithModal {
    fn new(target: PathBuf, open_with: &HashMap<String, String>) -> Self {
        Self {
            target,
            all: program_choices(open_with),
            query: String::new(),
            cursor: 0,
            offset: 0,
        }
    }

    pub fn visible_indices(&self) -> Vec<usize> {
        if self.query.is_empty() {
            return (0..self.all.len()).collect();
        }
        self.all
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                fuzzy_matches(&p.name, &self.query)
                    || fuzzy_matches(&p.detail, &self.query)
                    || fuzzy_matches(&p.program, &self.query)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn clamp_offset(&mut self, visible: usize, len: usize) {
        if self.cursor >= len {
            self.cursor = len.saturating_sub(1);
        }
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if visible > 0 && self.cursor >= self.offset + visible {
            self.offset = self.cursor + 1 - visible;
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let visible_len = self.visible_indices().len();
        match key.code {
            KeyCode::Esc => return ModalOutcome::Close,
            KeyCode::Char('s') if ctrl => {
                let visible = self.visible_indices();
                if let Some(&idx) = visible.get(self.cursor) {
                    return ModalOutcome::SetDefault(self.all[idx].clone());
                }
                return ModalOutcome::None;
            }
            KeyCode::Enter => {
                let visible = self.visible_indices();
                if let Some(&idx) = visible.get(self.cursor) {
                    return ModalOutcome::Launch(self.all[idx].clone());
                }
                return ModalOutcome::Close;
            }
            KeyCode::Up => move_cursor(&mut self.cursor, visible_len, false),
            KeyCode::Down => move_cursor(&mut self.cursor, visible_len, true),
            KeyCode::PageUp => page_move(&mut self.cursor, visible_len, 10, false),
            KeyCode::PageDown => page_move(&mut self.cursor, visible_len, 10, true),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => {
                self.cursor = visible_len.saturating_sub(1);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.cursor = 0;
                self.offset = 0;
            }
            KeyCode::Char('c') if ctrl => return ModalOutcome::Close,
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.cursor = 0;
                self.offset = 0;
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
                self.cursor = 0;
                self.offset = 0;
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.query.push(c);
                self.cursor = 0;
                self.offset = 0;
            }
            _ => {}
        }
        ModalOutcome::None
    }
}

/// Split a command or desktop `Exec` line into words, honoring quotes.
fn split_exec(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' && q == '"' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                } else if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_token = true;
                }
                '\\' => {
                    in_token = true;
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        out.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                c => {
                    cur.push(c);
                    in_token = true;
                }
            },
        }
    }
    if in_token {
        out.push(cur);
    }
    out
}

fn parse_desktop_file(path: &Path) -> Option<ProgramChoice> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut kind: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "Type" => kind = Some(value.to_string()),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    if no_display || hidden || kind.as_deref() != Some("Application") {
        return None;
    }
    let name = name.filter(|n| !n.is_empty())?;
    let words = split_exec(exec.as_deref()?);
    let mut words = words.into_iter();
    let program = words.next()?;
    let template: Vec<String> = words.collect();
    Some(ProgramChoice {
        name,
        detail: "application".to_string(),
        program,
        template,
        terminal,
        desktop_id: path.file_name().map(|n| n.to_string_lossy().to_string()),
    })
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            dirs.push(PathBuf::from(xdg).join("applications"));
        }
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS") {
        for dir in std::env::split_paths(&data_dirs) {
            if !dir.as_os_str().is_empty() {
                dirs.push(dir.join("applications"));
            }
        }
    } else {
        dirs.push(PathBuf::from("/usr/local/share/applications"));
        dirs.push(PathBuf::from("/usr/share/applications"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/flatpak/exports/share/applications"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs
}

fn desktop_applications() -> Vec<ProgramChoice> {
    let mut apps = Vec::new();
    let mut seen_files: HashSet<std::ffi::OsString> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for dir in application_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|e| e == "desktop").unwrap_or(false))
            .collect();
        paths.sort();
        for path in paths {
            if let Some(file_name) = path.file_name() {
                if !seen_files.insert(file_name.to_os_string()) {
                    continue;
                }
            }
            if let Some(app) = parse_desktop_file(&path) {
                let key = app.name.to_lowercase();
                if seen_names.insert(key) {
                    apps.push(app);
                }
            }
        }
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

/// Build the program list: configured `[open_with]` entries, `xdg-open`,
/// then installed desktop applications.
pub fn program_choices(open_with: &HashMap<String, String>) -> Vec<ProgramChoice> {
    let mut out = Vec::new();
    let mut by_command: HashMap<String, Vec<String>> = HashMap::new();
    for (ext, cmd) in open_with {
        if !cmd.trim().is_empty() {
            by_command.entry(cmd.clone()).or_default().push(ext.clone());
        }
    }
    let mut configured: Vec<(String, Vec<String>)> = by_command.into_iter().collect();
    configured.sort_by(|a, b| a.1.cmp(&b.1));
    let desktop = desktop_applications();
    for (cmd, mut exts) in configured {
        let words = split_exec(&cmd);
        let Some((program, template)) = words.split_first() else {
            continue;
        };
        exts.sort();
        // Match a configured command to its desktop entry so setting it as the
        // default can also update the system-wide MIME default.
        let program_base = Path::new(program)
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let desktop_id = desktop
            .iter()
            .find(|app| {
                app.name.eq_ignore_ascii_case(program)
                    || Path::new(&app.program)
                        .file_name()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .as_deref()
                        == Some(program_base.as_str())
            })
            .and_then(|app| app.desktop_id.clone());
        out.push(ProgramChoice {
            name: program.clone(),
            detail: format!("open_with · .{}", exts.join(", .")),
            program: program.clone(),
            template: template.to_vec(),
            terminal: is_terminal_program(program),
            desktop_id,
        });
    }
    out.push(ProgramChoice {
        name: "xdg-open".to_string(),
        detail: "default".to_string(),
        program: "xdg-open".to_string(),
        template: Vec::new(),
        terminal: false,
        desktop_id: None,
    });
    for app in desktop {
        if !out
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&app.name))
        {
            out.push(app);
        }
    }
    out
}

pub struct HelpModal {
    pub offset: usize,
    pub filter: String,
    pub filtering: bool,
}

pub struct MetaModal {
    pub offset: usize,
    pub cursor: usize,
    pub c_pending: bool,
}

pub struct SortModal {
    pub cursor: usize,
}

pub const SORT_OPTIONS: &[&str] = &["Name", "Size", "Date Modified", "Type", "Natural"];

pub struct HelpSection {
    pub title: &'static str,
    pub entries: &'static [(&'static str, &'static str)],
}

#[derive(Clone, Copy)]
pub enum HelpRow {
    Header(&'static str),
    Entry(&'static str, &'static str),
}

pub const HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Navigation",
        entries: &[
            ("h j k l", "parent, down, up, enter"),
            ("gg / G", "top / bottom"),
            ("H M L", "viewport top / middle / bottom"),
            ("ctrl+d / ctrl+u", "page down / page up"),
            ("ctrl+f / ctrl+b", "page down / page up"),
            ("ctrl+o / ctrl+i", "directory history back / forward"),
            ("J / K", "scroll the preview down / up"),
            ("s / z / Z", "fd finder / zoxide / fzf finder"),
            ("S", "search file contents with ripgrep (:rg <pattern>)"),
            ("g<space>", "jump to a subdirectory of the current directory"),
            ("gh gc gd gp gv gt gT gr", "home, config, Downloads, Pictures, Videos, trash, /tmp, /"),
            ("gf / g.", "follow the hovered symlink / toggle hidden files"),
            ("g/", "fuzzy-filter the panel (Esc clears)"),
            ("/ n N", "search, next match, previous match"),
        ],
    },
    HelpSection {
        title: "Selection",
        entries: &[
            ("Enter / o", "open the hovered directory or file"),
            ("space", "select the hovered item and move down"),
            ("selection", "stays selected across directories; Esc clears it"),
            ("A / Esc", "select all / clear the selection"),
            ("v", "visual mode (y/d/x act on the range)"),
            ("shift+up/down", "extend the selection"),
            ("P", "pin or unpin the current directory"),
            ("shift+O", "open with a chosen program; ctrl+s sets the default for that file type"),
            ("Tab", "file info spotter: j/k move, h/l previous/next file, y copy line, cc copy value"),
        ],
    },
    HelpSection {
        title: "File Operations",
        entries: &[
            ("dd xx yy", "trash, cut, yank (also d2j, dG, dgg)"),
            ("y / x", "yank or cut; paths go to the system clipboard at once"),
            ("p", "paste the clipboard"),
            ("X", "clear the clipboard"),
            ("u / ctrl+r", "undo / redo"),
            (".", "repeat the last trash, cut or paste"),
            ("a / r", "create (end with / for a directory) / rename"),
            ("e / E / :e", "edit the file, the cwd, or a path"),
            ("D", "delete permanently after confirmation (no undo)"),
            ("ctrl+a / ctrl+e", "zip the selection / extract the archive"),
            ("shift+left/right", "seek a video preview back / forward 5 seconds"),
            ("!", "play the hovered video with mpv"),
            (":plugin name [args]", "run a Lua plugin (:plugins lists them)"),
            ("Q / q", "quit and cd the shell / quit without changing directory"),
        ],
    },
    HelpSection {
        title: "Copy Paths",
        entries: &[
            ("cc cd cf cn cw", "copy path, dir, filename, stem, cwd"),
            ("cC cD", "copy file:// URL, directory URL"),
        ],
    },
    HelpSection {
        title: "Sorting & Linemode",
        entries: &[
            (", a / A", "sort by name (reverse)"),
            (", s / S", "sort by size (reverse)"),
            (", m / M", "sort by modified time (reverse)"),
            (", e / E", "sort by extension (reverse)"),
            (", n / N", "sort naturally (reverse)"),
            (", r", "reverse the sort"),
            ("m s / p / m / o / n", "linemode: size, permissions, modified time, owner, none"),
        ],
    },
    HelpSection {
        title: "Tabs",
        entries: &[
            ("t t / ctrl+t", "new tab in the current directory"),
            ("1-9 / [ ]", "switch to a numbered tab / previous / next tab"),
            ("{ }", "swap the current tab with the previous / next tab"),
            ("t c", "close the current tab (quits when it is the last)"),
            ("ctrl+c", "close the current panel, then the tab (quits after the last tab)"),
            ("t r", "rename the current tab (:tabrename <name>)"),
        ],
    },
    HelpSection {
        title: "Panels & Footer",
        entries: &[
            ("f / F", "toggle the preview / footer"),
            ("ctrl+n / ctrl+w, t n / t w", "new panel (split) / close panel"),
            ("shift+Tab / t ] / t [", "previous / next / previous panel"),
            ("ctrl+s", "focus the sidebar and back (toggle)"),
            ("ctrl+p", "focus the processes panel (even when empty)"),
            ("I / ctrl+m", "metadata for the hovered file"),
            ("ctrl+l", "refresh"),
        ],
    },
    HelpSection {
        title: "Commands & Misc",
        entries: &[
            (":", "command line (:cd :open :split :sort :filter :e ...; otherwise shell)"),
            (">", "SPF prompt (open/split/cd)"),
            ("q / Q", "quit (asks first while jobs run) / quit and cd"),
            ("?", "help; / fuzzy-searches the entries, q closes"),
        ],
    },
];

impl MetaModal {
    fn new() -> Self {
        Self {
            offset: 0,
            cursor: 0,
            c_pending: false,
        }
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

    /// The help rows that match the current fuzzy filter.
    pub fn visible(&self) -> Vec<HelpRow> {
        if self.filter.is_empty() {
            let mut rows = Vec::new();
            for section in HELP_SECTIONS {
                rows.push(HelpRow::Header(section.title));
                for (key, desc) in section.entries {
                    rows.push(HelpRow::Entry(key, desc));
                }
            }
            return rows;
        }
        let mut rows = Vec::new();
        for section in HELP_SECTIONS {
            let title_matches = fuzzy_matches(section.title, &self.filter);
            let matched: Vec<(&'static str, &'static str)> = section
                .entries
                .iter()
                .copied()
                .filter(|(key, desc)| {
                    title_matches
                        || fuzzy_matches(key, &self.filter)
                        || fuzzy_matches(desc, &self.filter)
                })
                .collect();
            if !matched.is_empty() {
                rows.push(HelpRow::Header(section.title));
                for (key, desc) in matched {
                    rows.push(HelpRow::Entry(key, desc));
                }
            }
        }
        rows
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
    Launch(ProgramChoice),
    SetDefault(ProgramChoice),
}


/// Treat Ctrl+J/K and Ctrl+N/P as down/up in every modal. Some terminals
/// report Ctrl+J as a newline or Enter-like key, so normalize all spellings.
fn normalize_nav_key(key: KeyEvent) -> KeyEvent {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return key;
    }
    let code = match key.code {
        KeyCode::Char('j') | KeyCode::Char('J') | KeyCode::Char('\n') => KeyCode::Down,
        KeyCode::Char('k') | KeyCode::Char('K') => KeyCode::Up,
        KeyCode::Char('n') | KeyCode::Char('N') => KeyCode::Down,
        KeyCode::Char('p') | KeyCode::Char('P') => KeyCode::Up,
        // Keep Ctrl for every other key (Ctrl+C cancel, Ctrl+S set default, ...).
        _ => return key,
    };
    KeyEvent::new(code, KeyModifiers::NONE)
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
            Modal::Find(f) | Modal::Rg(f) => {
                move_cursor_n(&mut f.cursor, f.results.len(), step, !up)
            }
            Modal::Sort(s) => {
                let max = SORT_OPTIONS.len().saturating_sub(1);
                s.cursor = if up {
                    s.cursor.saturating_sub(step)
                } else {
                    (s.cursor + step).min(max)
                };
            }
            Modal::OpenWith(o) => {
                let len = o.visible_indices().len();
                move_cursor_n(&mut o.cursor, len, step, !up);
            }
            Modal::Cd(c) => {
                let len = c.visible_indices().len();
                move_cursor_n(&mut c.cursor, len, step, !up);
            }
        }
    }

    pub fn zoxide() -> Self {
        Modal::Zoxide(ZoxideModal::new())
    }

    pub fn find(cwd: PathBuf, show_hidden: bool) -> Self {
        Modal::Find(FindModal::new(cwd, show_hidden))
    }

    pub fn rg(cwd: PathBuf, show_hidden: bool, query: String) -> Self {
        Modal::Rg(FindModal::new_rg(cwd, show_hidden, query))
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

    pub fn open_with(target: PathBuf, open_with: &HashMap<String, String>) -> Self {
        Modal::OpenWith(OpenWithModal::new(target, open_with))
    }

    pub fn cd(cwd: PathBuf) -> Self {
        Modal::Cd(CdModal::new(cwd))
    }

    pub fn tick(&mut self) {
        match self {
            Modal::Find(f) | Modal::Rg(f) => f.tick(),
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ModalOutcome {
        let key = normalize_nav_key(key);
        match self {
            Modal::Zoxide(z) => z.handle_key(key),
            Modal::Find(f) | Modal::Rg(f) => f.handle_key(key),
            Modal::Help(h) => h.handle_key(key),
            Modal::Meta(m) => m.handle_key(key, 64),
            Modal::Sort(s) => s.handle_key(key),
            Modal::OpenWith(o) => o.handle_key(key),
            Modal::Cd(c) => c.handle_key(key),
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
    /// `rg` match: line number and matched line text.
    pub line: Option<(u32, String)>,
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
    pub cwd: PathBuf,
    show_hidden: bool,
    rg: bool,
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
            rg: false,
            seq: 0,
            rx,
            tx,
        };
        modal.spawn_query();
        modal
    }

    fn new_rg(cwd: PathBuf, show_hidden: bool, query: String) -> Self {
        let (tx, rx) = channel();
        let mut modal = Self {
            query,
            results: Vec::new(),
            cursor: 0,
            offset: 0,
            error: None,
            loading: false,
            cwd,
            show_hidden,
            rg: true,
            seq: 0,
            rx,
            tx,
        };
        if !modal.query.trim().is_empty() {
            modal.spawn_query();
        }
        modal
    }

    fn spawn_query(&mut self) {
        self.seq += 1;
        let seq = self.seq;
        let tx = self.tx.clone();
        let cwd = self.cwd.clone();
        let query = self.query.clone();
        let show_hidden = self.show_hidden;
        if self.rg && query.trim().is_empty() {
            self.loading = false;
            self.results.clear();
            self.error = None;
            return;
        }
        self.loading = true;
        let rg = self.rg;
        std::thread::spawn(move || {
            if rg {
                let mut cmd = std::process::Command::new("rg");
                cmd.args([
                    "--line-number",
                    "--no-heading",
                    "--color",
                    "never",
                    "--smart-case",
                    "--max-count",
                    "200",
                ]);
                if show_hidden {
                    cmd.arg("--hidden");
                }
                cmd.arg("--").arg(query.trim()).arg(".");
                cmd.current_dir(&cwd);
                match cmd.output() {
                    Ok(out) => {
                        let ok_code = out.status.success() || out.status.code() == Some(1);
                        if ok_code {
                            let text = String::from_utf8_lossy(&out.stdout);
                            let mut hits = Vec::new();
                            for line in text.lines() {
                                let mut parts = line.splitn(3, ':');
                                let file = parts.next().unwrap_or("");
                                let number = parts.next().and_then(|n| n.parse::<u32>().ok());
                                let rest = parts.next().unwrap_or("").trim_end();
                                let (Some(number), true) = (number, !file.is_empty()) else {
                                    continue;
                                };
                                hits.push(FindHit {
                                    path: cwd.join(file),
                                    is_dir: false,
                                    line: Some((number, rest.to_string())),
                                });
                            }
                            let _ = tx.send(FdMsg {
                                seq,
                                hits,
                                error: None,
                            });
                        } else {
                            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                            let _ = tx.send(FdMsg {
                                seq,
                                hits: Vec::new(),
                                error: Some(if stderr.is_empty() {
                                    "rg failed".to_string()
                                } else {
                                    stderr
                                }),
                            });
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(FdMsg {
                            seq,
                            hits: Vec::new(),
                            error: Some(format!("rg not available: {e}")),
                        });
                    }
                }
                return;
            }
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
                        hits.push(FindHit {
                            path,
                            is_dir,
                            line: None,
                        });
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn ctrl_jk_move_down_and_up() {
        let down = normalize_nav_key(ctrl('j'));
        assert_eq!(down.code, KeyCode::Down);
        let up = normalize_nav_key(ctrl('k'));
        assert_eq!(up.code, KeyCode::Up);
        // Some terminals report Ctrl+J as a newline.
        let newline = normalize_nav_key(KeyEvent::new(KeyCode::Char('\n'), KeyModifiers::CONTROL));
        assert_eq!(newline.code, KeyCode::Down);
    }

    #[test]
    fn open_with_modal_moves_with_ctrl_jk() {
        let mut modal = Modal::OpenWith(OpenWithModal {
            target: PathBuf::from("/tmp/file.txt"),
            all: vec![
                ProgramChoice {
                    name: "app-a".to_string(),
                    detail: String::new(),
                    program: "app-a".to_string(),
                    template: Vec::new(),
                    terminal: false,
                    desktop_id: None,
                },
                ProgramChoice {
                    name: "app-b".to_string(),
                    detail: String::new(),
                    program: "app-b".to_string(),
                    template: Vec::new(),
                    terminal: false,
                    desktop_id: None,
                },
                ProgramChoice {
                    name: "app-c".to_string(),
                    detail: String::new(),
                    program: "app-c".to_string(),
                    template: Vec::new(),
                    terminal: false,
                    desktop_id: None,
                },
            ],
            query: String::new(),
            cursor: 0,
            offset: 0,
        });
        let _ = modal.handle_key(ctrl('j'));
        let _ = modal.handle_key(ctrl('j'));
        let _ = modal.handle_key(ctrl('k'));
        match modal {
            Modal::OpenWith(o) => assert_eq!(o.cursor, 1),
            _ => panic!("wrong modal"),
        }
    }

    #[test]
    fn terminal_programs_are_detected() {
        assert!(is_terminal_program("nvim"));
        assert!(is_terminal_program("/usr/bin/vim"));
        assert!(is_terminal_program("nano"));
        assert!(!is_terminal_program("xdg-open"));
        assert!(!is_terminal_program("mpv"));
        assert!(!is_terminal_program("feh"));
    }

    #[test]
    fn program_choice_expands_desktop_field_codes() {
        let choice = ProgramChoice {
            name: "Viewer".to_string(),
            detail: String::new(),
            program: "viewer".to_string(),
            template: vec!["--title=%f".to_string(), "%U".to_string(), "%i".to_string()],
            terminal: false,
            desktop_id: None,
        };
        let args = choice.args_for(Path::new("/tmp/a b.png"));
        assert_eq!(args, vec!["--title=/tmp/a b.png", "/tmp/a b.png", ""]);
        // No file code: the path is appended.
        let appended = ProgramChoice {
            template: vec!["--raw".to_string()],
            ..choice
        };
        assert_eq!(
            appended.args_for(Path::new("/tmp/x")),
            vec!["--raw", "/tmp/x"]
        );
    }

    #[test]
    fn exec_splitting_handles_quotes() {
        assert_eq!(
            split_exec("env FOO=1 viewer --flag 'a b' \"c\\\"d\" %U"),
            vec!["env", "FOO=1", "viewer", "--flag", "a b", "c\"d", "%U"]
        );
    }
}
