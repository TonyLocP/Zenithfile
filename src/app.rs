use crate::clipboard;
use crate::config::{self, Config, Palette};
use crate::fs::{self, Entry, TrashItem};
use crate::modal::Modal;
use crate::vim::{self, Action, Mode, Motion, Vim};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border::Set as BorderSet;
use ratatui::text::{Line, Span};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Panel {
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub offset: usize,
    pub view_height: usize,
    pub selected: HashSet<PathBuf>,
    pub error: Option<String>,
    pub sort: fs::SortKey,
    pub reverse: bool,
    pub case_sensitive: bool,
    pub filter: String,
}

impl Panel {
    fn new(cwd: PathBuf, show_hidden: bool) -> Self {
        let mut p = Self {
            cwd,
            entries: Vec::new(),
            cursor: 0,
            offset: 0,
            view_height: 20,
            selected: HashSet::new(),
            error: None,
            sort: fs::SortKey::Name,
            reverse: false,
            case_sensitive: false,
            filter: String::new(),
        };
        p.reload(show_hidden, None);
        p
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.cursor)
    }

    fn reload(&mut self, show_hidden: bool, select: Option<&str>) {
        match fs::list_dir(&self.cwd, show_hidden) {
            Ok(mut entries) => {
                fs::sort_entries(&mut entries, self.sort, self.reverse, self.case_sensitive);
                if !self.filter.is_empty() {
                    entries.retain(|entry| fuzzy_match(&entry.name, &self.filter));
                }
                self.entries = entries;
                self.error = None;
                if let Some(name) = select {
                    if let Some(i) = self.entries.iter().position(|e| e.name == name) {
                        self.cursor = i;
                    }
                }
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(e.to_string());
            }
        }
        if self.entries.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len() - 1;
        }
        self.offset = 0;
        if self.selected.iter().any(|p| !p.exists()) {
            self.selected.retain(|p| p.exists());
        }
    }
}

pub enum SidebarRow {
    Header { icon: &'static str, title: String },
    Item { icon: &'static str, label: String, path: PathBuf },
}

pub struct Sidebar {
    pub rows: Vec<SidebarRow>,
    pub cursor: usize,
    pub filter: String,
    pub filter_input: bool,
}

impl Sidebar {
    fn build(sections: &[String]) -> Self {
        let home = config::home_dir();
        let mut rows = Vec::new();
        let pinned: &[(&str, &str, &str)] = &[
            ("\u{f02dc}", "Home", ""),
            ("\u{f01c4}", "Desktop", "Desktop"),
            ("\u{f03d4}", "Downloads", "Downloads"),
            ("\u{f0219}", "Documents", "Documents"),
            ("\u{f02e9}", "Pictures", "Pictures"),
            ("\u{f0381}", "Videos", "Videos"),
            ("\u{266c}", "Music", "Music"),
            ("\u{f03e2}", "Templates", "Templates"),
            ("\u{f0ac}", "PublicShare", "Public"),
        ];
        let mut home_rows = Vec::new();
        for (icon, label, sub) in pinned {
            let p = if sub.is_empty() { home.clone() } else { home.join(sub) };
            if p.exists() {
                home_rows.push(SidebarRow::Item {
                    icon,
                    label: (*label).to_string(),
                    path: p,
                });
            }
        }
        let trash = config::trash_dir();
        if trash.exists() {
            home_rows.push(SidebarRow::Item {
                icon: "\u{f1f8}",
                label: "Trash".to_string(),
                path: trash,
            });
        }

        let mut pinned_rows = Vec::new();
        let pins = config::load_pinned_dirs();
        if !pins.is_empty() {
            pinned_rows.push(SidebarRow::Header {
                icon: "\u{f097}",
                title: "Pinned".to_string(),
            });
            for dir in pins {
                pinned_rows.push(SidebarRow::Item {
                    icon: "\u{f08d}",
                    label: dir.display_name(),
                    path: dir.path,
                });
            }
        }

        let mut disk_section = Vec::new();
        let disks = disk_rows();
        if !disks.is_empty() {
            disk_section.push(SidebarRow::Header {
                icon: "\u{f11f0}",
                title: "Disks".to_string(),
            });
            for (label, path) in disks {
                disk_section.push(SidebarRow::Item {
                    icon: "\u{f11f0}",
                    label,
                    path,
                });
            }
        }

        let defaults = ["home", "pinned", "disks"];
        let order: Vec<&str> = if sections.is_empty() {
            defaults.to_vec()
        } else {
            sections.iter().map(String::as_str).collect()
        };
        for section in order {
            match section.to_ascii_lowercase().as_str() {
                "home" => rows.append(&mut home_rows),
                "pinned" => rows.append(&mut pinned_rows),
                "disks" => rows.append(&mut disk_section),
                _ => {}
            }
        }
        let cursor = rows
            .iter()
            .position(|r| matches!(r, SidebarRow::Item { .. }))
            .unwrap_or(0);
        Self {
            rows,
            cursor,
            filter: String::new(),
            filter_input: false,
        }
    }

    /// Indices of the rows that should currently be drawn. A non-empty filter
    /// hides headers and keeps only matching directory items.
    pub fn visible_indices(&self) -> Vec<usize> {
        if self.filter.is_empty() {
            return (0..self.rows.len()).collect();
        }
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| match row {
                SidebarRow::Item { label, path, .. } => {
                    fuzzy_match(label, &self.filter)
                        || fuzzy_match(&path.to_string_lossy(), &self.filter)
                }
                SidebarRow::Header { .. } => false,
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn reset_cursor(&mut self) {
        if let Some(&i) = self.visible_indices().first() {
            self.cursor = i;
        }
    }

    fn select_next(&mut self, forward: bool) {
        let visible = self.visible_indices();
        if visible.is_empty() {
            return;
        }
        let pos = visible.iter().position(|&i| i == self.cursor);
        let next = match (pos, forward) {
            (Some(p), true) => (p + 1) % visible.len(),
            (Some(p), false) => (p + visible.len() - 1) % visible.len(),
            (None, true) => 0,
            (None, false) => visible.len() - 1,
        };
        self.cursor = visible[next];
    }

    pub fn selected_path(&self) -> Option<&PathBuf> {
        if !self.filter.is_empty() && !self.visible_indices().contains(&self.cursor) {
            return None;
        }
        match self.rows.get(self.cursor) {
            Some(SidebarRow::Item { path, .. }) => Some(path),
            _ => None,
        }
    }
}

fn fuzzy_match(haystack: &str, needle: &str) -> bool {
    let mut chars = haystack.chars().flat_map(char::to_lowercase);
    needle
        .chars()
        .flat_map(char::to_lowercase)
        .all(|want| chars.any(|c| c == want))
}

fn disk_rows() -> Vec<(String, PathBuf)> {
    let out = std::process::Command::new("df")
        .args([
            "-P",
            "-l",
            "-x",
            "tmpfs",
            "-x",
            "devtmpfs",
            "-x",
            "squashfs",
            "-x",
            "overlay",
            "-x",
            "efivarfs",
        ])
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut seen = HashSet::new();
    let mut seen_dev = HashSet::new();
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            continue;
        }
        let mount = fields[5..].join(" ").replace("\\040", " ");
        if !mount.starts_with('/')
            || mount.starts_with("/proc")
            || mount.starts_with("/sys")
            || mount.starts_with("/dev")
            || mount.starts_with("/run")
            || mount.starts_with("/boot")
        {
            continue;
        }
        if !seen.insert(mount.clone()) || !seen_dev.insert(fields[0].to_string()) {
            continue;
        }
        let label = if mount == "/" {
            "Root".to_string()
        } else {
            Path::new(&mount)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| mount.clone())
        };
        rows.push((label, PathBuf::from(mount)));
        if rows.len() >= 6 {
            break;
        }
    }
    rows
}

pub struct Preview {
    pub kind: PreviewKind,
}

pub enum PreviewKind {
    None,
    Text(Vec<Line<'static>>),
    Dir(Vec<Entry>),
    Info(Vec<String>),
    Image {
        info: String,
        art: Vec<String>,
    },
}

impl Preview {
    fn none() -> Self {
        Self {
            kind: PreviewKind::None,
        }
    }
}

#[derive(Clone)]
pub struct Register {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

pub struct DeleteConfirm {
    paths: Vec<PathBuf>,
    permanent: bool,
}

pub enum UndoOp {
    Trash(Vec<TrashItem>),
    Copy(Vec<(PathBuf, PathBuf)>),
    Move(Vec<(PathBuf, PathBuf)>),
    Rename { from: PathBuf, to: PathBuf },
    Create { path: PathBuf, is_dir: bool },
}

pub struct ExternalLaunch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Shell prompt commands capture their output and keep the TUI on screen;
    /// editors suspend the TUI so they can use the terminal interactively.
    pub capture: bool,
    /// FZF runs interactively and returns the chosen path on stdout.
    pub fzf_select: bool,
}

pub struct Message {
    pub text: String,
    pub error: bool,
    pub until: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Copy,
    Move,
    Trash,
    Delete,
}

enum JobResult {
    Transferred(Vec<(PathBuf, PathBuf)>),
    Trashed(Vec<TrashItem>),
    Deleted(usize),
}

pub struct Job {
    pub id: u64,
    pub label: String,
    pub done: usize,
    pub total: usize,
    pub path: String,
}

enum JobEvent {
    Progress {
        id: u64,
        done: usize,
        total: usize,
        path: String,
    },
    Done {
        id: u64,
        kind: JobKind,
        result: Result<JobResult, String>,
        paths: Vec<PathBuf>,
        error: Option<String>,
    },
}

pub struct App {
    pub cfg: Config,
    pub palette: Palette,
    pub border: BorderSet,
    pub vim: Vim,
    hotkeys: HashMap<vim::KeySig, Action>,
    pub panels: Vec<Panel>,
    pub active: usize,
    pub chooser_file: Option<PathBuf>,
    pub print_last_dir: bool,
    pub preview: Preview,
    pub preview_path: Option<PathBuf>,
    pub preview_open: bool,
    pub preview_offset: usize,
    pub preview_view_height: usize,
    pub preview_view_width: usize,
    image_art_key: Option<(PathBuf, usize, usize)>,
    pub show_hidden: bool,
    pub sidebar: Sidebar,
    pub focus_sidebar: bool,
    pub sidebar_rename: Option<(PathBuf, String)>,
    pub show_footer: bool,
    pub focus_jobs: bool,
    pub job_cursor: usize,
    pub focus_meta: bool,
    pub meta_offset: usize,
    pub meta_cache_path: Option<PathBuf>,
    pub meta_cache: Vec<(String, String)>,
    pub modal: Option<Modal>,
    pub registers: HashMap<char, Register>,
    pub unnamed: Option<Register>,
    pub marks: HashMap<char, PathBuf>,
    pub undo: Vec<UndoOp>,
    pub redo: Vec<UndoOp>,
    last_change: Option<Action>,
    pub pending_launch: Option<ExternalLaunch>,
    pub message: Option<Message>,
    pub jobs: Vec<Job>,
    job_tx: mpsc::Sender<JobEvent>,
    job_rx: mpsc::Receiver<JobEvent>,
    next_job_id: u64,
    pub search_query: Option<String>,
    pub search_origin: Option<usize>,
    pub visual_anchor: Option<usize>,
    pub history: Vec<PathBuf>,
    pub history_index: usize,
    suppress_history: bool,
    quit_confirm: Option<bool>,
    delete_confirm: Option<DeleteConfirm>,
    rename_confirm: Option<(PathBuf, PathBuf)>,
    pub shell_result: Option<(bool, String)>,
    pub should_quit: bool,
}

impl App {
    pub fn new(mut paths: Vec<PathBuf>, loaded: config::LoadedConfig) -> Self {
        let mut palette = Palette::from_theme(&loaded.theme);
        let border = loaded.config.border_set();
        let fallback = std::env::current_dir().unwrap_or_else(|_| config::home_dir());
        let default_directory = loaded.config.default_directory.clone();
        let mut paths: Vec<PathBuf> = paths
            .drain(..)
            .map(|p| {
                if p.is_absolute() {
                    p
                } else {
                    fallback.join(p)
                }
            })
            .collect();
        let start = if paths.is_empty() {
            None
        } else {
            Some(resolve_initial_path(paths.remove(0), &loaded.config))
        };
        let (mut cwd, select) = match start {
            Some(path) if path.is_file() => {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string());
                (
                    path.parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| fallback.clone()),
                    name,
                )
            }
            Some(path) if path.is_dir() => (path, None),
            Some(path) => {
                let parent = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| fallback.clone());
                (parent, Some(path.display().to_string()))
            }
            None if !default_directory.trim().is_empty() && default_directory.trim() != "." => {
                let configured = PathBuf::from(default_directory.trim());
                let configured = if configured.is_absolute() {
                    configured
                } else {
                    fallback.join(configured)
                };
                (resolve_initial_path(configured, &loaded.config), None)
            }
            None => (fallback.clone(), None),
        };
        cwd = cwd.canonicalize().unwrap_or(cwd);
        let panel_cwd = cwd.clone();
        let cfg = loaded.config;
        if cfg.transparent_background {
            palette = palette.transparent();
        }
        let show_footer = config::read_bool_file(&config::toggle_footer_file(), true);
        let show_hidden = config::read_bool_file(
            &config::data_dir().join("toggleDotFile"),
            false,
        );
        let sidebar = Sidebar::build(&cfg.sidebar_sections);
        let mut panel = Panel::new(cwd, show_hidden);
        panel.sort = match cfg.default_sort_type {
            1 => fs::SortKey::Size,
            2 => fs::SortKey::Time,
            3 => fs::SortKey::Ext,
            4 => fs::SortKey::Natural,
            _ => fs::SortKey::Name,
        };
        panel.reverse = cfg.sort_order_reversed;
        panel.case_sensitive = cfg.case_sensitive_sort;
        panel.reload(show_hidden, select.as_deref());
        let mut hotkeys: HashMap<vim::KeySig, Action> = HashMap::new();
        for (name, keys) in config::load_hotkeys() {
            let Some(action) = vim::hotkey_action(&name) else {
                continue;
            };
            for spec in keys {
                if let Some(sig) = vim::KeySig::parse(&spec) {
                    hotkeys.insert(sig, action.clone());
                }
            }
        }
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|path| resolve_initial_path(path, &cfg))
            .collect();
        let panels = vec![panel];
        let (job_tx, job_rx) = mpsc::channel();
        let mut app = Self {
            preview_open: cfg.default_open_file_preview,
            cfg,
            palette,
            border,
            vim: Vim::new(),
            hotkeys,
            panels,
            active: 0,
            chooser_file: None,
            print_last_dir: false,
            preview: Preview::none(),
            preview_path: None,
            preview_offset: 0,
            preview_view_height: 0,
            preview_view_width: 0,
            image_art_key: None,
            show_hidden,
            sidebar,
            focus_sidebar: false,
            sidebar_rename: None,
            show_footer,
            focus_jobs: false,
            job_cursor: 0,
            focus_meta: false,
            meta_offset: 0,
            meta_cache_path: None,
            meta_cache: Vec::new(),
            modal: None,
            registers: HashMap::new(),
            unnamed: None,
            marks: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_change: None,
            pending_launch: None,
            message: None,
            jobs: Vec::new(),
            job_tx,
            job_rx,
            next_job_id: 1,
            search_query: None,
            search_origin: None,
            visual_anchor: None,
            history: vec![panel_cwd.clone()],
            history_index: 0,
            suppress_history: false,
            quit_confirm: None,
            delete_confirm: None,
            rename_confirm: None,
            shell_result: None,
            should_quit: false,
        };
        for path in paths {
            if path.is_file() {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string());
                let parent = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| fallback.clone());
                app.new_panel_at(parent);
                app.reload_panel(name.as_deref());
            } else if path.is_dir() {
                app.new_panel_at(path);
            }
        }
        app.refresh_preview();
        app
    }

    pub fn panel(&self) -> &Panel {
        &self.panels[self.active]
    }

    pub fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }

    pub fn message(&self) -> Option<&Message> {
        self.message
            .as_ref()
            .filter(|m| Instant::now() < m.until)
    }

    pub fn launch_error(&mut self, err: std::io::Error) {
        self.error(format!("cannot launch editor: {err}"));
    }

    fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            error: false,
            until: Instant::now() + Duration::from_secs(4),
        });
    }

    fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            error: true,
            until: Instant::now() + Duration::from_secs(6),
        });
    }

    pub fn tick(&mut self) {
        self.poll_jobs();
        if self.jobs.is_empty() {
            self.focus_jobs = false;
            self.job_cursor = 0;
        } else {
            self.job_cursor = self.job_cursor.min(self.jobs.len() - 1);
        }
        if let Some(modal) = self.modal.as_mut() {
            modal.tick();
        }
        self.render_image_preview();
    }

    fn poll_jobs(&mut self) {
        let mut events = Vec::new();
        while let Ok(event) = self.job_rx.try_recv() {
            events.push(event);
        }
        for event in events {
            match event {
                JobEvent::Progress {
                    id,
                    done,
                    total,
                    path,
                } => {
                    if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                        job.done = done;
                        job.total = total;
                        job.path = path;
                    }
                }
                JobEvent::Done {
                    id,
                    kind,
                    result,
                    paths,
                    error,
                } => {
                    self.jobs.retain(|job| job.id != id);
                    match result {
                        Ok(JobResult::Transferred(pairs)) => {
                            if pairs.is_empty() {
                                self.error("nothing to copy or move");
                            } else {
                                let count = pairs.len();
                                let op = if kind == JobKind::Copy {
                                    UndoOp::Copy(pairs)
                                } else {
                                    UndoOp::Move(pairs)
                                };
                                self.push_undo(op);
                                self.reload_panel(None);
                                let verb = if kind == JobKind::Copy { "copied" } else { "moved" };
                                self.info(format!("{verb} {count} item(s)"));
                            }
                        }
                        Ok(JobResult::Trashed(items)) => {
                            if items.is_empty() {
                                self.error("nothing to trash");
                            } else {
                                for path in &paths {
                                    self.panel_mut().selected.remove(path);
                                }
                                let count = items.len();
                                self.push_undo(UndoOp::Trash(items));
                                self.visual_anchor = None;
                                self.reload_panel(None);
                                self.info(format!("moved {count} item(s) to trash (u to undo)"));
                            }
                        }
                        Ok(JobResult::Deleted(n)) => {
                            if n == 0 {
                                self.error("nothing deleted");
                            } else {
                                for path in &paths {
                                    self.panel_mut().selected.remove(path);
                                }
                                self.visual_anchor = None;
                                self.reload_panel(None);
                                self.info(format!("permanently deleted {n} item(s)"));
                            }
                        }
                        Err(err) => {
                            self.reload_panel(None);
                            self.error(format!("operation failed: {err}"));
                        }
                    }
                    if let Some(err) = error {
                        self.error(err);
                    }
                }
            }
        }
    }

    fn start_transfer(&mut self, paths: Vec<PathBuf>, cwd: PathBuf, cut: bool) {
        if paths.is_empty() {
            return;
        }
        if paths.iter().any(|p| p.is_dir() && cwd.starts_with(p)) {
            self.error("cannot paste a directory into itself");
            return;
        }
        let kind = if cut { JobKind::Move } else { JobKind::Copy };
        let id = self.new_job(kind);
        let tx = self.job_tx.clone();
        let job_paths = paths.clone();
        std::thread::spawn(move || {
            let total = paths.len();
            let mut pairs = Vec::new();
            let mut first_error = None;
            for (i, src) in paths.iter().enumerate() {
                if !src.exists() {
                    continue;
                }
                let name = src
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "unnamed".to_string());
                let dest = fs::unique_dest(&cwd, &name);
                let _ = tx.send(JobEvent::Progress {
                    id,
                    done: i,
                    total,
                    path: name.clone(),
                });
                let result = if cut {
                    fs::move_path(src, &dest)
                } else {
                    fs::copy_to(src, &dest)
                };
                match result {
                    Ok(()) => pairs.push((src.clone(), dest)),
                    Err(err) if first_error.is_none() => {
                        first_error = Some(format!("{}: {err}", src.display()));
                    }
                    Err(_) => {}
                }
                let _ = tx.send(JobEvent::Progress {
                    id,
                    done: i + 1,
                    total,
                    path: name,
                });
            }
            let _ = tx.send(JobEvent::Done {
                id,
                kind,
                result: Ok(JobResult::Transferred(pairs)),
                paths: job_paths,
                error: first_error,
            });
        });
    }

    fn start_mutation(&mut self, paths: Vec<PathBuf>, kind: JobKind) {
        if paths.is_empty() {
            return;
        }
        let id = self.new_job(kind);
        let tx = self.job_tx.clone();
        let job_paths = paths.clone();
        std::thread::spawn(move || {
            let total = paths.len();
            let mut trashed = Vec::new();
            let mut deleted = 0;
            let mut first_error = None;
            for (i, src) in paths.iter().enumerate() {
                let name = src
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "unnamed".to_string());
                let _ = tx.send(JobEvent::Progress {
                    id,
                    done: i,
                    total,
                    path: name.clone(),
                });
                let result = if kind == JobKind::Trash {
                    fs::trash_paths(std::slice::from_ref(src)).map(|mut items| {
                        trashed.append(&mut items);
                    })
                } else {
                    fs::delete_paths(std::slice::from_ref(src)).map(|n| {
                        deleted += n;
                    })
                };
                if let Err(err) = result {
                    if first_error.is_none() {
                        first_error = Some(format!("{}: {err}", src.display()));
                    }
                }
                let _ = tx.send(JobEvent::Progress {
                    id,
                    done: i + 1,
                    total,
                    path: name,
                });
            }
            let result = if kind == JobKind::Trash {
                JobResult::Trashed(trashed)
            } else {
                JobResult::Deleted(deleted)
            };
            let _ = tx.send(JobEvent::Done {
                id,
                kind,
                result: Ok(result),
                paths: job_paths,
                error: first_error,
            });
        });
    }

    fn new_job(&mut self, kind: JobKind) -> u64 {
        let id = self.next_job_id;
        self.next_job_id += 1;
        let label = match kind {
            JobKind::Copy => "copy",
            JobKind::Move => "move",
            JobKind::Trash => "trash",
            JobKind::Delete => "delete",
        };
        self.jobs.push(Job {
            id,
            label: label.to_string(),
            done: 0,
            total: 0,
            path: String::new(),
        });
        id
    }

    fn render_image_preview(&mut self) {
        if !self.cfg.show_image_preview {
            return;
        }
        if !self.preview_open || self.preview_view_width == 0 || self.preview_view_height == 0 {
            return;
        }
        let Some(path) = self.preview_path.clone() else {
            return;
        };
        if !matches!(self.preview.kind, PreviewKind::Image { .. }) {
            return;
        }
        let key = (
            path.clone(),
            self.preview_view_width,
            self.preview_view_height,
        );
        if self.image_art_key.as_ref() == Some(&key) {
            return;
        }
        let art = chafa_art(
            &path,
            self.preview_view_width.saturating_sub(1),
            self.preview_view_height,
        );
        self.image_art_key = Some(key);
        if let PreviewKind::Image { art: slot, .. } = &mut self.preview.kind {
            *slot = art;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if let Some(cd) = self.quit_confirm {
            self.quit_confirm = None;
            let mut key = key;
            if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
                match custom {
                    Action::ConfirmTyping => {
                        key.code = KeyCode::Enter;
                        key.modifiers = KeyModifiers::empty();
                    }
                    Action::CancelTyping => {
                        key.code = KeyCode::Esc;
                        key.modifiers = KeyModifiers::empty();
                    }
                    _ => {}
                }
            }
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => self.finish_quit(cd),
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Char('q') => {
                    self.info("quit cancelled")
                }
                _ => self.info("quit cancelled"),
            }
            return;
        }
        if self.delete_confirm.is_some() {
            let mut key = key;
            if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
                match custom {
                    Action::ConfirmTyping => {
                        key.code = KeyCode::Enter;
                        key.modifiers = KeyModifiers::empty();
                    }
                    Action::CancelTyping | Action::Quit => {
                        key.code = KeyCode::Esc;
                        key.modifiers = KeyModifiers::empty();
                    }
                    _ => {}
                }
            }
            match key.code {
                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.execute_delete_confirm();
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Char('q') => {
                    self.delete_confirm = None;
                    self.info("delete cancelled");
                }
                _ => {}
            }
            return;
        }
        if self.rename_confirm.is_some() {
            let mut key = key;
            if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
                match custom {
                    Action::ConfirmTyping => {
                        key.code = KeyCode::Enter;
                        key.modifiers = KeyModifiers::empty();
                    }
                    Action::CancelTyping | Action::Quit => {
                        key.code = KeyCode::Esc;
                        key.modifiers = KeyModifiers::empty();
                    }
                    _ => {}
                }
            }
            match key.code {
                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.execute_rename_confirm();
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Char('q') => {
                    self.rename_confirm = None;
                    self.info("rename cancelled");
                }
                _ => {}
            }
            return;
        }
        if self.modal.is_some() {
            self.handle_modal_key(key);
            return;
        }
        if matches!(self.vim.mode, Mode::Normal | Mode::Visual) {
            if key.code == KeyCode::Tab {
                self.next_panel();
                return;
            }
            if key.code == KeyCode::BackTab {
                self.prev_panel();
                return;
            }
            if self.focus_jobs {
                self.handle_jobs_key(key);
                return;
            }
            if self.focus_meta {
                self.handle_meta_key(key);
                return;
            }
            if self.focus_sidebar {
                self.handle_sidebar_key(key);
                return;
            }
            if key.code == KeyCode::Esc {
                let cleared = if !self.panel().selected.is_empty() {
                    self.panel_mut().selected.clear();
                    self.info("selection cleared");
                    true
                } else if self.search_query.is_some() {
                    self.search_query = None;
                    self.search_origin = None;
                    self.info("search cleared");
                    true
                } else if !self.panel().filter.is_empty() {
                    self.panel_mut().filter.clear();
                    self.reload_panel(None);
                    self.info("filter cleared");
                    true
                } else {
                    false
                };
                if cleared {
                    self.vim.clear_pending();
                    if self.vim.mode == Mode::Visual {
                        self.vim.mode = Mode::Normal;
                        self.visual_anchor = None;
                    }
                    return;
                }
            }
        }
        if self.vim.mode == Mode::Shell
            && matches!(
                key.code,
                KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Delete | KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
            )
        {
            self.shell_result = None;
        }
        let mut key = key;
        if self.vim.is_input_mode() {
            if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
                match custom {
                    Action::ConfirmTyping => {
                        key.code = KeyCode::Enter;
                        key.modifiers = KeyModifiers::empty();
                    }
                    Action::CancelTyping => {
                        key.code = KeyCode::Esc;
                        key.modifiers = KeyModifiers::empty();
                    }
                    _ => {}
                }
            }
        }
        let was_normal_or_visual = matches!(self.vim.mode, Mode::Normal | Mode::Visual);
        let was_pending = self.vim.pending();
        let mut action = self.vim.handle(key);
        let in_search = self.vim.mode == Mode::Search;
        let in_filter = self.vim.mode == Mode::Filter;
        if was_normal_or_visual && !was_pending && !self.focus_sidebar {
            if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
                let override_builtin =
                    hotkey_override(&action, &custom, self.vim.mode == Mode::Visual);
                if override_builtin && (!self.vim.pending() || matches!(action, Action::Nop)) {
                    // If vim started a pending sequence (e.g. mark on 'm') but the
                    // user explicitly configured this key in Superfile hotkeys, honor
                    // the configured command.
                    if self.vim.pending() {
                        self.vim.clear_pending();
                    }
                    match &custom {
                        Action::CommandStart => {
                            self.vim.start_input(Mode::Command, String::new());
                            action = Action::CommandStart;
                        }
                        Action::ShellStart => {
                            self.vim.start_input(Mode::Shell, String::new());
                            action = Action::ShellStart;
                        }
                        Action::CreateStart => {
                            self.vim.start_input(Mode::Create, String::new());
                            action = Action::CreateStart;
                        }
                        Action::SearchStart => {
                            self.vim.start_input(Mode::Search, String::new());
                            action = Action::SearchStart;
                        }
                        Action::VisualStart => {
                            if matches!(action, Action::VisualStart) {
                                action = Action::VisualStart;
                            } else if self.vim.mode == Mode::Visual {
                                self.vim.mode = Mode::Normal;
                                self.visual_anchor = None;
                                self.panel_mut().selected.clear();
                                action = Action::VisualExit;
                            } else {
                                self.vim.mode = Mode::Visual;
                                self.visual_anchor = Some(self.panel().cursor);
                                if let Some(entry) = self.panel().current().cloned() {
                                    self.panel_mut().selected.insert(entry.path);
                                }
                                action = Action::VisualStart;
                            }
                        }
                        _ => action = custom.clone(),
                    }
                }
            }
        }
        if action == Action::Repeat {
            match self.last_change.clone() {
                Some(last) => self.apply(last),
                None => self.error("nothing to repeat"),
            }
        } else {
            if matches!(action, Action::Trash(..) | Action::Cut(..) | Action::Paste) {
                self.last_change = Some(action.clone());
            }
            self.apply(action);
        }
        if in_search && self.vim.mode == Mode::Search {
            self.apply_live_search();
        }
        if in_filter && self.vim.mode == Mode::Filter {
            self.apply_live_filter();
        }
    }

    /// Superfile-style mouse wheel: scroll whatever currently has focus.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        let up = match mouse.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            _ => return,
        };
        const STEP: usize = 5;
        if self.quit_confirm.is_some() || self.delete_confirm.is_some() {
            return;
        }
        if let Some(modal) = self.modal.as_mut() {
            modal.scroll(up, STEP);
            return;
        }
        if self.focus_jobs {
            if up {
                self.job_cursor = self.job_cursor.saturating_sub(STEP);
            } else if !self.jobs.is_empty() {
                self.job_cursor = (self.job_cursor + STEP).min(self.jobs.len() - 1);
            }
            return;
        }
        if self.focus_meta {
            if up {
                self.meta_offset = self.meta_offset.saturating_sub(STEP);
            } else {
                self.meta_offset = self.meta_offset.saturating_add(STEP);
            }
            return;
        }
        if self.focus_sidebar {
            for _ in 0..STEP {
                self.sidebar.select_next(!up);
            }
            return;
        }
        self.motion(if up { Motion::Up } else { Motion::Down }, STEP as u32);
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        if self.sidebar_rename.is_some() || self.sidebar.filter_input {
            if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
                match custom {
                    Action::ConfirmTyping if key.code != KeyCode::Enter => {
                        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
                        return self.handle_sidebar_key(enter);
                    }
                    Action::CancelTyping if key.code != KeyCode::Esc => {
                        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::empty());
                        return self.handle_sidebar_key(esc);
                    }
                    _ => {}
                }
            }
        }
        if self.sidebar_rename.is_some() {
            match key.code {
                KeyCode::Esc => self.sidebar_rename = None,
                KeyCode::Enter => self.commit_sidebar_rename(),
                KeyCode::Backspace => {
                    if let Some((_, name)) = &mut self.sidebar_rename {
                        name.pop();
                    }
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some((_, name)) = &mut self.sidebar_rename {
                        name.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.sidebar.filter_input {
            match key.code {
                KeyCode::Esc => {
                    self.sidebar.filter_input = false;
                    self.sidebar.filter.clear();
                    self.sidebar.reset_cursor();
                }
                KeyCode::Enter => {
                    self.sidebar.filter_input = false;
                    self.sidebar.reset_cursor();
                }
                KeyCode::Backspace => {
                    self.sidebar.filter.pop();
                    self.sidebar.reset_cursor();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.sidebar.filter.push(c);
                    self.sidebar.reset_cursor();
                }
                _ => {}
            }
            return;
        }
        let mapped = match self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
            Some(Action::Move(Motion::Up, _)) => Some(KeyCode::Char('k')),
            Some(Action::Move(Motion::Down, _)) => Some(KeyCode::Char('j')),
            Some(Action::Enter) => Some(KeyCode::Enter),
            Some(Action::RenameStart) => Some(KeyCode::Char('r')),
            Some(Action::SearchStart) => Some(KeyCode::Char('/')),
            Some(Action::Quit) => Some(KeyCode::Char('q')),
            _ => None,
        };
        let key = match mapped {
            Some(code) => KeyEvent::new(code, KeyModifiers::empty()),
            None => key,
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.sidebar.select_next(true),
            KeyCode::Char('k') | KeyCode::Up => self.sidebar.select_next(false),
            KeyCode::Esc if !self.sidebar.filter.is_empty() => {
                self.sidebar.filter.clear();
                self.sidebar.reset_cursor();
            }
            KeyCode::Tab | KeyCode::Esc | KeyCode::Char('h') => self.focus_sidebar = false,
            KeyCode::Char('/') => self.sidebar.filter_input = true,
            KeyCode::Char('r') => self.start_sidebar_rename(),
            KeyCode::Enter | KeyCode::Char('l') => {
                if let Some(path) = self.sidebar.selected_path().cloned() {
                    if path.exists() {
                        self.goto_path(path, None);
                        self.focus_sidebar = false;
                    } else {
                        self.error(format!("{} does not exist", path.display()));
                    }
                }
            }
            KeyCode::Char('q') => self.request_quit(false),
            _ => {}
        }
    }

    fn handle_meta_key(&mut self, key: KeyEvent) {
        let mapped = match self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
            Some(Action::Move(Motion::Up, _)) => Some(KeyCode::Char('k')),
            Some(Action::Move(Motion::Down, _)) => Some(KeyCode::Char('j')),
            _ => None,
        };
        let key = match mapped {
            Some(code) => KeyEvent::new(code, KeyModifiers::empty()),
            None => key,
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.meta_offset = self.meta_offset.saturating_add(1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.meta_offset = self.meta_offset.saturating_sub(1);
            }
            KeyCode::PageDown | KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.meta_offset = self.meta_offset.saturating_add(10);
            }
            KeyCode::PageUp | KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.meta_offset = self.meta_offset.saturating_sub(10);
            }
            KeyCode::PageDown => self.meta_offset = self.meta_offset.saturating_add(10),
            KeyCode::PageUp => self.meta_offset = self.meta_offset.saturating_sub(10),
            KeyCode::Char('g') | KeyCode::Home => self.meta_offset = 0,
            KeyCode::Char('G') | KeyCode::End => self.meta_offset = usize::MAX / 2,
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => self.focus_meta = false,
            _ => {}
        }
    }

    fn handle_jobs_key(&mut self, key: KeyEvent) {
        let mapped = match self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
            Some(Action::Move(Motion::Up, _)) => Some(KeyCode::Char('k')),
            Some(Action::Move(Motion::Down, _)) => Some(KeyCode::Char('j')),
            _ => None,
        };
        let key = match mapped {
            Some(code) => KeyEvent::new(code, KeyModifiers::empty()),
            None => key,
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.jobs.is_empty() {
                    self.job_cursor = (self.job_cursor + 1) % self.jobs.len();
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if !self.jobs.is_empty() {
                    self.job_cursor = if self.job_cursor == 0 {
                        self.jobs.len() - 1
                    } else {
                        self.job_cursor - 1
                    };
                }
            }
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => self.focus_jobs = false,
            KeyCode::Enter => {
                if let Some(job) = self.jobs.get(self.job_cursor) {
                    self.info(format!("{} {}: {}", job.label, job.path, if job.total > 0 { format!("{}/{}", job.done, job.total) } else { "starting".to_string() }));
                }
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        let mut key = key;
        if let Some(custom) = self.hotkeys.get(&vim::KeySig::from_event(key)).cloned() {
            let remap = match &self.modal {
                Some(Modal::Sort(_)) => match custom {
                    Action::Enter if key.code != KeyCode::Enter => Some(KeyCode::Enter),
                    Action::OpenSort if key.code != KeyCode::Char('o') => {
                        Some(KeyCode::Char('o'))
                    }
                    Action::Quit if key.code != KeyCode::Esc => Some(KeyCode::Esc),
                    Action::Move(Motion::Up, _) if key.code != KeyCode::Char('k') => {
                        Some(KeyCode::Char('k'))
                    }
                    Action::Move(Motion::Down, _) if key.code != KeyCode::Char('j') => {
                        Some(KeyCode::Char('j'))
                    }
                    _ => None,
                },
                Some(Modal::Meta(_)) => match custom {
                    Action::OpenMeta if key.code != KeyCode::Char('I') => Some(KeyCode::Char('I')),
                    Action::Quit if key.code != KeyCode::Esc => Some(KeyCode::Esc),
                    Action::Move(Motion::Up, _) if key.code != KeyCode::Char('k') => {
                        Some(KeyCode::Char('k'))
                    }
                    Action::Move(Motion::Down, _) if key.code != KeyCode::Char('j') => {
                        Some(KeyCode::Char('j'))
                    }
                    _ => None,
                },
                Some(Modal::Zoxide(_)) | Some(Modal::Find(_)) => match custom {
                    Action::ConfirmTyping if key.code != KeyCode::Enter => Some(KeyCode::Enter),
                    Action::CancelTyping if key.code != KeyCode::Esc => Some(KeyCode::Esc),
                    Action::Move(Motion::Up, _)
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            || key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        Some(KeyCode::Up)
                    }
                    Action::Move(Motion::Down, _)
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            || key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        Some(KeyCode::Down)
                    }
                    _ => None,
                },
                Some(Modal::Help(h)) => {
                    if h.filtering {
                        match custom {
                            Action::ConfirmTyping if key.code != KeyCode::Enter => Some(KeyCode::Enter),
                            Action::CancelTyping if key.code != KeyCode::Esc => Some(KeyCode::Esc),
                            _ => None,
                        }
                    } else {
                        match custom {
                            Action::Quit if key.code != KeyCode::Char('q') => Some(KeyCode::Char('q')),
                            Action::Help if key.code != KeyCode::Char('?') => Some(KeyCode::Char('?')),
                            Action::SearchStart if key.code != KeyCode::Char('/') => {
                                Some(KeyCode::Char('/'))
                            }
                            Action::Move(Motion::Up, _) if key.code != KeyCode::Char('k') => {
                                Some(KeyCode::Char('k'))
                            }
                            Action::Move(Motion::Down, _) if key.code != KeyCode::Char('j') => {
                                Some(KeyCode::Char('j'))
                            }
                            _ => None,
                        }
                    }
                }
                _ => None,
            };
            if let Some(code) = remap {
                key = KeyEvent::new(code, KeyModifiers::empty());
            }
        }
        let outcome = match self.modal.as_mut() {
            Some(m) => m.handle_key(key),
            None => return,
        };
        use crate::modal::ModalOutcome;
        match outcome {
            ModalOutcome::None => {}
            ModalOutcome::Close => self.modal = None,
            ModalOutcome::Goto(path) => {
                self.modal = None;
                self.goto_path(path, None);
            }
            ModalOutcome::GotoSelect(path) => {
                self.modal = None;
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let parent = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.panel().cwd.clone());
                self.goto_path(parent, Some(&name));
            }
            ModalOutcome::Sort(choice) => {
                self.modal = None;
                let current_rev = self.panel().reverse;
                match choice {
                    0 => self.set_sort(fs::SortKey::Name, current_rev),
                    1 => self.set_sort(fs::SortKey::Size, current_rev),
                    2 => self.set_sort(fs::SortKey::Time, current_rev),
                    3 => self.set_sort(fs::SortKey::Ext, current_rev),
                    _ => self.set_sort(fs::SortKey::Natural, current_rev),
                }
            }
        }
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Move(motion, n) => self.motion(motion, n),
            Action::GotoLine(n) => {
                let target = if n == 0 {
                    self.panel().entries.len().saturating_sub(1)
                } else {
                    (n as usize).saturating_sub(1)
                };
                self.set_cursor(target);
            }
            Action::Enter => {
                if self.vim.mode == Mode::Visual {
                    if let Some(entry) = self.panel().current().cloned() {
                        let panel = self.panel_mut();
                        if !panel.selected.remove(&entry.path) {
                            panel.selected.insert(entry.path);
                        }
                    }
                } else if let Some(entry) = self.panel().current().cloned() {
                    if entry.is_dir {
                        self.goto_path(entry.path, None);
                    } else if self.chooser_file.is_some() {
                        let paths = self.copy_targets();
                        if !self.choose_paths(&paths) {
                            self.open_external(&entry.path);
                        }
                    } else {
                        self.open_external(&entry.path);
                    }
                }
            }
            Action::Parent => {
                if let Some(parent) = self.panel().cwd.parent().map(Path::to_path_buf) {
                    let old = self
                        .panel()
                        .cwd
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string());
                    self.goto_path(parent, old.as_deref());
                }
            }
            Action::SelectExtend(down) => {
                if self.panel().entries.is_empty() {
                    return;
                }
                let path = self.panel().entries[self.panel().cursor].path.clone();
                let panel = self.panel_mut();
                if !panel.selected.remove(&path) {
                    panel.selected.insert(path);
                }
                self.motion(if down { Motion::Down } else { Motion::Up }, 1);
            }
            Action::VisualStart => {
                self.visual_anchor = Some(self.panel().cursor);
                if let Some(entry) = self.panel().current().cloned() {
                    self.panel_mut().selected.insert(entry.path);
                }
            }
            Action::VisualExit => {
                self.visual_anchor = None;
                self.panel_mut().selected.clear();
            }
            Action::Trash(n, up) => {
                let indices = self.target_indices(n, up);
                self.visual_anchor = None;
                self.trash_indices(&indices);
            }
            Action::Yank(n, up) => {
                let indices = self.target_indices(n, up);
                self.yank_indices(&indices, false);
            }
            Action::Cut(n, up) => {
                let indices = self.target_indices(n, up);
                self.yank_indices(&indices, true);
            }
            Action::Paste => self.paste(),
            Action::Repeat => {}
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::PreviewScroll(delta) => self.scroll_preview(delta),
            Action::HistoryBack => self.history_move(true),
            Action::HistoryForward => self.history_move(false),
            Action::SearchStart => {
                self.search_origin = Some(self.panel().cursor);
                self.search_query = None;
            }
            Action::FilterStart => {
                let prefill = self.panel().filter.clone();
                self.vim.start_input(Mode::Filter, prefill);
            }
            Action::FilterCommit(text) => {
                let text = text.trim().to_string();
                self.panel_mut().filter = text.clone();
                self.reload_panel(None);
                if text.is_empty() {
                    self.info("filter cleared");
                } else {
                    self.info(format!("filter: {text}"));
                }
            }
            Action::FilterCancel => {
                if !self.panel().filter.is_empty() {
                    self.panel_mut().filter.clear();
                    self.reload_panel(None);
                    self.info("filter cleared");
                }
            }
            Action::SearchCommit(text) => {
                if text.trim().is_empty() {
                    self.cancel_search();
                } else {
                    let origin = self.search_origin.take().unwrap_or(self.panel().cursor);
                    self.search_query = Some(text);
                    self.jump_to_match_from(origin);
                }
            }
            Action::SearchCancel => self.cancel_search(),
            Action::SearchNext => self.search_step(true),
            Action::SearchPrev => self.search_step(false),
            Action::CommandStart => {}
            Action::CommandCommit(cmd) => self.run_command(&cmd),
            Action::CommandCancel => {}
            Action::RenameStart => {
                if let Some(entry) = self.panel().current() {
                    let name = entry.name.clone();
                    self.vim.start_input(Mode::Rename, name);
                }
            }
            Action::RenameCommit(new_name) => self.rename_current(&new_name),
            Action::RenameCancel => {}
            Action::CreateStart => {
                self.info("new file; end the name with / to create a directory");
            }
            Action::CreateCommit(name) => self.create_item(&name),
            Action::CreateCancel => {}
            Action::EditFile => {
                if let Some(entry) = self.panel().current().cloned() {
                    if entry.is_dir {
                        self.goto_path(entry.path, None);
                    } else {
                        let chosen = self.chooser_file.is_some()
                            && self.choose_paths(&self.copy_targets());
                        if !chosen {
                            self.edit_path(&entry.path);
                        }
                    }
                }
            }
            Action::EditDir => {
                let cwd = self.panel().cwd.clone();
                let chosen = self.chooser_file.is_some() && self.choose_paths(std::slice::from_ref(&cwd));
                if !chosen {
                    self.edit_path_mode(&cwd, true);
                }
            }
            Action::SetMark(c) => {
                self.marks.insert(c, self.panel().cwd.clone());
                self.info(format!("mark '{}' set to {}", c, self.panel().cwd.display()));
            }
            Action::JumpMark(c) => match self.marks.get(&c).cloned() {
                Some(path) if path.exists() => self.goto_path(path, None),
                Some(path) => self.error(format!("mark '{}' path missing: {}", c, path.display())),
                None => self.error(format!("mark '{}' is not set", c)),
            },
            Action::Fd => {
                if !self.cfg.find_file_support {
                    self.error("find_file_support is disabled in config.toml");
                } else if self.modal.is_none() {
                    self.modal = Some(Modal::find(self.panel().cwd.clone(), self.show_hidden));
                }
            }
            Action::Zoxide => {
                if !self.cfg.zoxide_support {
                    self.error("zoxide_support is disabled in config.toml");
                } else if self.modal.is_none() {
                    self.modal = Some(Modal::zoxide());
                }
            }
            Action::Fzf => self.start_fzf(),
            Action::ToggleSelect => {
                if let Some(entry) = self.panel().current() {
                    let path = entry.path.clone();
                    let panel = self.panel_mut();
                    if !panel.selected.remove(&path) {
                        panel.selected.insert(path);
                    }
                }
                let next = (self.panel().cursor + 1)
                    .min(self.panel().entries.len().saturating_sub(1));
                self.set_cursor(next);
            }
            Action::TogglePreview => {
                self.preview_open = !self.preview_open;
                self.image_art_key = None;
            }
            Action::SortReverse => {
                self.set_sort(self.panel().sort, !self.panel().reverse);
            }
            Action::ToggleSelectAll => self.toggle_select_all(),
            Action::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                let _ = config::write_bool_file(
                    &config::data_dir().join("toggleDotFile"),
                    self.show_hidden,
                );
                self.info(if self.show_hidden {
                    "hidden files shown"
                } else {
                    "hidden files hidden"
                });
                let show_hidden = self.show_hidden;
                for panel in &mut self.panels {
                    panel.reload(show_hidden, None);
                }
                self.preview_path = None;
                self.refresh_preview();
            }
            Action::Refresh => {
                self.reload_panel(None);
                self.info("refreshed");
            }
            Action::GotoHome => self.goto_checked(config::home_dir()),
            Action::GotoConfig => self.goto_checked(config::home_dir().join(".config")),
            Action::GotoDownloads => self.goto_checked(config::home_dir().join("Downloads")),
            Action::GotoProjects => {
                let home = config::home_dir();
                let projects = home.join("Projects");
                let pictures = home.join("Pictures");
                if projects.is_dir() {
                    self.goto_checked(projects);
                } else if pictures.is_dir() {
                    self.goto_checked(pictures);
                } else {
                    self.goto_checked(home);
                }
            }
            Action::GotoTmp => self.goto_checked(PathBuf::from("/tmp")),
            Action::GotoTrash => {
                let dir = config::trash_dir();
                let _ = std::fs::create_dir_all(&dir);
                self.goto_checked(dir);
            }
            Action::GotoRoot => self.goto_checked(PathBuf::from("/")),
            Action::FollowLink => self.follow_link(),
            Action::CopyPath => self.copy_paths(),
            Action::CopyDirPath => self.copy_dirs(),
            Action::CopyName => self.copy_names(false),
            Action::CopyStem => self.copy_names(true),
            Action::CopyCwd => {
                let cwd = self.panel().cwd.display().to_string();
                self.copy_text(cwd, "current directory");
            }
            Action::CopyUrl => self.copy_urls(false),
            Action::CopyDirUrl => self.copy_urls(true),
            Action::DeleteForever => {
                let indices = self.target_indices(1, false);
                self.visual_anchor = None;
                self.delete_indices(&indices);
            }
            Action::Compress => self.compress(),
            Action::Extract => self.extract(),
            Action::PinDir => self.toggle_pin(),
            Action::ToggleFooter => {
                self.show_footer = !self.show_footer;
                let _ = config::write_bool_file(
                    &config::toggle_footer_file(),
                    self.show_footer,
                );
                if !self.show_footer {
                    self.focus_jobs = false;
                    self.focus_meta = false;
                }
                self.info(if self.show_footer {
                    "footer shown"
                } else {
                    "footer hidden"
                });
            }
            Action::NewPanel => self.new_panel(),
            Action::ClosePanel => self.close_panel(),
            Action::NextPanel => self.next_panel(),
            Action::PrevPanel => self.prev_panel(),
            Action::ShellStart => {}
            Action::ShellCommit(cmd) => self.run_spf_prompt(&cmd),
            Action::ShellCancel => self.shell_result = None,
            Action::SortName(rev) => self.set_sort(fs::SortKey::Name, rev),
            Action::SortSize(rev) => self.set_sort(fs::SortKey::Size, rev),
            Action::SortTime(rev) => self.set_sort(fs::SortKey::Time, rev),
            Action::SortExt(rev) => self.set_sort(fs::SortKey::Ext, rev),
            Action::SortNatural(rev) => self.set_sort(fs::SortKey::Natural, rev),
            Action::FocusSidebar => {
                self.focus_sidebar = true;
                self.focus_jobs = false;
                self.focus_meta = false;
            }
            Action::FocusMetadata => {
                if !self.show_footer {
                    self.error("footer is hidden");
                } else {
                    self.focus_meta = !self.focus_meta;
                    if self.focus_meta {
                        self.focus_jobs = false;
                        self.focus_sidebar = false;
                        self.meta_offset = 0;
                    }
                }
            }
            Action::FocusJobs => {
                if !self.show_footer {
                    self.error("footer is hidden");
                } else if self.jobs.is_empty() {
                    self.error("no processes");
                } else {
                    self.focus_jobs = !self.focus_jobs;
                    if self.focus_jobs {
                        self.focus_meta = false;
                        self.focus_sidebar = false;
                    }
                    self.job_cursor = 0;
                }
            }
            Action::OpenSort => {
                if self.modal.is_none() {
                    let cursor = match self.panel().sort {
                        fs::SortKey::Name => 0,
                        fs::SortKey::Size => 1,
                        fs::SortKey::Time => 2,
                        fs::SortKey::Ext => 3,
                        fs::SortKey::Natural => 4,
                    };
                    self.modal = Some(Modal::sort(cursor));
                }
            }
            Action::OpenMeta => {
                if self.modal.is_none() && self.panel().current().is_some() {
                    self.modal = Some(Modal::meta());
                }
            }
            Action::QuitCd => self.request_quit(true),
            Action::Help => {
                if self.modal.is_none() {
                    self.modal = Some(Modal::help());
                }
            }
            Action::Quit => self.request_quit(false),
            Action::ConfirmTyping | Action::CancelTyping => {}
            Action::Nop => {}
        }
    }

    fn motion(&mut self, motion: Motion, n: u32) {
        let len = self.panel().entries.len();
        if len == 0 {
            return;
        }
        let n = n.max(1) as usize;
        let cursor = self.panel().cursor;
        let custom = self.cfg.page_scroll_size;
        let half = if custom > 0 {
            custom
        } else {
            (self.panel().view_height / 2).max(1)
        };
        let page = if custom > 0 {
            custom
        } else {
            self.panel().view_height.max(1)
        };
        let target = match motion {
            Motion::Up => cursor.saturating_sub(n),
            Motion::Down => (cursor + n).min(len - 1),
            Motion::Top => 0,
            Motion::Middle => (self.panel().offset + half).min(len - 1),
            Motion::Bottom => (self.panel().offset + self.panel().view_height.saturating_sub(1)).min(len - 1),
            Motion::HalfUp => cursor.saturating_sub(half * n),
            Motion::HalfDown => (cursor + half * n).min(len - 1),
            Motion::PageUp => cursor.saturating_sub(page * n),
            Motion::PageDown => (cursor + page * n).min(len - 1),
        };
        self.set_cursor(target);
        if self.vim.mode == Mode::Visual {
            if let Some(anchor) = self.visual_anchor {
                let cur = self.panel().cursor;
                let (lo, hi) = if anchor <= cur { (anchor, cur) } else { (cur, anchor) };
                let panel = self.panel_mut();
                panel.selected.clear();
                for i in lo..=hi {
                    if let Some(entry) = panel.entries.get(i) {
                        panel.selected.insert(entry.path.clone());
                    }
                }
            }
        }
    }

    fn set_cursor(&mut self, idx: usize) {
        let h = self.panel().view_height.max(1);
        let panel = self.panel_mut();
        if panel.entries.is_empty() {
            panel.cursor = 0;
        } else {
            panel.cursor = idx.min(panel.entries.len() - 1);
        }
        if panel.cursor < panel.offset {
            panel.offset = panel.cursor;
        } else if panel.cursor >= panel.offset + h {
            panel.offset = panel.cursor + 1 - h;
        }
        self.refresh_preview();
    }

    fn reload_panel(&mut self, select: Option<&str>) {
        let show_hidden = self.show_hidden;
        self.panel_mut().reload(show_hidden, select);
        self.preview_path = None;
        self.refresh_preview();
    }

    fn history_move(&mut self, back: bool) {
        let mut idx = self.history_index;
        if back {
            if idx == 0 {
                self.info("no older directory");
                return;
            }
            idx -= 1;
            while !self.history[idx].is_dir() {
                if idx == 0 {
                    self.error("older directory no longer exists");
                    return;
                }
                idx -= 1;
            }
        } else {
            if idx + 1 >= self.history.len() {
                self.info("no newer directory");
                return;
            }
            idx += 1;
            while !self.history[idx].is_dir() {
                idx += 1;
                if idx >= self.history.len() {
                    self.error("newer directory no longer exists");
                    return;
                }
            }
        }
        self.history_index = idx;
        let target = self.history[idx].clone();
        self.suppress_history = true;
        self.goto_path(target, None);
    }

    fn goto_path(&mut self, path: PathBuf, select: Option<&str>) {
        let path = if path.is_file() {
            path.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("/"))
        } else {
            path
        };
        let path = path.canonicalize().unwrap_or(path);
        if !path.is_dir() {
            self.error(format!("{} is not a directory", path.display()));
            return;
        }
        self.track_zoxide(&path);
        self.panel_mut().cwd = path.clone();
        if !self.suppress_history {
            self.history.truncate(self.history_index + 1);
            if self.history.last() != Some(&path) {
                self.history.push(path);
                self.history_index = self.history.len() - 1;
            }
        }
        self.suppress_history = false;
        let panel = self.panel_mut();
        panel.cursor = 0;
        panel.offset = 0;
        panel.selected.clear();
        panel.filter.clear();
        self.visual_anchor = None;
        self.search_query = None;
        self.search_origin = None;
        if self.vim.mode == Mode::Visual {
            self.vim.mode = Mode::Normal;
        }
        self.reload_panel(select);
    }

    fn target_indices(&self, n: u32, up: bool) -> Vec<usize> {
        let len = self.panel().entries.len();
        if len == 0 {
            return Vec::new();
        }
        let cursor = self.panel().cursor;
        if let Some(anchor) = self.visual_anchor {
            let (lo, hi) = if anchor <= cursor {
                (anchor, cursor)
            } else {
                (cursor, anchor)
            };
            return (lo..=hi).collect();
        }
        if n > 1 {
            let count = (n - 1) as usize;
            if up {
                let lo = cursor.saturating_sub(count);
                return (lo..=cursor).collect();
            }
            let hi = (cursor + count).min(len - 1);
            return (cursor..=hi).collect();
        }
        if !self.panel().selected.is_empty() {
            let mut idx: Vec<usize> = self
                .panel()
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| self.panel().selected.contains(&e.path))
                .map(|(i, _)| i)
                .collect();
            if idx.is_empty() {
                idx.push(cursor);
            }
            idx.sort_unstable();
            return idx;
        }
        vec![cursor]
    }

    fn trash_indices(&mut self, indices: &[usize]) {
        let paths: Vec<PathBuf> = indices
            .iter()
            .filter_map(|&i| self.panel().entries.get(i).map(|e| e.path.clone()))
            .collect();
        if paths.is_empty() {
            return;
        }
        self.request_delete(paths, false);
    }

    fn request_delete(&mut self, paths: Vec<PathBuf>, permanent: bool) {
        if paths.is_empty() {
            return;
        }
        self.delete_confirm = Some(DeleteConfirm { paths, permanent });
    }

    fn execute_delete_confirm(&mut self) {
        let Some(confirm) = self.delete_confirm.take() else {
            return;
        };
        let kind = if confirm.permanent {
            JobKind::Delete
        } else {
            JobKind::Trash
        };
        self.start_mutation(confirm.paths, kind);
    }

    fn toggle_select_all(&mut self) {
        if self.panel().entries.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = self.panel().entries.iter().map(|e| e.path.clone()).collect();
        let all = paths.iter().all(|path| self.panel().selected.contains(path));
        if all {
            self.panel_mut().selected.clear();
            self.info("selection cleared");
        } else {
            self.panel_mut().selected.extend(paths);
            self.info(format!("selected {} item(s)", self.panel().entries.len()));
        }
    }

    fn yank_indices(&mut self, indices: &[usize], cut: bool) {
        let paths: Vec<PathBuf> = indices
            .iter()
            .filter_map(|&i| self.panel().entries.get(i).map(|e| e.path.clone()))
            .collect();
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        let reg = Register { paths, cut };
        match self.vim.register {
            Some(c) => {
                self.registers.insert(c, reg);
                self.info(format!("{} {} item(s) into register \"{}\"", if cut { "cut" } else { "yanked" }, count, c));
            }
            None => {
                self.unnamed = Some(reg);
                self.info(format!("{} {} item(s)", if cut { "cut" } else { "yanked" }, count));
            }
        }
        if cut {
            self.panel_mut().selected.clear();
        }
        self.visual_anchor = None;
    }

    fn paste(&mut self) {
        let reg = match self.vim.register {
            Some(c) => self.registers.get(&c).cloned(),
            None => self.unnamed.clone(),
        };
        let Some(reg) = reg else {
            self.error("register is empty");
            return;
        };
        let cwd = self.panel().cwd.clone();
        let paths: Vec<PathBuf> = reg.paths.into_iter().filter(|p| p.exists()).collect();
        if paths.is_empty() {
            self.error("nothing to paste");
            return;
        }
        if let Err(msg) = validate_paste(&cwd, &paths, reg.cut) {
            self.error(msg);
            return;
        }
        self.start_transfer(paths, cwd, reg.cut);
    }

    fn push_undo(&mut self, op: UndoOp) {
        self.undo.push(op);
        self.redo.clear();
    }

    fn undo(&mut self) {
        let trash_files = config::xdg_data_home().join("Trash/files");
        if self.panel().cwd.starts_with(&trash_files) {
            let indices = self.target_indices(1, false);
            let paths: Vec<PathBuf> = indices
                .iter()
                .filter_map(|&i| self.panel().entries.get(i).map(|e| e.path.clone()))
                .collect();
            if paths.is_empty() {
                self.error("nothing to restore");
                return;
            }
            let mut restored = 0;
            let mut last_err = None;
            for path in &paths {
                match fs::trash_restore(path) {
                    Ok(_) => restored += 1,
                    Err(e) => last_err = Some(e),
                }
            }
            self.visual_anchor = None;
            self.reload_panel(None);
            if let Some(e) = last_err {
                self.error(format!("restored {} item(s), last error: {}", restored, e));
            } else {
                self.info(format!("restored {} item(s) from trash", restored));
            }
            return;
        }
        let Some(op) = self.undo.pop() else {
            self.error("nothing to undo");
            return;
        };
        match op {
            UndoOp::Trash(items) => {
                let mut restored = 0;
                let mut last_err = None;
                for item in &items {
                    match fs::restore_item(item) {
                        Ok(()) => restored += 1,
                        Err(e) => last_err = Some(e),
                    }
                }
                self.redo.push(UndoOp::Trash(items));
                self.reload_panel(None);
                if let Some(e) = last_err {
                    self.error(format!("restored {} item(s), last error: {}", restored, e));
                } else {
                    self.info(format!("restored {} item(s) (ctrl+r to redo)", restored));
                }
            }
            UndoOp::Copy(pairs) => {
                let mut removed = 0;
                for (_, dest) in &pairs {
                    if fs::remove_created(dest).is_ok() {
                        removed += 1;
                    }
                }
                self.redo.push(UndoOp::Copy(pairs));
                self.reload_panel(None);
                self.info(format!("removed {} copied item(s)", removed));
            }
            UndoOp::Move(pairs) => {
                let mut moved = 0;
                for (from, to) in &pairs {
                    if !from.exists() && fs::move_path(to, from).is_ok() {
                        moved += 1;
                    }
                }
                self.redo.push(UndoOp::Move(pairs));
                self.reload_panel(None);
                self.info(format!("moved {} item(s) back", moved));
            }
            UndoOp::Rename { from, to } if from.exists() => {
                self.undo.push(UndoOp::Rename { from, to });
                self.error("cannot undo rename: the original name is taken");
            }
            UndoOp::Rename { from, to } => match std::fs::rename(&to, &from) {
                Ok(()) => {
                    let name = from
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string());
                    self.redo.push(UndoOp::Rename { from, to });
                    self.reload_panel(name.as_deref());
                    self.info("rename undone");
                }
                Err(e) => {
                    self.undo.push(UndoOp::Rename { from, to });
                    self.error(format!("undo rename failed: {e}"));
                }
            },
            UndoOp::Create { path, is_dir } => {
                let _ = fs::remove_created(&path);
                self.redo.push(UndoOp::Create { path, is_dir });
                self.reload_panel(None);
                self.info("removed created item");
            }
        }
    }

    fn redo(&mut self) {
        let Some(op) = self.redo.pop() else {
            self.error("nothing to redo");
            return;
        };
        match op {
            UndoOp::Trash(items) => {
                let paths: Vec<PathBuf> = items
                    .iter()
                    .map(|item| item.original.clone())
                    .filter(|path| path.exists())
                    .collect();
                match fs::trash_paths(&paths) {
                    Ok(new_items) if !new_items.is_empty() => {
                        let count = new_items.len();
                        self.undo.push(UndoOp::Trash(new_items));
                        self.reload_panel(None);
                        self.info(format!("trashed {} item(s) again", count));
                    }
                    Ok(_) => self.error("nothing left to trash"),
                    Err(e) => {
                        self.redo.push(UndoOp::Trash(items));
                        self.error(format!("redo trash failed: {e}"));
                    }
                }
            }
            UndoOp::Copy(pairs) => {
                let mut copied = 0;
                let mut last_err = None;
                for (src, dest) in &pairs {
                    if dest.exists() {
                        continue;
                    }
                    match fs::copy_to(src, dest) {
                        Ok(()) => copied += 1,
                        Err(e) => last_err = Some(e),
                    }
                }
                self.undo.push(UndoOp::Copy(pairs));
                self.reload_panel(None);
                if let Some(e) = last_err {
                    self.error(format!("copied {} item(s), last error: {}", copied, e));
                } else {
                    self.info(format!("copied {} item(s) again", copied));
                }
            }
            UndoOp::Move(pairs) => {
                let mut moved = 0;
                for (from, to) in &pairs {
                    if !to.exists() && fs::move_path(from, to).is_ok() {
                        moved += 1;
                    }
                }
                self.undo.push(UndoOp::Move(pairs));
                self.reload_panel(None);
                self.info(format!("moved {} item(s) again", moved));
            }
            UndoOp::Rename { from, to } if to.exists() => {
                self.redo.push(UndoOp::Rename { from, to });
                self.error("cannot redo rename: the new name is taken");
            }
            UndoOp::Rename { from, to } => match std::fs::rename(&from, &to) {
                Ok(()) => {
                    let name = to.file_name().map(|s| s.to_string_lossy().to_string());
                    self.undo.push(UndoOp::Rename { from, to });
                    self.reload_panel(name.as_deref());
                    self.info("rename redone");
                }
                Err(e) => {
                    self.redo.push(UndoOp::Rename { from, to });
                    self.error(format!("redo rename failed: {e}"));
                }
            },
            UndoOp::Create { path, is_dir } => {
                let result = if is_dir {
                    std::fs::create_dir(&path)
                } else {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&path)
                        .map(|_| ())
                };
                match result {
                    Ok(()) => {
                        let name = path.file_name().map(|s| s.to_string_lossy().to_string());
                        self.undo.push(UndoOp::Create { path, is_dir });
                        self.reload_panel(name.as_deref());
                        self.info("created item again");
                    }
                    Err(e) => {
                        self.redo.push(UndoOp::Create { path, is_dir });
                        self.error(format!("redo create failed: {e}"));
                    }
                }
            }
        }
    }

    fn run_spf_prompt(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            self.shell_result = None;
            return;
        }
        let cwd = self.panel().cwd.clone();
        let expanded = match resolve_prompt_substitutions(cmd, &cwd) {
            Ok(value) => value,
            Err(err) => return self.spf_prompt_error(format!("Failed during tokenization : {err}")),
        };
        let tokens = match tokenize_prompt(&expanded) {
            Ok(tokens) => tokens,
            Err(err) => return self.spf_prompt_error(format!("Failed during tokenization : {err}")),
        };
        if tokens.is_empty() {
            self.shell_result = None;
            return;
        }
        let name = tokens[0].as_str();
        let args = &tokens[1..];
        match name {
            "split" => {
                if !args.is_empty() {
                    return self.spf_prompt_error(
                        "split command should not be given arguments".to_string(),
                    );
                }
                self.message = None;
                self.new_panel();
            }
            "cd" | "open" => {
                if args.len() != 1 {
                    return self.spf_prompt_error(format!(
                        "{name} command needs exactly one argument, received {}",
                        args.len()
                    ));
                }
                let target = self.resolve_arg(&args[0]);
                self.message = None;
                if name == "cd" {
                    self.cd_to(target);
                } else {
                    self.open_in_new_panel(target);
                }
            }
            _ => return self.spf_prompt_error(format!("Invalid spf command : {name}")),
        }
        let ok = !self.message.as_ref().map(|m| m.error).unwrap_or(false);
        let text = self
            .message
            .as_ref()
            .map(|m| m.text.clone())
            .unwrap_or_else(|| format!("ran: {cmd}"));
        self.shell_result = Some((ok, text));
        if !ok || !self.cfg.shell_close_on_success {
            self.vim.start_input(crate::vim::Mode::Shell, String::new());
        }
    }

    fn spf_prompt_error(&mut self, text: String) {
        self.error(text.clone());
        self.shell_result = Some((false, text));
        self.vim.start_input(crate::vim::Mode::Shell, String::new());
    }

    fn cd_to(&mut self, target: PathBuf) {
        if target.is_file() {
            let name = target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let parent = target
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.panel().cwd.clone());
            self.goto_path(parent, Some(&name));
        } else if target.is_dir() {
            self.goto_path(target, None);
        } else {
            self.error(format!("not a directory: {}", target.display()));
        }
    }

    fn open_in_new_panel(&mut self, target: PathBuf) {
        if target.is_dir() {
            self.new_panel_at(target);
        } else if target.is_file() {
            let name = target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let parent = target
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.panel().cwd.clone());
            self.new_panel_at(parent);
            self.reload_panel(Some(&name));
        } else {
            self.error(format!("path not found: {}", target.display()));
        }
    }

    fn start_fzf(&mut self) {
        if self.modal.is_some() {
            return;
        }
        for tool in ["fzf", "fd"] {
            let ok = Command::new(tool)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                self.error(format!("{tool} not available (install {tool})"));
                return;
            }
        }
        let cwd = self.panel().cwd.clone();
        let hidden = if self.show_hidden { " --hidden" } else { "" };
        let script = format!(
            "fd --color never{hidden} --type f --type d | fzf --reverse --prompt='fzf> '"
        );
        self.pending_launch = Some(ExternalLaunch {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), script],
            cwd: Some(cwd),
            capture: false,
            fzf_select: true,
        });
    }

    /// Called by the main loop after interactive fzf returns its selection.
    pub fn fzf_finished(&mut self, output: String) {
        let selected = output.trim();
        if selected.is_empty() {
            return;
        }
        let cwd = self.panel().cwd.clone();
        let selected_path = PathBuf::from(selected);
        let path = if selected_path.is_absolute() {
            selected_path
        } else {
            cwd.join(selected_path)
        };
        if path.is_dir() {
            self.goto_path(path, None);
        } else if path.is_file() {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let parent = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or(cwd);
            self.goto_path(parent, Some(&name));
        } else {
            self.error(format!("fzf selection not found: {}", path.display()));
        }
    }

    fn run_shell(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        let cwd = self.panel().cwd.clone();
        self.pending_launch = Some(ExternalLaunch {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), cmd.to_string()],
            cwd: Some(cwd),
            capture: true,
            fzf_select: false,
        });
        self.shell_result = Some((true, format!("running: {cmd}")));
    }

    /// Called by the main loop after a captured shell-prompt command finishes.
    pub fn shell_finished(&mut self, code: i32, output: String) {
        let ok = code == 0;
        let output = output
            .trim()
            .chars()
            .filter(|c| *c != '\u{1b}')
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect::<String>();
        let detail = if output.is_empty() {
            "(No output)".to_string()
        } else {
            output.chars().take(160).collect()
        };
        let result = format!("Command exited with status {code}, {detail}");
        if self.cfg.shell_close_on_success && ok {
            self.vim.mode = crate::vim::Mode::Normal;
            self.shell_result = None;
            self.info(result);
        } else {
            self.shell_result = Some((ok, result));
        }
    }

    pub fn after_external(&mut self) {
        self.reload_panel(None);
    }

    fn new_panel(&mut self) {
        let cwd = self.panel().cwd.clone();
        self.new_panel_at(cwd);
    }

    fn new_panel_at(&mut self, cwd: PathBuf) {
        if self.panels.len() >= 10 {
            self.error("maximum number of panels is 10");
            return;
        }
        let mut panel = Panel::new(cwd, self.show_hidden);
        panel.sort = self.panel().sort;
        panel.reverse = self.panel().reverse;
        panel.case_sensitive = self.cfg.case_sensitive_sort;
        panel.reload(self.show_hidden, None);
        self.panels.push(panel);
        self.active = self.panels.len() - 1;
        self.after_panel_switch();
        self.info(format!("panel {} of {}", self.active + 1, self.panels.len()));
    }

    fn close_panel(&mut self) {
        if self.panels.len() <= 1 {
            self.error("cannot close the last panel");
            return;
        }
        self.panels.remove(self.active);
        if self.active >= self.panels.len() {
            self.active = self.panels.len() - 1;
        }
        self.after_panel_switch();
        self.info(format!("panel {} of {}", self.active + 1, self.panels.len()));
    }

    fn next_panel(&mut self) {
        if self.panels.len() <= 1 {
            return;
        }
        self.active = (self.active + 1) % self.panels.len();
        self.after_panel_switch();
    }

    fn prev_panel(&mut self) {
        if self.panels.len() <= 1 {
            return;
        }
        self.active = (self.active + self.panels.len() - 1) % self.panels.len();
        self.after_panel_switch();
    }

    fn after_panel_switch(&mut self) {
        self.focus_sidebar = false;
        self.visual_anchor = None;
        self.preview_path = None;
        self.preview_offset = 0;
        self.image_art_key = None;
        self.refresh_preview();
    }

    fn goto_checked(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.goto_path(path, None);
        } else {
            self.error(format!("{} does not exist", path.display()));
        }
    }

    fn follow_link(&mut self) {
        let Some(entry) = self.panel().current().cloned() else {
            return;
        };
        if !entry.is_symlink {
            self.info("not a symlink");
            return;
        }
        let target = entry.path.canonicalize().unwrap_or_else(|_| entry.path.clone());
        if target.is_dir() {
            self.goto_path(target, None);
        } else {
            let parent = target
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.panel().cwd.clone());
            let name = target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            self.goto_path(parent, Some(&name));
        }
    }

    /// Write the selection to the chooser file. Returns true when the file was
    /// written and the app is quitting; a failed write falls back to the
    /// normal action, matching Superfile.
    fn choose_paths(&mut self, paths: &[PathBuf]) -> bool {
        let Some(target) = self.chooser_file.clone() else {
            return false;
        };
        let text = paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        match std::fs::write(&target, text) {
            Ok(()) => {
                self.should_quit = true;
                true
            }
            Err(e) => {
                self.error(format!("chooser file: {e}"));
                false
            }
        }
    }

    fn copy_targets(&self) -> Vec<PathBuf> {
        if !self.panel().selected.is_empty() {
            self.panel()
                .entries
                .iter()
                .filter(|e| self.panel().selected.contains(&e.path))
                .map(|e| e.path.clone())
                .collect()
        } else {
            self.panel().current().map(|e| e.path.clone()).into_iter().collect()
        }
    }

    fn copy_text(&mut self, text: String, label: &str) {
        match clipboard::copy(&text) {
            Ok(()) => self.info(format!("copied {} ({})", label, text.lines().count())),
            Err(e) => self.error(format!("copy failed: {e}")),
        }
    }

    fn copy_paths(&mut self) {
        let paths = self.copy_targets();
        if paths.is_empty() {
            self.error("nothing to copy");
            return;
        }
        let text = paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        self.copy_text(text, "path");
    }

    fn copy_dirs(&mut self) {
        let paths = self.copy_targets();
        if paths.is_empty() {
            self.error("nothing to copy");
            return;
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        for path in paths {
            let dir = if path.is_dir() {
                path
            } else {
                path.parent().map(Path::to_path_buf).unwrap_or_default()
            };
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        let text = dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        self.copy_text(text, "directory");
    }

    fn copy_names(&mut self, stem_only: bool) {
        let paths = self.copy_targets();
        let names: Vec<String> = paths
            .iter()
            .filter_map(|p| {
                if stem_only {
                    p.file_stem()
                } else {
                    p.file_name()
                }
                .map(|s| s.to_string_lossy().to_string())
            })
            .collect();
        if names.is_empty() {
            self.error("nothing to copy");
            return;
        }
        self.copy_text(names.join("\n"), if stem_only { "name" } else { "filename" });
    }

    fn copy_urls(&mut self, dirs_only: bool) {
        let paths = self.copy_targets();
        if paths.is_empty() {
            self.error("nothing to copy");
            return;
        }
        let urls: Vec<String> = paths
            .iter()
            .map(|path| {
                let target = if dirs_only {
                    if path.is_dir() {
                        path.clone()
                    } else {
                        path.parent().map(Path::to_path_buf).unwrap_or_default()
                    }
                } else {
                    path.clone()
                };
                format!(
                    "file://{}",
                    fs::percent_encode(&target.display().to_string())
                )
            })
            .collect();
        self.copy_text(urls.join("\n"), "URL");
    }

    fn delete_indices(&mut self, indices: &[usize]) {
        let paths: Vec<PathBuf> = indices
            .iter()
            .filter_map(|&i| self.panel().entries.get(i).map(|e| e.path.clone()))
            .collect();
        if paths.is_empty() {
            return;
        }
        self.request_delete(paths, true);
    }

    fn toggle_pin(&mut self) {
        let cwd = self.panel().cwd.clone();
        let mut pins = config::load_pinned_dirs();
        if let Some(pos) = pins.iter().position(|dir| dir.path == cwd) {
            pins.remove(pos);
            self.info(format!("unpinned {}", cwd.display()));
        } else {
            pins.push(config::PinnedDir {
                path: cwd.clone(),
                name: None,
            });
            self.info(format!("pinned {}", cwd.display()));
        }
        config::save_pinned_dirs(&pins);
        self.rebuild_sidebar();
    }

    fn rebuild_sidebar(&mut self) {
        let filter = self.sidebar.filter.clone();
        let filter_input = self.sidebar.filter_input;
        let selected = self.sidebar.selected_path().cloned();
        let sections = self.cfg.sidebar_sections.clone();
        let mut sidebar = Sidebar::build(&sections);
        sidebar.filter = filter;
        sidebar.filter_input = filter_input;
        sidebar.reset_cursor();
        if let Some(path) = selected {
            if let Some(i) = sidebar.rows.iter().position(|row| {
                matches!(row, SidebarRow::Item { path: row_path, .. } if row_path == &path)
            }) {
                sidebar.cursor = i;
            }
        }
        self.sidebar = sidebar;
    }

    fn start_sidebar_rename(&mut self) {
        let Some(path) = self.sidebar.selected_path().cloned() else {
            return;
        };
        let Some(dir) = config::load_pinned_dirs()
            .into_iter()
            .find(|dir| dir.path == path)
        else {
            self.info("only pinned directories can be renamed");
            return;
        };
        let name = dir.display_name();
        self.sidebar_rename = Some((path, name));
    }

    fn commit_sidebar_rename(&mut self) {
        let Some((path, name)) = self.sidebar_rename.take() else {
            return;
        };
        if name.trim().is_empty() {
            self.sidebar_rename = Some((path, name));
            self.error("the name cannot be empty");
            return;
        }
        let mut pins = config::load_pinned_dirs();
        if let Some(dir) = pins.iter_mut().find(|dir| dir.path == path) {
            dir.name = Some(name.trim().to_string());
            config::save_pinned_dirs(&pins);
            self.rebuild_sidebar();
            self.info(format!("renamed pinned directory to {}", name.trim()));
        }
    }

    fn compress(&mut self) {
        let paths = self.copy_targets();
        if paths.is_empty() {
            self.error("nothing to compress");
            return;
        }
        let base = paths[0]
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "archive".to_string());
        let stem = Path::new(&base)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.trim_matches('.').is_empty())
            .unwrap_or_else(|| base.clone());
        let cwd = self.panel().cwd.clone();
        let dest = fs::unique_dest(&cwd, &format!("{stem}.zip"));
        let names: Vec<String> = paths
            .iter()
            .filter_map(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
            .collect();
        let result = if command_exists("7z") {
            std::process::Command::new("7z")
                .current_dir(&cwd)
                .arg("a")
                .arg("-tzip")
                .arg("-y")
                .arg(&dest)
                .args(&names)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        } else if command_exists("zip") {
            std::process::Command::new("zip")
                .current_dir(&cwd)
                .arg("-r")
                .arg(&dest)
                .args(&names)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        } else {
            self.error("compressing needs 7z or zip");
            return;
        };
        match result {
            Ok(status) if status.success() => {
                let name = dest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                self.reload_panel(Some(&name));
                self.info(format!("created {}", name));
            }
            Ok(_) => self.error("compress failed"),
            Err(e) => self.error(format!("compress failed: {e}")),
        }
    }

    fn extract(&mut self) {
        let Some(entry) = self.panel().current().cloned() else {
            return;
        };
        if entry.is_dir {
            self.error("select an archive to extract");
            return;
        }
        let name = entry.name.clone();
        let Some(stem) = archive_stem(&name) else {
            self.error(format!("cannot extract {name}: unsupported archive"));
            return;
        };
        let cwd = self.panel().cwd.clone();
        let out = fs::unique_dest(&cwd, stem);
        if std::fs::create_dir_all(&out).is_err() {
            self.error("cannot create the extraction directory");
            return;
        }
        let result = if command_exists("7z") {
            std::process::Command::new("7z")
                .arg("x")
                .arg("-y")
                .arg(format!("-o{}", out.display()))
                .arg(&entry.path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        } else if command_exists("unzip") && name.to_lowercase().ends_with(".zip") {
            std::process::Command::new("unzip")
                .arg("-q")
                .arg("-o")
                .arg(&entry.path)
                .arg("-d")
                .arg(&out)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        } else if command_exists("tar") {
            std::process::Command::new("tar")
                .arg("-xf")
                .arg(&entry.path)
                .arg("-C")
                .arg(&out)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        } else {
            self.error("extracting needs 7z, unzip or tar");
            return;
        };
        match result {
            Ok(status) if status.success() => {
                let dir = out.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                self.reload_panel(Some(&dir));
                self.info(format!("extracted into {}", dir));
            }
            Ok(_) => self.error("extract failed"),
            Err(e) => self.error(format!("extract failed: {e}")),
        }
    }

    /// Quit unless background jobs are still running; in that case ask first.
    fn request_quit(&mut self, cd: bool) {
        if self.jobs.is_empty() {
            self.finish_quit(cd);
        } else {
            self.quit_confirm = Some(cd);
        }
    }

    fn finish_quit(&mut self, cd: bool) {
        if cd || self.cfg.cd_on_quit {
            self.write_last_dir();
        }
        self.should_quit = true;
    }

    pub fn quit_prompt(&self) -> bool {
        self.quit_confirm.is_some()
    }

    pub fn delete_prompt(&self) -> Option<(bool, usize)> {
        self.delete_confirm
            .as_ref()
            .map(|d| (d.permanent, d.paths.len()))
    }

    pub fn rename_prompt(&self) -> Option<(String, String)> {
        self.rename_confirm.as_ref().map(|(from, to)| {
            let name = |p: &Path| {
                p.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            };
            (name(from), name(to))
        })
    }

    fn write_last_dir(&self) {
        let cwd = self.panel().cwd.display().to_string().replace('\'', "'\\''");
        let path = config::last_dir_file();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, format!("cd '{cwd}'"));
    }

    fn editor_command(&self, dir: bool) -> Vec<String> {
        let mut editor = if dir {
            self.cfg.dir_editor.trim().to_string()
        } else {
            self.cfg.editor.trim().to_string()
        };
        if editor.is_empty() {
            editor = std::env::var("EDITOR").unwrap_or_default();
        }
        if editor.trim().is_empty() {
            editor = if dir {
                "vi".to_string()
            } else {
                "nano".to_string()
            };
        }
        editor.split_whitespace().map(str::to_string).collect()
    }

    fn edit_path(&mut self, path: &Path) {
        self.edit_path_mode(path, false)
    }

    fn edit_path_mode(&mut self, path: &Path, dir: bool) {
        let mut words = self.editor_command(dir);
        if words.is_empty() {
            self.error("no editor configured");
            return;
        }
        let program = words.remove(0);
        let mut args = words;
        args.push(path.display().to_string());
        self.pending_launch = Some(ExternalLaunch {
            program,
            args,
            cwd: None,
            capture: false,
            fzf_select: false,
        });
    }

    fn create_item(&mut self, input: &str) {
        let input = input.trim();
        if input.is_empty() {
            self.error("create cancelled: empty name");
            return;
        }
        if let Err(msg) = validate_create_name(input) {
            self.error(msg);
            return;
        }
        let is_dir = input.ends_with('/');
        let trimmed = input.trim_end_matches('/');
        if trimmed.is_empty() {
            self.error("create cancelled: empty name");
            return;
        }
        let cwd = self.panel().cwd.clone();
        let result: std::io::Result<(PathBuf, String)> = if is_dir {
            let path = cwd.join(trimmed);
            std::fs::create_dir_all(&path).map(|_| (path, format!("{trimmed}/")))
        } else {
            let full = cwd.join(input);
            let parent = full
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| cwd.clone());
            let name = full
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let run = || -> std::io::Result<(PathBuf, String)> {
                std::fs::create_dir_all(&parent)?;
                let dest = fs::unique_dest(&parent, &name);
                let created = fs::create_file(&parent, &dest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())?;
                let created_name = created
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                Ok((created, created_name))
            };
            run()
        };
        match result {
            Ok((path, name)) => {
                let select = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string());
                self.push_undo(UndoOp::Create { path, is_dir });
                self.reload_panel(select.as_deref());
                self.info(format!("created {name}"));
            }
            Err(e) => self.error(format!("create failed: {e}")),
        }
    }

    fn rename_current(&mut self, new_name: &str) {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            self.error("rename cancelled: empty name");
            return;
        }
        let Some(entry) = self.panel().current().cloned() else {
            return;
        };
        if new_name == entry.name {
            return;
        }
        let to = self.panel().cwd.join(new_name);
        if to.exists() {
            self.rename_confirm = Some((entry.path, to));
            return;
        }
        self.perform_rename(entry.path, to);
    }

    fn execute_rename_confirm(&mut self) {
        let Some((from, to)) = self.rename_confirm.take() else {
            return;
        };
        self.perform_rename(from, to);
    }

    fn perform_rename(&mut self, from: PathBuf, to: PathBuf) {
        let new_name = to
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        match std::fs::rename(&from, &to) {
            Ok(()) => {
                self.push_undo(UndoOp::Rename { from, to });
                self.reload_panel(Some(&new_name));
                self.info(format!("renamed to {}", new_name));
            }
            Err(e) => self.error(format!("rename failed: {e}")),
        }
    }

    fn set_sort(&mut self, key: fs::SortKey, reverse: bool) {
        let current = self.panel().current().map(|e| e.name.clone());
        let panel = self.panel_mut();
        panel.sort = key;
        panel.reverse = reverse;
        self.reload_panel(current.as_deref());
        self.info(format!(
            "sort: {}{}",
            key.label(),
            if reverse { " (reverse)" } else { "" }
        ));
    }

    fn command_sort(&mut self, arg: &str) {
        let arg = arg.trim();
        if arg.is_empty() || arg.eq_ignore_ascii_case("reverse") {
            self.set_sort(self.panel().sort, !self.panel().reverse);
        } else if let Some(key) = fs::SortKey::parse(arg) {
            self.set_sort(key, false);
        } else {
            self.error("usage: :sort name|size|time|type|natural|reverse");
        }
    }

    fn resolve_arg(&self, arg: &str) -> PathBuf {
        if arg.trim().is_empty() {
            return config::home_dir();
        }
        let target = fs::expand_tilde(arg.trim());
        if target.is_absolute() {
            target
        } else {
            self.panel().cwd.join(target)
        }
    }

    fn run_command(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        if let Some(rest) = cmd.strip_prefix('!') {
            self.run_shell(rest.trim());
            return;
        }
        let mut parts = cmd.split_whitespace();
        let name = parts.next().unwrap_or("");
        let rest = parts.collect::<Vec<_>>().join(" ");
        match name {
            "q" | "quit" | "wq" | "qall" => self.request_quit(false),
            "q!" | "quit!" => self.finish_quit(false),
            "!" | "sh" | "shell" => self.run_shell(&rest),
            "cd" => {
                let target = self.resolve_arg(&rest);
                self.cd_to(target);
            }
            "open" => {
                if rest.is_empty() {
                    self.error("usage: :open <path>");
                    return;
                }
                let target = self.resolve_arg(&rest);
                self.open_in_new_panel(target);
            }
            "split" => {
                if rest.is_empty() {
                    self.new_panel();
                } else {
                    let target = self.resolve_arg(&rest);
                    self.open_in_new_panel(target);
                }
            }
            "filter" => {
                self.panel_mut().filter = rest.trim().to_string();
                self.reload_panel(None);
                if rest.trim().is_empty() {
                    self.info("filter cleared");
                } else {
                    self.info(format!("filter: {}", rest.trim()));
                }
            }
            "mkdir" | "touch" => {
                if rest.is_empty() {
                    self.error(format!("usage: :{} <name>", name));
                    return;
                }
                let result = if name == "mkdir" {
                    fs::create_dir(&self.panel().cwd, &rest)
                } else {
                    fs::create_file(&self.panel().cwd, &rest)
                };
                match result {
                    Ok(path) => {
                        self.push_undo(UndoOp::Create {
                            path,
                            is_dir: name == "mkdir",
                        });
                        self.reload_panel(Some(&rest));
                        self.info(format!("created {}", rest));
                    }
                    Err(e) => self.error(format!("{} failed: {e}", name)),
                }
            }
            "e" | "edit" => {
                if rest.is_empty() {
                    self.error("usage: :e <path>");
                    return;
                }
                let target = fs::expand_tilde(&rest);
                let target = if target.is_absolute() {
                    target
                } else {
                    self.panel().cwd.join(target)
                };
                if target.exists() {
                    self.edit_path(&target);
                } else {
                    self.error(format!("not found: {}", target.display()));
                }
            }
            "refresh" | "reload" => {
                self.reload_panel(None);
                self.info("refreshed");
            }
            "pin" => self.toggle_pin(),
            "new" | "newpanel" => self.new_panel(),
            "close" | "closepanel" => self.close_panel(),
            "next" => self.next_panel(),
            "prev" => self.prev_panel(),
            "hidden" => {
                self.show_hidden = !self.show_hidden;
                self.reload_panel(None);
                self.info(if self.show_hidden {
                    "hidden files shown"
                } else {
                    "hidden files hidden"
                });
            }
            "pwd" => {
                let cwd = self.panel().cwd.display().to_string();
                self.info(cwd);
            }
            "sort" => self.command_sort(&rest),
            "meta" | "info" => {
                if self.panel().current().is_some() {
                    self.modal = Some(Modal::meta());
                }
            }
            "help" => {
                self.info("hjkl move · gg/G · ctrl+o/i history · v visual · y/d/p · x cut · a new · r rename · e edit · u undo (restore in trash) · ctrl+r redo · J/K scroll · f preview · o sort menu · I metadata · / search · : command · s fd · z zoxide · Z fzf · gh home · gc config · gd downloads · gp projects · gt trash · gT /tmp · gr / · cc copy · P pin · D delete · ctrl+a zip · ctrl+e unzip · ctrl+n/w panels · ctrl+p processes · ctrl+d metadata · > SPF prompt · :!cmd shell · ? help");
            }
            _ => {
                // Superfile's command line executes shell commands. Preserve our
                // vim-style internal commands above, but fall back to shell.
                self.run_shell(cmd);
            }
        }
    }

    fn open_external(&mut self, path: &Path) {
        let ext = path
            .extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let program = self
            .cfg
            .open_with
            .get(&ext)
            .cloned()
            .unwrap_or_else(|| "xdg-open".to_string());
        let result = std::process::Command::new(&program)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match result {
            Ok(_) => self.info(format!("opened {} with {program}", path.display())),
            Err(e) => self.error(format!("cannot open {}: {e}", path.display())),
        }
    }

    fn apply_live_search(&mut self) {
        let query = self.vim.input.clone();
        if query.is_empty() {
            self.search_query = None;
            if let Some(origin) = self.search_origin {
                self.set_cursor(origin);
            }
            return;
        }
        self.search_query = Some(query);
        let origin = self.search_origin.unwrap_or(self.panel().cursor);
        self.jump_to_match_from(origin);
    }

    fn apply_live_filter(&mut self) {
        let text = self.vim.input.clone();
        if self.panel().filter == text {
            return;
        }
        self.panel_mut().filter = text;
        let show_hidden = self.show_hidden;
        self.panel_mut().reload(show_hidden, None);
        self.preview_path = None;
        self.refresh_preview();
    }

    fn cancel_search(&mut self) {
        let origin = self.search_origin.take();
        self.search_query = None;
        if let Some(origin) = origin {
            self.set_cursor(origin);
        }
    }

    fn matching_indices(&self, query: &str) -> Vec<usize> {
        let q = query.to_lowercase();
        self.panel()
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    fn jump_to_match_from(&mut self, origin: usize) {
        let Some(query) = self.search_query.clone() else {
            return;
        };
        let matches = self.matching_indices(&query);
        if matches.is_empty() {
            self.error(format!("no match for /{}", query));
            return;
        }
        let target = matches
            .iter()
            .find(|&&i| i >= origin)
            .or_else(|| matches.first())
            .copied()
            .unwrap_or(origin);
        self.set_cursor(target);
    }

    fn search_step(&mut self, forward: bool) {
        let Some(query) = self.search_query.clone() else {
            self.error("no active search (use /)");
            return;
        };
        let matches = self.matching_indices(&query);
        if matches.is_empty() {
            self.error(format!("no match for /{}", query));
            return;
        }
        let cursor = self.panel().cursor;
        let target = if forward {
            matches
                .iter()
                .find(|&&i| i > cursor)
                .or_else(|| matches.first())
        } else {
            matches
                .iter()
                .rev()
                .find(|&&i| i < cursor)
                .or_else(|| matches.last())
        };
        if let Some(&t) = target {
            self.set_cursor(t);
        }
    }

    fn preview_line_count(&self) -> usize {
        match &self.preview.kind {
            PreviewKind::None => 1,
            PreviewKind::Text(v) => v.len(),
            PreviewKind::Dir(v) => v.len().max(1),
            PreviewKind::Info(v) => v.len(),
            PreviewKind::Image { art, .. } => art.len().max(1),
        }
    }

    fn scroll_preview(&mut self, delta: i32) {
        if !self.preview_open {
            return;
        }
        let total = self.preview_line_count();
        let view = self.preview_view_height.max(1);
        let max = total.saturating_sub(view) as i32;
        let next = (self.preview_offset as i32 + delta).clamp(0, max);
        self.preview_offset = next as usize;
    }

    fn refresh_preview(&mut self) {
        let Some(entry) = self.panel().current().cloned() else {
            self.preview = Preview::none();
            self.preview_path = None;
            return;
        };
        if self.preview_path.as_deref() == Some(entry.path.as_path()) {
            return;
        }
        self.preview_path = Some(entry.path.clone());
        self.preview_offset = 0;
        self.image_art_key = None;
        if entry.is_dir {
            let mut entries = fs::list_dir(&entry.path, self.show_hidden).unwrap_or_default();
            fs::sort_entries(
                &mut entries,
                self.panel().sort,
                self.panel().reverse,
                self.panel().case_sensitive,
            );
            self.preview = Preview {
                kind: PreviewKind::Dir(entries),
            };
            return;
        }

        let ext = entry
            .path
            .extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let image_exts = [
            "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tiff", "svg", "avif",
        ];
        if image_exts.contains(&ext.as_str()) && self.cfg.show_image_preview {
            self.preview = Preview {
                kind: PreviewKind::Image {
                    info: format!(
                        "{} image\n{}",
                        ext.to_uppercase(),
                        fs::human_size_with(entry.size, self.cfg.file_size_use_si)
                    ),
                    art: Vec::new(),
                },
            };
            return;
        }

        let info = format!(
            "{}\n{}\n{}\n{}",
            entry.name,
            fs::human_size_with(entry.size, self.cfg.file_size_use_si),
            if entry.is_symlink { "symlink" } else { "file" },
            entry
                .modified
                .map(fs::format_system_time)
                .unwrap_or_else(|| "unknown".to_string())
        );

        if self.cfg.code_previewer.trim().eq_ignore_ascii_case("bat") {
            if let Some(cmd) = bat_command() {
                if let Some(lines) = bat_preview(&cmd, &entry.path) {
                    self.preview = Preview {
                        kind: PreviewKind::Text(lines),
                    };
                    return;
                }
            }
        }

        let data = read_head(&entry.path, 256 * 1024);
        match data {
            Some(bytes) if !bytes.contains(&0) => {
                let text = String::from_utf8_lossy(&bytes);
                let lines = builtin_highlight(&text, &ext, self.palette);
                self.preview = Preview {
                    kind: PreviewKind::Text(lines),
                };
            }
            _ => {
                self.preview = Preview {
                    kind: PreviewKind::Info(info.lines().map(|s| s.to_string()).collect()),
                };
            }
        }
    }
}

/// A small built-in highlighter for Superfile's default `code_previewer`.
/// It is intentionally dependency-free: comments, strings, numbers and common
/// language keywords are enough to make code previews readable at a glance.
fn builtin_highlight(text: &str, ext: &str, pal: Palette) -> Vec<Line<'static>> {
    const RUST: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
        "type", "unsafe", "use", "where", "while",
    ];
    const PY: &[&str] = &[
        "and", "as", "async", "await", "break", "class", "continue", "def", "del", "elif", "else",
        "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
        "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with",
        "yield",
    ];
    const JS: &[&str] = &[
        "async", "await", "break", "case", "catch", "class", "const", "continue", "default",
        "delete", "else", "export", "extends", "false", "finally", "for", "from", "function",
        "if", "import", "in", "instanceof", "let", "new", "null", "of", "return", "static",
        "super", "switch", "this", "throw", "true", "try", "typeof", "undefined", "var", "while",
        "yield",
    ];
    const SHELL: &[&str] = &[
        "case", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if", "in",
        "local", "then", "while",
    ];
    const TOML: &[&str] = &["false", "true"];
    const SQL: &[&str] = &[
        "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create",
        "table", "alter", "drop", "join", "on", "group", "by", "order", "limit", "and", "or", "not",
        "null", "true", "false",
    ];

    let (keywords, comment): (&[&str], &str) = match ext {
        "rs" => (RUST, "//"),
        "py" | "pyw" => (PY, "#"),
        "js" | "jsx" | "ts" | "tsx" => (JS, "//"),
        "go" => (JS, "//"),
        "sh" | "bash" | "zsh" | "fish" => (SHELL, "#"),
        "toml" | "conf" | "ini" => (TOML, "#"),
        "yaml" | "yml" => (TOML, "#"),
        "sql" => (SQL, "--"),
        "lua" => (JS, "--"),
        "c" | "h" | "cc" | "cpp" | "hpp" | "java" | "cs" | "php" | "swift" | "kt" => (JS, "//"),
        _ => (&[], ""),
    };

    let keyword_color = pal.top_path;
    let string_color = pal.correct;
    let comment_color = pal.sidebar_title;
    let number_color = pal.help_hotkey;

    text.lines()
        .take(2000)
        .map(|line| {
            let line = line.replace('\t', "    ");
            if keywords.is_empty() || line.trim_start().starts_with(comment) {
                let color = if line.trim_start().starts_with(comment) && !comment.is_empty() {
                    Some(comment_color)
                } else {
                    None
                };
                return match color {
                    Some(color) => Line::from(Span::styled(line, Style::default().fg(color))),
                    None => Line::from(line),
                };
            }
            let chars: Vec<char> = line.chars().collect();
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut i = 0;
            let push = |spans: &mut Vec<Span<'static>>, text: String, color: Color| {
                if let Some(last) = spans.last_mut() {
                    if last.style.fg == Some(color) {
                        last.content.to_mut().push_str(&text);
                        return;
                    }
                }
                spans.push(Span::styled(text, Style::default().fg(color)));
            };
            let base = pal.fg;
            while i < chars.len() {
                let c = chars[i];
                if !comment.is_empty()
                    && chars[i..].iter().collect::<String>().starts_with(comment)
                {
                    push(&mut spans, chars[i..].iter().collect(), comment_color);
                    break;
                }
                if c == '"' || c == '\'' || c == '`' {
                    let mut token = String::new();
                    token.push(c);
                    i += 1;
                    while i < chars.len() {
                        token.push(chars[i]);
                        let quote = chars[i] == c;
                        i += 1;
                        if quote {
                            break;
                        }
                        if c != '`' && chars.get(i - 1) == Some(&'\\') && i < chars.len() {
                            token.push(chars[i]);
                            i += 1;
                        }
                    }
                    push(&mut spans, token, string_color);
                    continue;
                }
                if c.is_ascii_digit() {
                    let mut token = String::new();
                    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                        token.push(chars[i]);
                        i += 1;
                    }
                    push(&mut spans, token, number_color);
                    continue;
                }
                if c.is_alphabetic() || c == '_' {
                    let mut token = String::new();
                    while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                        token.push(chars[i]);
                        i += 1;
                    }
                    let color = if keywords.contains(&token.as_str()) {
                        keyword_color
                    } else {
                        base
                    };
                    push(&mut spans, token, color);
                    continue;
                }
                push(&mut spans, c.to_string(), base);
                i += 1;
            }
            Line::from(spans)
        })
        .collect()
}

/// `bat` output with ANSI colours, converted to ratatui lines. Background
/// colours are deliberately dropped so `transparent_background` keeps working.
fn bat_preview(cmd: &str, path: &Path) -> Option<Vec<Line<'static>>> {
    let out = std::process::Command::new(cmd)
        .args([
            "--style=plain",
            "--color=always",
            "--paging=never",
            "--line-range=:2000",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Some(
        text.lines()
            .map(|l| parse_ansi_line(&l.replace('\t', "    ")))
            .collect(),
    )
}

fn bat_command() -> Option<String> {
    for name in ["bat", "batcat"] {
        if command_exists(name) {
            return Some(name.to_string());
        }
    }
    None
}

fn parse_ansi_line(input: &str) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut style = Style::default();
    let mut text = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            let mut seq = String::new();
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
                seq.push(c);
            }
            if !text.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut text), style));
            }
            apply_sgr(&seq, &mut style);
        } else {
            text.push(c);
        }
    }
    if !text.is_empty() {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

fn apply_sgr(seq: &str, style: &mut Style) {
    let parts: Vec<&str> = seq.split(';').collect();
    let mut i = 0;
    while i < parts.len() {
        let code = parts[i].parse::<u16>().unwrap_or(0);
        match code {
            0 => *style = Style::default(),
            1 => *style = style.add_modifier(Modifier::BOLD),
            2 => *style = style.add_modifier(Modifier::DIM),
            3 => *style = style.add_modifier(Modifier::ITALIC),
            4 => *style = style.add_modifier(Modifier::UNDERLINED),
            7 => *style = style.add_modifier(Modifier::REVERSED),
            22 => *style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => *style = style.remove_modifier(Modifier::ITALIC),
            24 => *style = style.remove_modifier(Modifier::UNDERLINED),
            27 => *style = style.remove_modifier(Modifier::REVERSED),
            30..=37 => {
                *style = style.fg(basic_color(code - 30));
            }
            39 => *style = style.fg(Color::Reset),
            40..=47 | 49 => {}
            90..=97 => {
                *style = style.fg(bright_color(code - 90));
            }
            38 | 48 => {
                let color = match parts.get(i + 1).copied() {
                    Some("5") => {
                        let n = parts.get(i + 2).and_then(|p| p.parse::<u8>().ok());
                        i += 2;
                        n.map(Color::Indexed)
                    }
                    Some("2") => {
                        let r = parts.get(i + 2).and_then(|p| p.parse::<u8>().ok());
                        let g = parts.get(i + 3).and_then(|p| p.parse::<u8>().ok());
                        let b = parts.get(i + 4).and_then(|p| p.parse::<u8>().ok());
                        i += 4;
                        match (r, g, b) {
                            (Some(r), Some(g), Some(b)) => Some(Color::Rgb(r, g, b)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if code == 38 {
                    if let Some(color) = color {
                        *style = style.fg(color);
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn basic_color(n: u16) -> Color {
    match n {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        _ => Color::Gray,
    }
}

fn bright_color(n: u16) -> Color {
    match n {
        0 => Color::DarkGray,
        1 => Color::LightRed,
        2 => Color::LightGreen,
        3 => Color::LightYellow,
        4 => Color::LightBlue,
        5 => Color::LightMagenta,
        6 => Color::LightCyan,
        _ => Color::White,
    }
}

/// Resolve a startup path the way Superfile does: use it when it exists,
/// otherwise ask zoxide when enabled, and fall back to the home directory.
fn resolve_initial_path(path: PathBuf, cfg: &Config) -> PathBuf {
    if path.exists() {
        return path;
    }
    if cfg.zoxide_support {
        if let Some(found) = zoxide_query(&path) {
            return found;
        }
    }
    config::home_dir()
}

impl App {
    /// Record directory visits in zoxide, matching Superfile's
    /// `trackDirectoryWithZoxide`.
    fn track_zoxide(&self, path: &Path) {
        if !self.cfg.zoxide_support {
            return;
        }
        let _ = Command::new("zoxide")
            .arg("add")
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn zoxide_query(query: &Path) -> Option<PathBuf> {
    let output = Command::new("zoxide")
        .arg("query")
        .arg(query)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let first = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    if first.is_empty() {
        return None;
    }
    let path = PathBuf::from(first);
    path.is_dir().then_some(path)
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(name);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn archive_stem(name: &str) -> Option<&str> {
    const EXTS: &[&str] = &[
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".txz", ".tzst", ".zip",
        ".7z", ".rar", ".iso", ".tar", ".gz", ".bz2", ".xz", ".zst",
    ];
    let lower = name.to_lowercase();
    for ext in EXTS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return name.get(..name.len() - ext.len());
        }
    }
    None
}

fn chafa_art(path: &Path, width: usize, height: usize) -> Vec<String> {
    if width < 4 || height < 2 {
        return Vec::new();
    }
    let size = format!("{width}x{height}");
    let output = std::process::Command::new("chafa")
        .args([
            "-f",
            "symbols",
            "-c",
            "none",
            "-O",
            "0",
            "--polite",
            "on",
            "--relative",
            "off",
            "--animate",
            "off",
            "--probe",
            "off",
            "--margin-bottom",
            "0",
            "--margin-right",
            "0",
            "--label",
            "off",
            "--size",
            &size,
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .take(height)
        .map(|line| line.trim_end().to_string())
        .collect()
}

fn read_head(path: &Path, limit: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    f.by_ref().take(limit).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Custom hotkeys are additive, but explicit Superfile-configured commands
/// should win over colliding vim defaults when the user chose that key.
/// Core vim editing/motion semantics still win for unconfigured keys.
/// Superfile's prompt tokenizer: respects single/double quotes and backslash
/// escapes for quotes, backslash and space.
fn tokenize_prompt(command: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut buffer = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for r in command.chars() {
        if escaped {
            match r {
                '"' | '\'' | '\\' | ' ' => buffer.push(r),
                _ => {
                    buffer.push('\\');
                    buffer.push(r);
                }
            }
            escaped = false;
        } else if r == '\\' {
            escaped = true;
        } else if quote.is_none() && (r == '"' || r == '\'') {
            quote = Some(r);
        } else if quote == Some(r) {
            tokens.push(std::mem::take(&mut buffer));
            quote = None;
        } else if r.is_whitespace() && quote.is_none() {
            if !buffer.is_empty() {
                tokens.push(std::mem::take(&mut buffer));
            }
        } else {
            buffer.push(r);
        }
    }
    if escaped || quote.is_some() {
        return Err("unmatched quotes or escape characters in command".to_string());
    }
    if !buffer.is_empty() {
        tokens.push(buffer);
    }
    Ok(tokens)
}

/// Replace `${VAR}` with the environment value and `$(cmd)` with the shell
/// output, matching Superfile's SPF prompt substitutions.
fn resolve_prompt_substitutions(command: &str, cwd: &Path) -> Result<String, String> {
    let runes: Vec<char> = command.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < runes.len() {
        if i + 1 < runes.len()
            && runes[i] == '$'
            && (runes[i + 1] == '{' || runes[i + 1] == '(')
        {
            let open = runes[i + 1];
            let close = if open == '{' { '}' } else { ')' };
            let mut depth = 1;
            let mut j = i + 2;
            while j < runes.len() && depth != 0 {
                if runes[j] == open {
                    depth += 1;
                } else if runes[j] == close {
                    depth -= 1;
                }
                if depth != 0 {
                    j += 1;
                }
            }
            if j >= runes.len() {
                return Err(format!("could not find matching {close} for {open}"));
            }
            let token: String = runes[i + 2..j].iter().collect();
            if open == '{' {
                match std::env::var(&token) {
                    Ok(value) => out.push_str(&value),
                    Err(_) => return Err(format!("env var {token} not found")),
                }
            } else {
                let output = Command::new("sh")
                    .arg("-c")
                    .arg(&token)
                    .current_dir(cwd)
                    .output()
                    .map_err(|e| {
                        format!("could not execute shell substitution command : {token} : {e}")
                    })?;
                let text = String::from_utf8_lossy(&output.stdout);
                out.push_str(text.trim_end());
            }
            i = j + 1;
        } else {
            out.push(runes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn validate_create_name(name: &str) -> Result<(), String> {
    if name == "." || name == ".." {
        return Err("file name cannot be '.' or '..'".to_string());
    }
    if name.ends_with("/.") || name.ends_with("/..") {
        return Err("file name cannot end with '/.' or '/..'".to_string());
    }
    Ok(())
}

fn path_is_ancestor(src: &Path, dst: &Path) -> bool {
    let src = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
    let dst = dst.canonicalize().unwrap_or_else(|_| dst.to_path_buf());
    dst.starts_with(&src)
}

/// Match Superfile's paste validation: a cut cannot target its own parent
/// directory or itself, and a copy or cut cannot enter its own subtree.
fn validate_paste(cwd: &Path, paths: &[PathBuf], cut: bool) -> Result<(), String> {
    for src in paths {
        if cut && src.parent() == Some(cwd) {
            return Err("cannot paste into parent directory of source".to_string());
        }
        if cut && src == cwd {
            return Err("cannot paste a directory into itself".to_string());
        }
        if path_is_ancestor(src, cwd) {
            return Err(format!(
                "cannot {} and paste a directory into itself or its subdirectory",
                if cut { "cut" } else { "copy" }
            ));
        }
    }
    Ok(())
}

fn hotkey_override(action: &Action, custom: &Action, visual: bool) -> bool {
    match (action, custom) {
        (Action::Nop, _) => true,
        (Action::Move(Motion::Top, _), Action::HistoryBack) => true,
        (Action::Move(Motion::Bottom, _), Action::HistoryForward) => true,
        // In visual mode, select-mode movement is more useful than preview scroll.
        (Action::PreviewScroll(d), Action::SelectExtend(_)) if *d != 0 && visual => true,
        // Superfile's default dotfile toggle uses '.'; honor it when configured.
        (Action::Repeat, Action::ToggleHidden) => true,
        // A configured confirm key (e.g. space in vim-style hotkeys) should
        // confirm instead of toggling selection.
        (Action::ToggleSelect, Action::Enter) => true,
        // User-configured Superfile panel/focus/toggle/menu commands should beat
        // colliding vim scroll/search bindings (e.g. ctrl+d metadata, ctrl+f footer,
        // n new panel in vim-style superfile configs).
        (
            _,
            Action::FocusSidebar
            | Action::FocusJobs
            | Action::FocusMetadata
            | Action::OpenMeta
            | Action::ToggleFooter
            | Action::TogglePreview
            | Action::ToggleHidden
            | Action::NewPanel
            | Action::ClosePanel
            | Action::NextPanel
            | Action::PrevPanel
            | Action::OpenSort
            | Action::SortReverse
            | Action::PinDir
            | Action::Compress
            | Action::Extract
            | Action::EditFile
            | Action::EditDir
            | Action::CopyPath
            | Action::CopyDirPath
            | Action::CopyName
            | Action::CopyStem
            | Action::CopyUrl
            | Action::CopyDirUrl
            | Action::CopyCwd
            | Action::Help
            | Action::ShellStart
            | Action::CommandStart
            | Action::SearchStart
            | Action::Zoxide
            | Action::Fd
            | Action::Quit
            | Action::QuitCd
            | Action::Refresh
            | Action::HistoryBack
            | Action::HistoryForward
            | Action::VisualStart
            | Action::ConfirmTyping
            | Action::CancelTyping,
        ) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_override_only_expected_builtins() {
        assert!(hotkey_override(&Action::Nop, &Action::Quit, false));
        assert!(hotkey_override(
            &Action::Move(Motion::Top, 1),
            &Action::HistoryBack,
            false
        ));
        assert!(hotkey_override(
            &Action::Move(Motion::Bottom, 1),
            &Action::HistoryForward,
            false
        ));
        assert!(hotkey_override(
            &Action::PreviewScroll(1),
            &Action::SelectExtend(true),
            true
        ));

        assert!(!hotkey_override(
            &Action::Move(Motion::Top, 1),
            &Action::GotoHome,
            false
        ));
        assert!(!hotkey_override(
            &Action::PreviewScroll(1),
            &Action::SelectExtend(true),
            false
        ));
        assert!(!hotkey_override(
            &Action::Enter,
            &Action::SelectExtend(true),
            true
        ));
        assert!(hotkey_override(
            &Action::Repeat,
            &Action::ToggleHidden,
            false
        ));
        assert!(hotkey_override(
            &Action::ToggleSelect,
            &Action::Enter,
            false
        ));
        assert!(hotkey_override(
            &Action::CreateStart,
            &Action::VisualStart,
            false
        ));
    }

    #[test]
    fn create_name_validation_matches_superfile() {
        assert!(validate_create_name("file.txt").is_ok());
        assert!(validate_create_name("sub/file.txt").is_ok());
        assert!(validate_create_name(".").is_err());
        assert!(validate_create_name("..").is_err());
        assert!(validate_create_name("a/.").is_err());
        assert!(validate_create_name("a/..").is_err());
    }

    #[test]
    fn prompt_tokenizer_matches_superfile() {
        assert_eq!(
            tokenize_prompt("open \"my dir\"").unwrap(),
            vec!["open".to_string(), "my dir".to_string()]
        );
        assert_eq!(
            tokenize_prompt("cd 'a b/c'").unwrap(),
            vec!["cd".to_string(), "a b/c".to_string()]
        );
        assert_eq!(
            tokenize_prompt("open my\\ dir").unwrap(),
            vec!["open".to_string(), "my dir".to_string()]
        );
        assert!(tokenize_prompt("open \"unterminated").is_err());
        assert!(tokenize_prompt("open trailing\\").is_err());
        assert_eq!(
            resolve_prompt_substitutions("open $(printf hi)", Path::new("/tmp")).unwrap(),
            "open hi"
        );
    }

    #[test]
    fn paste_validation_matches_superfile() {
        let base = std::env::temp_dir().join(format!("spf-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("dir");
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let file = base.join("file.txt");
        std::fs::write(&file, b"x").unwrap();

        // Cut of a file into its own directory is rejected.
        assert!(validate_paste(&base, std::slice::from_ref(&file), true).is_err());
        // Copy of a file into its own directory is allowed.
        assert!(validate_paste(&base, std::slice::from_ref(&file), false).is_ok());
        // Copy or cut of a directory into its subtree is rejected.
        assert!(validate_paste(&sub, std::slice::from_ref(&dir), false).is_err());
        assert!(validate_paste(&sub, std::slice::from_ref(&dir), true).is_err());
        // Copy of a directory into its parent is allowed.
        assert!(validate_paste(&base, std::slice::from_ref(&dir), false).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }
}

