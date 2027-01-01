use crate::clipboard;
use crate::config::{self, Config, Palette};
use crate::fs::{self, Entry, TrashItem};
use crate::kitty;
use crate::modal::Modal;
use crate::plugin;
use crate::sixel;
use crate::vim::{self, Action, Mode, Motion, Vim};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border::Set as BorderSet;
use ratatui::text::{Line, Span};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Panel {
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub offset: usize,
    pub view_height: usize,
    pub error: Option<String>,
    pub sort: fs::SortKey,
    pub reverse: bool,
    pub case_sensitive: bool,
    pub filter: String,
    dir_sig: Option<std::time::SystemTime>,
}

impl Panel {
    fn new(cwd: PathBuf, show_hidden: bool) -> Self {
        let mut p = Self {
            cwd,
            entries: Vec::new(),
            cursor: 0,
            offset: 0,
            view_height: 20,
            error: None,
            sort: fs::SortKey::Name,
            reverse: false,
            case_sensitive: false,
            filter: String::new(),
            dir_sig: None,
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
        self.dir_sig = std::fs::metadata(&self.cwd).ok().and_then(|m| m.modified().ok());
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
        let pinned: &[(&str, &str, Option<(&str, &str)>)] = &[
            ("\u{f02dc}", "Home", None),
            ("\u{f01c4}", "Desktop", Some(("XDG_DESKTOP_DIR", "Desktop"))),
            ("\u{f03d4}", "Downloads", Some(("XDG_DOWNLOAD_DIR", "Downloads"))),
            ("\u{f0219}", "Documents", Some(("XDG_DOCUMENTS_DIR", "Documents"))),
            ("\u{f02e9}", "Pictures", Some(("XDG_PICTURES_DIR", "Pictures"))),
            ("\u{f0381}", "Videos", Some(("XDG_VIDEOS_DIR", "Videos"))),
            ("\u{266c}", "Music", Some(("XDG_MUSIC_DIR", "Music"))),
            ("\u{f03e2}", "Templates", Some(("XDG_TEMPLATES_DIR", "Templates"))),
            ("\u{f0ac}", "PublicShare", Some(("XDG_PUBLICSHARE_DIR", "Public"))),
        ];
        let mut home_rows = Vec::new();
        for (icon, label, xdg) in pinned {
            let p = match xdg {
                Some((key, fallback)) => config::user_dir(key, fallback),
                None => home.clone(),
            };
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
        art: Vec<Line<'static>>,
        source: Option<PathBuf>,
        kitty: Option<PathBuf>,
        video: bool,
        pdf: bool,
    },
}

type ImageKey = (PathBuf, usize, usize, u64);

struct ImageJob {
    key: ImageKey,
    source: PathBuf,
    video: bool,
    pdf: bool,
    seek: f64,
    max_w: u32,
    max_h: u32,
    cols: usize,
    rows: usize,
    /// Render a chafa text preview on the worker instead of a terminal image.
    chafa: bool,
}

struct ImageJobResult {
    key: ImageKey,
    source: PathBuf,
    cols: usize,
    rows: usize,
    png: Option<PathBuf>,
    sixel: Option<Vec<sixel::Strip>>,
    art: Option<Vec<Line<'static>>>,
    pdf: bool,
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
    pub finished: bool,
    pub failed: bool,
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

/// State of a background tab. The active tab keeps its panels and selection in
/// `App.panels` and `App.selected`; `tabs[active_tab]` is `None` while active.
pub struct TabStash {
    pub panels: Vec<Panel>,
    pub active: usize,
    selected: HashSet<PathBuf>,
}

pub struct App {
    pub cfg: Config,
    pub palette: Palette,
    pub border: BorderSet,
    pub vim: Vim,
    hotkeys: HashMap<vim::KeySig, Action>,
    pub panels: Vec<Panel>,
    pub active: usize,
    pub selected: HashSet<PathBuf>,
    pub tabs: Vec<Option<TabStash>>,
    pub active_tab: usize,
    pub tab_titles: Vec<String>,
    pub video_seek: f64,
    last_dir_check: Instant,
    pub chooser_file: Option<PathBuf>,
    pub cwd_file: Option<PathBuf>,
    pub print_last_dir: bool,
    pub preview: Preview,
    pub preview_path: Option<PathBuf>,
    pub preview_open: bool,
    pub preview_image_rect: Option<Rect>,
    pub graphics: kitty::Graphics,
    pub sixel: sixel::SixelGraphics,
    pub preview_offset: usize,
    pub preview_view_height: usize,
    pub preview_view_width: usize,
    image_art_key: Option<ImageKey>,
    image_tx: mpsc::Sender<ImageJob>,
    image_rx: mpsc::Receiver<ImageJobResult>,
    pub meta_view_rows: usize,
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
    dir_size_tx: mpsc::Sender<(PathBuf, Arc<AtomicBool>)>,
    dir_size_rx: mpsc::Receiver<(PathBuf, u64)>,
    dir_size_cache: HashMap<PathBuf, u64>,
    dir_size_pending: Option<PathBuf>,
    dir_size_cancel: Option<Arc<AtomicBool>>,
    pub modal: Option<Modal>,
    pub unnamed: Option<Register>,
    pub linemode: Option<vim::Linemode>,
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
        let (dir_size_tx, dir_size_jobs) = mpsc::channel::<(PathBuf, Arc<AtomicBool>)>();
        let (dir_size_res_tx, dir_size_rx) = mpsc::channel::<(PathBuf, u64)>();
        std::thread::spawn(move || {
            while let Ok((path, cancel)) = dir_size_jobs.recv() {
                if cancel.load(Ordering::Relaxed) {
                    continue;
                }
                if let Some(size) = fs::dir_size(&path, &cancel) {
                    if dir_size_res_tx.send((path, size)).is_err() {
                        break;
                    }
                }
            }
        });
        let (image_tx, image_jobs) = mpsc::channel::<ImageJob>();
        let (image_res_tx, image_rx) = mpsc::channel::<ImageJobResult>();
        std::thread::spawn(move || {
            while let Ok(mut job) = image_jobs.recv() {
                // Debounce like nnnyaz's image_delay: while keys keep coming,
                // only preview where the cursor finally lands. This keeps
                // holding j/k responsive and skips decoding every image passed.
                let mut closed = false;
                loop {
                    match image_jobs.recv_timeout(Duration::from_millis(40)) {
                        Ok(newer) => job = newer,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            closed = true;
                            break;
                        }
                    }
                }
                if job.chafa {
                    let source = if job.video {
                        crate::yacache::ensure_video(&job.source).unwrap_or_else(|| job.source.clone())
                    } else {
                        job.source.clone()
                    };
                    let art = chafa_art(&source, job.cols, job.rows);
                    let result = ImageJobResult {
                        key: job.key,
                        source: job.source,
                        cols: job.cols,
                        rows: job.rows,
                        png: None,
                        sixel: None,
                        art: Some(art),
                        pdf: job.pdf,
                    };
                    if image_res_tx.send(result).is_err() || closed {
                        break;
                    }
                    continue;
                }
                // Sixel terminals only need pixels, so opaque fitted previews
                // are stored as JPEG. Encode the sixel here too, off the UI
                // thread, so showing a new image does not stall drawing.
                let sixel_mode = sixel::supported() && !kitty::supported();
                let png = crate::yacache::prepare_png(
                    &job.source,
                    job.video,
                    job.pdf,
                    job.seek,
                    job.max_w,
                    job.max_h,
                    sixel_mode,
                );
                let sixel = if sixel_mode {
                    png.as_ref()
                        .and_then(|path| image::open(path).ok())
                        .map(|img| sixel::encode(&img, kitty::cell_pixels().1))
                } else {
                    None
                };
                let result = ImageJobResult {
                    key: job.key,
                    source: job.source,
                    cols: job.cols,
                    rows: job.rows,
                    png,
                    sixel,
                    art: None,
                    pdf: job.pdf,
                };
                if image_res_tx.send(result).is_err() || closed {
                    break;
                }
            }
        });
        let mut app = Self {
            preview_open: cfg.default_open_file_preview,
            cfg,
            palette,
            border,
            vim: Vim::new(),
            hotkeys,
            panels,
            active: 0,
            selected: HashSet::new(),
            tabs: vec![None],
            active_tab: 0,
            tab_titles: vec![String::new()],
            video_seek: 0.0,
            last_dir_check: Instant::now(),
            chooser_file: None,
            cwd_file: None,
            print_last_dir: false,
            preview: Preview::none(),
            preview_path: None,
            preview_image_rect: None,
            graphics: kitty::Graphics::default(),
            sixel: sixel::SixelGraphics::default(),
            preview_offset: 0,
            preview_view_height: 0,
            preview_view_width: 0,
            image_art_key: None,
            image_tx,
            image_rx,
            meta_view_rows: 10,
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
            dir_size_tx,
            dir_size_rx,
            dir_size_cache: HashMap::new(),
            dir_size_pending: None,
            dir_size_cancel: None,
            modal: None,
            unnamed: None,
            linemode: None,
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
        self.poll_dir_sizes();
        self.auto_refresh();
        if self.jobs.is_empty() {
            self.job_cursor = 0;
        } else {
            self.job_cursor = self.job_cursor.min(self.jobs.len() - 1);
        }
        if let Some(modal) = self.modal.as_mut() {
            modal.tick();
        }
        self.poll_image_jobs();
        self.render_image_preview();
    }

    /// Reload panels whose directory changed on disk (once per second), like
    /// Yazi's auto refresh. Keeps the hovered name when it still exists.
    fn auto_refresh(&mut self) {
        if self.last_dir_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_dir_check = Instant::now();
        let hidden = self.show_hidden;
        let mut changed = false;
        for panel in &mut self.panels {
            let sig = std::fs::metadata(&panel.cwd).ok().and_then(|m| m.modified().ok());
            if sig != panel.dir_sig {
                let select = panel.current().map(|entry| entry.name.clone());
                panel.reload(hidden, select.as_deref());
                changed = true;
            }
        }
        if changed {
            self.preview_path = None;
            self.dir_size_cache.clear();
            self.meta_cache_path = None;
            self.refresh_preview();
        }
    }

    fn poll_dir_sizes(&mut self) {
        while let Ok((path, size)) = self.dir_size_rx.try_recv() {
            self.dir_size_cache.insert(path.clone(), size);
            if self.dir_size_pending.as_deref() == Some(path.as_path()) {
                self.dir_size_pending = None;
                self.dir_size_cancel = None;
            }
            if self.meta_cache_path.as_deref() == Some(path.as_path()) {
                self.meta_cache_path = None;
            }
        }
    }

    /// Return the cached recursive size of `path`, or request it from the
    /// background worker and return `None` while it is still being computed.
    pub fn cached_dir_size(&mut self, path: &Path) -> Option<u64> {
        if let Some(&size) = self.dir_size_cache.get(path) {
            return Some(size);
        }
        if self.dir_size_pending.as_deref() != Some(path) {
            if let Some(cancel) = self.dir_size_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.dir_size_pending = Some(path.to_path_buf());
            self.dir_size_cancel = Some(Arc::clone(&cancel));
            if self.dir_size_tx.send((path.to_path_buf(), cancel)).is_err() {
                self.dir_size_pending = None;
                self.dir_size_cancel = None;
            }
        }
        None
    }

    fn poll_image_jobs(&mut self) {
        while let Ok(result) = self.image_rx.try_recv() {
            if self.image_art_key.as_ref() != Some(&result.key) {
                continue;
            }
            let mut fallback_pdf = false;
            if let PreviewKind::Image { art, kitty, .. } = &mut self.preview.kind {
                if let Some(lines) = result.art {
                    *kitty = None;
                    *art = lines;
                } else if let Some(png) = result.png {
                    if let Some(data) = result.sixel {
                        self.sixel.preload(png.clone(), data);
                    }
                    *kitty = Some(png);
                    *art = Vec::new();
                } else {
                    *kitty = None;
                    if result.pdf {
                        fallback_pdf = true;
                    } else {
                        *art = chafa_art(&result.source, result.cols, result.rows);
                    }
                }
            }
            if fallback_pdf {
                let lines = pdf_text(&result.source, self.palette);
                self.preview = Preview {
                    kind: PreviewKind::Text(lines),
                };
                self.image_art_key = None;
            }
        }
    }

    fn graphics_wanted(&self) -> Option<(&Path, Rect)> {
        if self.preview_open
            && self.modal.is_none()
            && self.quit_confirm.is_none()
            && self.delete_confirm.is_none()
            && self.rename_confirm.is_none()
        {
            if let PreviewKind::Image {
                kitty: Some(png), ..
            } = &self.preview.kind
            {
                return self.preview_image_rect.map(|rect| (png.as_path(), rect));
            }
        }
        None
    }

    /// Clear a painted sixel before ratatui draws the next frame when the image
    /// is gone or changed, so new text is not overwritten by our erase.
    pub fn begin_graphics(&mut self) {
        if kitty::supported() || !sixel::supported() {
            return;
        }
        let wanted = self.graphics_wanted().map(|(path, rect)| (path.to_path_buf(), rect));
        let keep = match (self.sixel.drawn(), wanted) {
            (Some((drawn_path, drawn_rect)), Some((path, rect))) => {
                drawn_path == path.as_path() && drawn_rect == rect
            }
            _ => false,
        };
        if !keep {
            self.sixel.clear();
        }
    }

    /// Push or remove the terminal image for the current preview. Call after
    /// each frame draw, because the draw pass records the preview rectangle.
    pub fn sync_graphics(&mut self) {
        if kitty::supported() {
            let wanted = self
                .graphics_wanted()
                .map(|(png, rect)| (png.to_path_buf(), rect));
            match wanted {
                Some((png, rect)) => self.graphics.sync(Some((&png, rect))),
                None => self.graphics.sync(None),
            }
            return;
        }
        if sixel::supported() {
            let wanted = self
                .graphics_wanted()
                .map(|(png, rect)| (png.to_path_buf(), rect));
            match wanted {
                Some((png, rect)) => self.sixel.sync(Some((&png, rect))),
                None => self.sixel.sync(None),
            }
        }
    }

    /// Remove the terminal image before leaving the TUI or running a program.
    pub fn hide_graphics(&mut self) {
        self.graphics.hide();
        self.sixel.clear();
        self.preview_image_rect = None;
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
                    let failed = result.is_err();
                    if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                        job.finished = true;
                        job.failed = failed;
                        job.label = if failed {
                            "Failed".to_string()
                        } else {
                            match kind {
                                JobKind::Copy => "Copied",
                                JobKind::Move => "Moved",
                                JobKind::Trash => "Trashed",
                                JobKind::Delete => "Deleted",
                            }
                            .to_string()
                        };
                        if job.total == 0 {
                            job.total = 1;
                            job.done = 1;
                        } else {
                            job.done = job.total;
                        }
                    }
                    match result {
                        Ok(JobResult::Transferred(pairs)) => {
                            if pairs.is_empty() {
                                self.error("nothing to copy or move");
                            } else {
                                let count = pairs.len();
                                let op = if kind == JobKind::Copy {
                                    UndoOp::Copy(pairs)
                                } else {
                                    for (from, _) in &pairs {
                                        self.selected.remove(from);
                                    }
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
                                    self.selected.remove(path);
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
                                    self.selected.remove(path);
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
            finished: false,
            failed: false,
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
        let (source, video, pdf) = match &self.preview.kind {
            PreviewKind::Image {
                source: Some(source),
                video,
                pdf,
                ..
            } => (source.clone(), *video, *pdf),
            _ => return,
        };
        let key = (
            source.clone(),
            self.preview_view_width,
            self.preview_view_height,
            if video {
                (self.video_seek * 1000.0).round() as u64
            } else {
                0
            },
        );
        if self.image_art_key.as_ref() == Some(&key) {
            return;
        }
        let graphics = kitty::supported() || sixel::supported();
        if graphics || !pdf {
            self.image_art_key = Some(key.clone());
            if let PreviewKind::Image { art, kitty, .. } = &mut self.preview.kind {
                *art = Vec::new();
                *kitty = None;
            }
            let cols = self.preview_view_width.saturating_sub(1).max(1);
            let rows = self.preview_view_height.max(1);
            let (max_w, max_h) = if graphics {
                let (cw, ch) = kitty::cell_pixels();
                (cols as u32 * cw, rows as u32 * ch)
            } else {
                (0, 0)
            };
            let _ = self.image_tx.send(ImageJob {
                key,
                source,
                video,
                pdf,
                seek: self.video_seek,
                max_w,
                max_h,
                cols,
                rows,
                chafa: !graphics,
            });
            return;
        }
        let lines = pdf_text(&source, self.palette);
        self.image_art_key = Some(key);
        self.preview = Preview {
            kind: PreviewKind::Text(lines),
        };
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
            if key.code == KeyCode::Tab {
                self.apply(Action::OpenMeta);
                return;
            }
            if key.code == KeyCode::Esc {
                let cleared = if !self.selected.is_empty() {
                    self.selected.clear();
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
        if matches!(self.vim.mode, Mode::Normal | Mode::Visual)
            && !self.vim.pending()
            && self.tabs.len() > 1
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
        {
            if let KeyCode::Char(c @ '1'..='9') = key.code {
                let idx = c.to_digit(10).unwrap_or(0) as usize - 1;
                if idx < self.tabs.len() {
                    self.switch_tab(idx);
                    return;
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
                if override_builtin && !self.vim.pending() {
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
                                self.selected.clear();
                                action = Action::VisualExit;
                            } else {
                                self.vim.mode = Mode::Visual;
                                self.visual_anchor = Some(self.panel().cursor);
                                if let Some(entry) = self.panel().current().cloned() {
                                    self.selected.insert(entry.path);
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
            KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.focus_sidebar = false
            }
            KeyCode::Esc if !self.sidebar.filter.is_empty() => {
                self.sidebar.filter.clear();
                self.sidebar.reset_cursor();
            }
            KeyCode::Tab | KeyCode::Esc | KeyCode::Char('h') => self.focus_sidebar = false,
            KeyCode::Char('/') => self.sidebar.filter_input = true,
            KeyCode::Char('r') => self.start_sidebar_rename(),
            KeyCode::Char('P') => self.unpin_sidebar_selected(),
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
            KeyCode::Esc | KeyCode::Tab | KeyCode::Char('h') | KeyCode::Char('q') => {
                self.focus_meta = false
            }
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
            KeyCode::Esc | KeyCode::Tab | KeyCode::Char('h') | KeyCode::Char('q') => {
                self.focus_jobs = false
            }
            KeyCode::Enter => {
                if let Some(job) = self.jobs.get(self.job_cursor) {
                    self.info(format!("{} {}: {}", job.label, job.path, if job.total > 0 { format!("{}/{}", job.done, job.total) } else { "starting".to_string() }));
                }
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        if matches!(self.modal, Some(Modal::Meta(_))) {
            self.handle_meta_modal_key(key);
            return;
        }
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
                Some(Modal::Zoxide(_))
                | Some(Modal::Find(_))
                | Some(Modal::Rg(_))
                | Some(Modal::OpenWith(_))
                | Some(Modal::Cd(_)) => match custom {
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
            ModalOutcome::Launch(choice) => {
                let target = match self.modal.as_ref() {
                    Some(Modal::OpenWith(m)) => m.target.clone(),
                    _ => return,
                };
                self.modal = None;
                self.launch_program(&target, &choice);
            }
            ModalOutcome::SetDefault(choice) => {
                let target = match self.modal.as_ref() {
                    Some(Modal::OpenWith(m)) => m.target.clone(),
                    _ => return,
                };
                let ext = target
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if ext.is_empty() {
                    self.modal = None;
                    self.error("file has no extension");
                    return;
                }
                let command = choice.command_line();
                self.modal = None;
                match config::save_open_with(&ext, &command) {
                    Ok(()) => {
                        self.cfg.open_with.insert(ext.clone(), command);
                        self.image_art_key = None;
                        let mut msg = format!("default app for .{ext} is now {}", choice.name);
                        match set_system_default(&choice, &target) {
                            Ok(()) => msg.push_str(" (system default)"),
                            Err(err) => msg.push_str(&format!("; system default not changed: {err}")),
                        }
                        self.info(msg);
                    }
                    Err(err) => self.error(format!("cannot save default app: {err}")),
                }
            }
        }
    }

    /// Yazi-style file info spotter opened by Tab: j/k select a line, h/l
    /// swipe to the previous/next file, y copies the line, cc copies the value.
    fn handle_meta_modal_key(&mut self, key: KeyEvent) {
        let data = crate::ui::meta_lines(self);
        let len = data.len();
        let rows = self.meta_view_rows.max(1);
        let (mut cursor, mut c_pending) = match self.modal.as_ref() {
            Some(Modal::Meta(m)) => (m.cursor.min(len.saturating_sub(1)), m.c_pending),
            _ => return,
        };
        match key.code {
            KeyCode::Esc | KeyCode::Tab | KeyCode::Char('q') | KeyCode::Char('I') => {
                self.modal = None;
                return;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                cursor = (cursor + 1).min(len.saturating_sub(1));
                c_pending = false;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                cursor = cursor.saturating_sub(1);
                c_pending = false;
            }
            KeyCode::Char('g') | KeyCode::Home => {
                cursor = 0;
                c_pending = false;
            }
            KeyCode::Char('G') | KeyCode::End => {
                cursor = len.saturating_sub(1);
                c_pending = false;
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let Some(Modal::Meta(m)) = self.modal.as_mut() {
                    m.c_pending = false;
                }
                self.motion(Motion::Up, 1);
                return;
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if let Some(Modal::Meta(m)) = self.modal.as_mut() {
                    m.c_pending = false;
                }
                self.motion(Motion::Down, 1);
                return;
            }
            KeyCode::Char('y') => {
                c_pending = false;
                if let Some((label, value)) = data.get(cursor) {
                    let line = format!("{label}: {value}");
                    self.copy_text(line, "metadata line");
                }
            }
            KeyCode::Char('c') => {
                if c_pending {
                    c_pending = false;
                    if let Some((_, value)) = data.get(cursor) {
                        self.copy_text(value.clone(), "metadata value");
                    }
                } else {
                    c_pending = true;
                }
            }
            _ => c_pending = false,
        }
        if let Some(Modal::Meta(m)) = self.modal.as_mut() {
            m.cursor = cursor;
            m.c_pending = c_pending;
            if m.cursor < m.offset {
                m.offset = m.cursor;
            } else if m.cursor >= m.offset + rows {
                m.offset = m.cursor + 1 - rows;
            }
        }
    }

    fn open_entry(&mut self, entry: Entry) {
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
                        if !self.selected.remove(&entry.path) {
                            self.selected.insert(entry.path);
                        }
                    }
                } else if let Some(entry) = self.panel().current().cloned() {
                    self.open_entry(entry);
                }
            }
            Action::Open => {
                if let Some(entry) = self.panel().current().cloned() {
                    self.open_entry(entry);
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
                if !self.selected.remove(&path) {
                    self.selected.insert(path);
                }
                self.motion(if down { Motion::Down } else { Motion::Up }, 1);
            }
            Action::VisualStart => {
                self.visual_anchor = Some(self.panel().cursor);
                if let Some(entry) = self.panel().current().cloned() {
                    self.selected.insert(entry.path);
                }
            }
            Action::VisualExit => {
                self.visual_anchor = None;
                self.selected.clear();
            }
            Action::Trash(n, up) => {
                let paths = self.target_paths(n, up);
                self.visual_anchor = None;
                self.request_delete(paths, false);
            }
            Action::Yank(n, up) => {
                let paths = self.target_paths(n, up);
                self.yank_paths(&paths, false);
            }
            Action::Cut(n, up) => {
                let paths = self.target_paths(n, up);
                self.yank_paths(&paths, true);
            }
            Action::Paste => self.paste(),
            Action::ClearClipboard => self.clear_clipboard(),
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
            Action::Fd => {
                if !self.cfg.find_file_support {
                    self.error("find_file_support is disabled in config.toml");
                } else if self.modal.is_none() {
                    self.modal = Some(Modal::find(self.panel().cwd.clone(), self.show_hidden));
                }
            }
            Action::RgSearch => {
                if self.modal.is_none() {
                    self.modal = Some(Modal::rg(
                        self.panel().cwd.clone(),
                        self.show_hidden,
                        String::new(),
                    ));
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
                    if !self.selected.remove(&path) {
                        self.selected.insert(path);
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
            Action::GotoDownloads => {
                self.goto_checked(config::user_dir("XDG_DOWNLOAD_DIR", "Downloads"))
            }
            Action::GotoPictures => {
                self.goto_checked(config::user_dir("XDG_PICTURES_DIR", "Pictures"))
            }
            Action::GotoVideos => {
                self.goto_checked(config::user_dir("XDG_VIDEOS_DIR", "Videos"))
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
                let paths = self.target_paths(1, false);
                self.visual_anchor = None;
                if !paths.is_empty() {
                    self.request_delete(paths, true);
                }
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
            Action::CloseWindow => self.close_window(),
            Action::TabNew => self.new_tab(),
            Action::TabClose => self.close_tab(),
            Action::TabNext => self.next_tab(),
            Action::TabPrev => self.prev_tab(),
            Action::TabSwap(delta) => self.swap_tab(delta),
            Action::TabRename => {
                self.vim.start_input(Mode::Command, "tabrename ".to_string());
            }
            Action::NextPanel => self.next_panel(),
            Action::PrevPanel => self.prev_panel(),
            Action::SeekVideo(delta) => self.seek_video(delta as f64),
            Action::PlayVideo => self.play_video(),
            Action::Plugin(spec) => self.run_plugin(&spec),
            Action::ShellStart => {}
            Action::ShellCommit(cmd) => self.run_spf_prompt(&cmd),
            Action::ShellCancel => self.shell_result = None,
            Action::SortName(rev) => self.set_sort(fs::SortKey::Name, rev),
            Action::SortSize(rev) => self.set_sort(fs::SortKey::Size, rev),
            Action::SortTime(rev) => self.set_sort(fs::SortKey::Time, rev),
            Action::SortExt(rev) => self.set_sort(fs::SortKey::Ext, rev),
            Action::SortNatural(rev) => self.set_sort(fs::SortKey::Natural, rev),
            Action::FocusSidebar => {
                self.focus_sidebar = !self.focus_sidebar;
                if self.focus_sidebar {
                    self.focus_jobs = false;
                    self.focus_meta = false;
                }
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
                } else {
                    self.focus_jobs = !self.focus_jobs;
                    if self.focus_jobs {
                        self.focus_meta = false;
                        self.focus_sidebar = false;
                    }
                    self.job_cursor = 0;
                }
            }
            Action::DirPicker => {
                if self.modal.is_none() {
                    self.modal = Some(Modal::cd(self.panel().cwd.clone()));
                }
            }
            Action::SetLinemode(mode) => {
                self.linemode = Some(mode);
                self.info(format!("linemode: {}", mode.label()));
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
            Action::OpenWith => {
                if self.modal.is_none() {
                    if let Some(entry) = self.panel().current().cloned() {
                        self.modal = Some(Modal::open_with(entry.path, &self.cfg.open_with));
                    } else {
                        self.error("no file selected");
                    }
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
            Motion::PageUp => cursor.saturating_sub(page * n),
            Motion::PageDown => (cursor + page * n).min(len - 1),
        };
        self.set_cursor(target);
        if self.vim.mode == Mode::Visual {
            if let Some(anchor) = self.visual_anchor {
                let cur = self.panel().cursor;
                let (lo, hi) = if anchor <= cur { (anchor, cur) } else { (cur, anchor) };
                let current_dir: Vec<PathBuf> = self
                    .panel()
                    .entries
                    .iter()
                    .map(|entry| entry.path.clone())
                    .collect();
                for path in &current_dir {
                    self.selected.remove(path);
                }
                for i in lo..=hi {
                    if let Some(entry) = self.panel().entries.get(i) {
                        self.selected.insert(entry.path.clone());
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
        self.dir_size_cache.clear();
        self.meta_cache_path = None;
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
        panel.filter.clear();
        self.visual_anchor = None;
        self.search_query = None;
        self.search_origin = None;
        if self.vim.mode == Mode::Visual {
            self.vim.mode = Mode::Normal;
        }
        self.reload_panel(select);
    }

    /// Paths an operation applies to: the visual range, the counted range, the
    /// selection (which can span directories), or the hovered file.
    fn target_paths(&self, n: u32, up: bool) -> Vec<PathBuf> {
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
            return (lo..=hi)
                .filter_map(|i| self.panel().entries.get(i).map(|e| e.path.clone()))
                .collect();
        }
        if n > 1 {
            let count = (n - 1) as usize;
            let (lo, hi) = if up {
                (cursor.saturating_sub(count), cursor)
            } else {
                (cursor, (cursor + count).min(len - 1))
            };
            return (lo..=hi)
                .filter_map(|i| self.panel().entries.get(i).map(|e| e.path.clone()))
                .collect();
        }
        if !self.selected.is_empty() {
            let mut paths: Vec<PathBuf> = self
                .selected
                .iter()
                .filter(|path| path.exists())
                .cloned()
                .collect();
            paths.sort();
            if !paths.is_empty() {
                return paths;
            }
        }
        self.panel()
            .current()
            .map(|e| e.path.clone())
            .into_iter()
            .collect()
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
        let all = paths.iter().all(|path| self.selected.contains(path));
        if all {
            for path in &paths {
                self.selected.remove(path);
            }
            if self.selected.is_empty() {
                self.info("selection cleared");
            } else {
                self.info(format!("selection: {} item(s)", self.selected.len()));
            }
        } else {
            let count = paths.len();
            self.selected.extend(paths);
            self.info(format!("selected {} item(s)", count));
        }
    }

    fn yank_paths(&mut self, paths: &[PathBuf], cut: bool) {
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        let text = paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let copied = clipboard::copy(&text);
        self.unnamed = Some(Register { paths: paths.to_vec(), cut });
        match copied {
            Ok(()) => self.info(format!(
                "{} {} item(s); copied to the clipboard",
                if cut { "cut" } else { "yanked" },
                count
            )),
            Err(e) => self.error(format!(
                "{} {} item(s); system clipboard failed: {e}",
                if cut { "cut" } else { "yanked" },
                count
            )),
        }
        if cut {
            self.selected.clear();
        }
        self.visual_anchor = None;
    }

    fn clear_clipboard(&mut self) {
        let had_content = self.unnamed.is_some();
        self.unnamed = None;
        match clipboard::clear() {
            Ok(()) => self.info(if had_content {
                "clipboard cleared"
            } else {
                "clipboard cleared (it was already empty)"
            }),
            Err(e) => self.error(format!("clipboard cleared locally; system clipboard: {e}")),
        }
    }

    fn paste(&mut self) {
        let Some(reg) = self.unnamed.clone() else {
            self.error("clipboard is empty");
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
            let paths = self.target_paths(1, false);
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

    /// Ctrl+C: close the current panel first (if there are extra panels),
    /// then close the current tab, and quit once only one tab is left.
    fn close_window(&mut self) {
        if self.panels.len() > 1 {
            self.close_panel();
        } else {
            self.close_tab();
        }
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
        self.video_seek = 0.0;
        self.refresh_preview();
    }

    fn after_tab_switch(&mut self) {
        self.focus_sidebar = false;
        self.focus_jobs = false;
        self.focus_meta = false;
        self.visual_anchor = None;
        self.search_query = None;
        self.search_origin = None;
        self.preview_path = None;
        self.preview_offset = 0;
        self.image_art_key = None;
        self.video_seek = 0.0;
        if self.vim.mode == Mode::Visual {
            self.vim.mode = Mode::Normal;
        }
        self.vim.clear_pending();
        self.refresh_preview();
    }

    fn stash_current_tab(&mut self) {
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = Some(TabStash {
                panels: std::mem::take(&mut self.panels),
                active: self.active,
                selected: std::mem::take(&mut self.selected),
            });
        }
    }

    /// Open a new tab (Yazi `t t`) in the current directory.
    fn new_tab(&mut self) {
        if self.tabs.len() >= 9 {
            self.error("maximum number of tabs is 9");
            return;
        }
        let cwd = self.panel().cwd.clone();
        let mut panel = Panel::new(cwd, self.show_hidden);
        panel.sort = self.panel().sort;
        panel.reverse = self.panel().reverse;
        panel.case_sensitive = self.cfg.case_sensitive_sort;
        panel.reload(self.show_hidden, None);
        self.stash_current_tab();
        self.panels = vec![panel];
        self.active = 0;
        self.selected = HashSet::new();
        self.tabs.push(None);
        self.tab_titles.push(String::new());
        self.active_tab = self.tabs.len() - 1;
        if self.vim.mode == Mode::Visual {
            self.vim.mode = Mode::Normal;
        }
        self.after_tab_switch();
        self.info(format!("tab {} of {}: {}", self.active_tab + 1, self.tabs.len(), self.panel().cwd.display()));
    }

    fn switch_tab(&mut self, idx: usize) {
        if idx == self.active_tab || idx >= self.tabs.len() {
            return;
        }
        self.stash_current_tab();
        let Some(state) = self.tabs[idx].take() else {
            // Restore the tab we just stashed if the target has no state.
            if let Some(current) = self.tabs[self.active_tab].take() {
                self.panels = current.panels;
                self.active = current.active;
                self.selected = current.selected;
            }
            return;
        };
        self.panels = state.panels;
        self.active = state.active;
        self.selected = state.selected;
        self.active_tab = idx;
        if self.vim.mode == Mode::Visual {
            self.vim.mode = Mode::Normal;
        }
        self.after_tab_switch();
        self.info(format!("tab {} of {}", idx + 1, self.tabs.len()));
    }

    fn close_tab(&mut self) {
        if self.tabs.len() <= 1 {
            self.request_quit(false);
            return;
        }
        self.tabs.remove(self.active_tab);
        if self.active_tab < self.tab_titles.len() {
            self.tab_titles.remove(self.active_tab);
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if let Some(state) = self.tabs[self.active_tab].take() {
            self.panels = state.panels;
            self.active = state.active;
            self.selected = state.selected;
        } else {
            let cwd = self.panel().cwd.clone();
            self.panels = vec![Panel::new(cwd, self.show_hidden)];
            self.active = 0;
            self.selected = HashSet::new();
        }
        if self.vim.mode == Mode::Visual {
            self.vim.mode = Mode::Normal;
        }
        self.after_tab_switch();
        self.info(format!("tab {} of {}", self.active_tab + 1, self.tabs.len()));
    }

    fn next_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let next = (self.active_tab + 1) % self.tabs.len();
        self.switch_tab(next);
    }

    fn prev_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let prev = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
        self.switch_tab(prev);
    }

    fn swap_tab(&mut self, delta: i32) {
        let len = self.tabs.len();
        if len <= 1 {
            return;
        }
        let other = ((self.active_tab as i32 + delta).rem_euclid(len as i32)) as usize;
        if other == self.active_tab {
            return;
        }
        self.stash_current_tab();
        self.tabs.swap(self.active_tab, other);
        if self.tab_titles.len() == len {
            self.tab_titles.swap(self.active_tab, other);
        }
        if let Some(state) = self.tabs[other].take() {
            self.panels = state.panels;
            self.active = state.active;
            self.selected = state.selected;
        }
        self.active_tab = other;
        self.after_tab_switch();
        self.info(format!("tab swapped to position {}", other + 1));
    }

    fn seek_video(&mut self, delta: f64) {
        let is_video = matches!(
            &self.preview.kind,
            PreviewKind::Image { video: true, .. }
        );
        if !is_video {
            self.info("no video preview");
            return;
        }
        self.video_seek = (self.video_seek + delta).max(0.0);
        self.image_art_key = None;
        self.info(format!("video preview at {}s", self.video_seek as u64));
    }

    fn play_video(&mut self) {
        let Some(entry) = self.panel().current().cloned() else {
            return;
        };
        let ext = entry
            .path
            .extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !is_video_ext(&ext) {
            self.info("not a video");
            return;
        }
        if command_exists("mpv") {
            match Command::new("mpv")
                .arg(&entry.path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(_) => {
                    self.info(format!("playing {}", entry.name));
                    return;
                }
                Err(err) => {
                    self.error(format!("mpv failed: {err}"));
                    return;
                }
            }
        }
        self.open_external(&entry.path);
    }

    fn run_plugin(&mut self, spec: &str) {
        let spec = spec.trim();
        if spec.is_empty() {
            let names = plugin::list_plugins();
            if names.is_empty() {
                self.info("no plugins found");
            } else {
                self.info(format!("plugins: {}", names.join(", ")));
            }
            return;
        }
        let mut parts = spec.split_whitespace();
        let name = parts.next().unwrap_or("");
        let args = parts.collect::<Vec<_>>().join(" ");
        let ctx = plugin::PluginContext {
            cwd: self.panel().cwd.clone(),
            hovered: self
                .panel()
                .current()
                .map(|entry| (entry.path.clone(), entry.is_dir)),
            selected: self.selected.iter().cloned().collect(),
        };
        match plugin::run(name, &args, &ctx) {
            Ok(commands) => {
                for command in commands {
                    self.apply_plugin_command(command);
                }
            }
            Err(err) => self.error(format!("plugin: {err}")),
        }
    }

    fn apply_plugin_command(&mut self, command: plugin::PluginCommand) {
        use plugin::PluginCommand as Cmd;
        match command {
            Cmd::Notify { text, error } => {
                if error {
                    self.error(text);
                } else {
                    self.info(text);
                }
            }
            Cmd::Cd(path) => {
                if path.is_dir() {
                    self.goto_path(path, None);
                } else {
                    self.error(format!("{} is not a directory", path.display()));
                }
            }
            Cmd::Open(path) => self.open_external(&path),
            Cmd::Reveal(path) => self.reveal_path(&path),
            Cmd::Quit => self.request_quit(false),
            Cmd::Refresh => {
                self.reload_panel(None);
                self.info("refreshed");
            }
            Cmd::TabNew => self.new_tab(),
            Cmd::TabSwitch(i) => {
                if i >= 0 {
                    let idx = i as usize;
                    if idx < self.tabs.len() {
                        self.switch_tab(idx);
                    }
                }
            }
            Cmd::Shell(cmd) => self.run_shell(&cmd),
            Cmd::Select(paths) => {
                self.selected = paths.into_iter().filter(|p| p.exists()).collect();
                self.info(format!("selected {} item(s)", self.selected.len()));
            }
            Cmd::ClearSelection => {
                self.selected.clear();
                self.info("selection cleared");
            }
        }
    }

    fn reveal_path(&mut self, path: &Path) {
        if path.is_dir() {
            self.goto_path(path.to_path_buf(), None);
            return;
        }
        let parent = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.panel().cwd.clone());
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        self.goto_path(parent, Some(&name));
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
        if !self.selected.is_empty() {
            let mut paths: Vec<PathBuf> = self
                .selected
                .iter()
                .filter(|path| path.exists())
                .cloned()
                .collect();
            paths.sort();
            paths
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

    fn unpin_path(&mut self, path: &Path) {
        let mut pins = config::load_pinned_dirs();
        if let Some(pos) = pins.iter().position(|dir| dir.path == path) {
            pins.remove(pos);
            config::save_pinned_dirs(&pins);
            self.rebuild_sidebar();
            self.info(format!("unpinned {}", path.display()));
        } else {
            self.info(format!("{} is not pinned", path.display()));
        }
    }

    fn unpin_sidebar_selected(&mut self) {
        if let Some(path) = self.sidebar.selected_path().cloned() {
            self.unpin_path(&path);
        }
    }

    fn unpin_current(&mut self) {
        let cwd = self.panel().cwd.clone();
        self.unpin_path(&cwd);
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
        if !self.jobs.iter().any(|job| !job.finished) {
            self.finish_quit(cd);
        } else {
            self.quit_confirm = Some(cd);
        }
    }

    fn finish_quit(&mut self, cd: bool) {
        if cd || self.cfg.cd_on_quit {
            self.write_last_dir();
            if let Some(path) = &self.cwd_file {
                let cwd = self.panel().cwd.clone();
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(path, cwd.display().to_string());
            }
        } else {
            // Plain `q` must not leave an old `cd` command for the shell wrapper.
            let _ = std::fs::remove_file(config::last_dir_file());
            if let Some(path) = &self.cwd_file {
                let _ = std::fs::remove_file(path);
            }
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
            "unpin" => self.unpin_current(),
            "clip" | "clipboard" | "clear" | "clearclipboard" | "clear-clipboard" => {
                self.clear_clipboard();
            }
            "new" | "newpanel" => self.new_panel(),
            "close" | "closepanel" => self.close_panel(),
            "next" => self.next_panel(),
            "prev" => self.prev_panel(),
            "tabnew" | "tabcreate" => self.new_tab(),
            "tabclose" => self.close_tab(),
            "tabnext" => self.next_tab(),
            "tabprev" => self.prev_tab(),
            "tabrename" | "tabname" => {
                let name = rest.trim();
                if name.is_empty() {
                    self.error("usage: :tabrename <name>");
                } else if self.active_tab < self.tab_titles.len() {
                    self.tab_titles[self.active_tab] = name.to_string();
                    self.info(format!("tab renamed to {name}"));
                }
            }
            "plugin" | "plugins" => self.run_plugin(&rest),
            "rg" | "grep" => {
                if self.modal.is_none() {
                    self.modal = Some(Modal::rg(
                        self.panel().cwd.clone(),
                        self.show_hidden,
                        rest.trim().to_string(),
                    ));
                }
            }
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
                self.info("hjkl move · gg/G · ctrl+d/u page · ctrl+o/i history · v visual · space select · enter/o open · y/x/p clipboard (y copies at once) · X clear clipboard · a new · r rename · e edit · u undo · ctrl+r redo · J/K scroll · f preview · o open · I/ctrl+m metadata · shift+O open with · / search · : command · s fd · z zoxide · Z fzf · gh home · gc config · gd downloads · gp pictures · gv videos · gt trash · gT /tmp · gr / · g<space> cd · m linemode · , sort · cc copy · P pin/unpin · D delete · ctrl+a zip · ctrl+e unzip · ctrl+n/w panels · tt new tab · 1-9/[ ] tabs · {{}} swap tab · ctrl+c close panel/tab · shift+left/right seek video · ! play video · :plugin lua · ctrl+s sidebar · ctrl+p processes · > SPF prompt · :!cmd shell · ? help");
            }
            _ => {
                // Superfile's command line executes shell commands. Preserve our
                // vim-style internal commands above, but fall back to shell.
                self.run_shell(cmd);
            }
        }
    }

    /// Editor used when Enter opens a text file: config `editor`, then
    /// `$VISUAL`, then `$EDITOR`, then the first installed editor.
    fn open_editor_command(&self) -> Option<Vec<String>> {
        let mut editor = self.cfg.editor.trim().to_string();
        if editor.is_empty() {
            editor = std::env::var("VISUAL").unwrap_or_default();
        }
        if editor.trim().is_empty() {
            editor = std::env::var("EDITOR").unwrap_or_default();
        }
        if editor.trim().is_empty() {
            for name in ["nvim", "vim", "vi", "nano"] {
                if command_exists(name) {
                    editor = name.to_string();
                    break;
                }
            }
        }
        let words: Vec<String> = editor.split_whitespace().map(str::to_string).collect();
        (!words.is_empty()).then_some(words)
    }

    fn open_external(&mut self, path: &Path) {
        let ext = path
            .extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let configured = self
            .cfg
            .open_with
            .get(&ext)
            .cloned()
            .and_then(|cmd| crate::modal::command_parts(&cmd, path));
        if let Some((program, args)) = configured {
            if crate::modal::is_terminal_program(&program) {
                let cwd = self.panel().cwd.clone();
                self.pending_launch = Some(ExternalLaunch {
                    program: program.clone(),
                    args,
                    cwd: Some(cwd),
                    capture: false,
                    fzf_select: false,
                });
                self.info(format!("opening {} with {program}", path.display()));
            } else {
                let result = std::process::Command::new(&program)
                    .args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                match result {
                    Ok(_) => self.info(format!("opened {} with {program}", path.display())),
                    Err(e) => {
                        self.error(format!("cannot open {} with {program}: {e}", path.display()))
                    }
                }
            }
            return;
        }

        // Osu! archives are zip or opaque binary files, so xdg-open sends them
        // to an archive tool. Use the osu! handler like Yazi does.
        if is_osu_archive_ext(&ext) && command_exists("osu-import") {
            let result = std::process::Command::new("osu-import")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match result {
                Ok(_) => self.info(format!("opened {} with osu!", path.display())),
                Err(e) => self.error(format!("cannot open {} with osu!: {e}", path.display())),
            }
            return;
        }

        // Text files open in the editor inside the current terminal, like Yazi,
        // instead of asking xdg-open to start a new terminal window.
        if is_text_file(path) {
            if let Some(mut words) = self.open_editor_command() {
                let program = words.remove(0);
                let mut args = words;
                args.push(path.display().to_string());
                let cwd = self.panel().cwd.clone();
                self.pending_launch = Some(ExternalLaunch {
                    program: program.clone(),
                    args,
                    cwd: Some(cwd),
                    capture: false,
                    fzf_select: false,
                });
                self.info(format!("opening {} with {program}", path.display()));
                return;
            }
        }

        let result = std::process::Command::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match result {
            Ok(_) => self.info(format!("opened {} with xdg-open", path.display())),
            Err(e) => self.error(format!("cannot open {}: {e}", path.display())),
        }
    }

    /// Open a target with a program chosen from the Shift+O menu.
    fn launch_program(&mut self, target: &Path, choice: &crate::modal::ProgramChoice) {
        let args = choice.args_for(target);
        if choice.terminal {
            self.pending_launch = Some(ExternalLaunch {
                program: choice.program.clone(),
                args,
                cwd: Some(self.panel().cwd.clone()),
                capture: false,
                fzf_select: false,
            });
            self.info(format!("running {} with {}", target.display(), choice.name));
        } else {
            let result = Command::new(&choice.program)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match result {
                Ok(_) => self.info(format!("opened {} with {}", target.display(), choice.name)),
                Err(e) => self.error(format!(
                    "cannot open {} with {}: {e}",
                    target.display(),
                    choice.name
                )),
            }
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
        self.video_seek = 0.0;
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
        let size = fs::human_size_with(entry.size, self.cfg.file_size_use_si);
        let image_exts = [
            "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tiff", "tif", "svg", "avif",
            "heic", "jxl",
        ];
        if image_exts.contains(&ext.as_str()) && self.cfg.show_image_preview {
            self.preview = Preview {
                kind: PreviewKind::Image {
                    info: format!("{} image\n{}", ext.to_uppercase(), size),
                    art: Vec::new(),
                    source: Some(entry.path.clone()),
                    kitty: None,
                    video: false,
                    pdf: false,
                },
            };
            return;
        }

        if ext == "pdf" {
            if self.cfg.show_image_preview && (kitty::supported() || sixel::supported()) {
                self.preview = Preview {
                    kind: PreviewKind::Image {
                        info: format!("PDF\n{}\n{}\nfirst page", size, entry.name),
                        art: Vec::new(),
                        source: Some(entry.path.clone()),
                        kitty: None,
                        video: false,
                        pdf: true,
                    },
                };
            } else {
                self.preview = Preview {
                    kind: PreviewKind::Text(pdf_text(&entry.path, self.palette)),
                };
            }
            return;
        }

        if is_archive_file(&entry.path) {
            if let Some(listing) = archive_listing(&entry.path, self.palette) {
                self.preview = Preview {
                    kind: PreviewKind::Text(listing),
                };
                return;
            }
        }

        if is_video_ext(&ext) && self.cfg.show_image_preview {
            let info = format!("{} video\n{}\n{}", ext.to_uppercase(), size, entry.name);
            self.preview = Preview {
                kind: PreviewKind::Image {
                    info,
                    art: Vec::new(),
                    source: Some(entry.path.clone()),
                    kitty: None,
                    video: true,
                    pdf: false,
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
        if c == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    let mut seq = String::new();
                    let mut final_ch = None;
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            final_ch = Some(c);
                            break;
                        }
                        seq.push(c);
                    }
                    if final_ch == Some('m') {
                        if !text.is_empty() {
                            spans.push(Span::styled(std::mem::take(&mut text), style));
                        }
                        apply_sgr(&seq, &mut style);
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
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
            40..=47 => {
                *style = style.bg(basic_color(code - 40));
            }
            49 => *style = style.bg(Color::Reset),
            90..=97 => {
                *style = style.fg(bright_color(code - 90));
            }
            38 | 48 => {
                let is_bg = code == 48;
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
                if let Some(color) = color {
                    *style = if is_bg {
                        style.bg(color)
                    } else {
                        style.fg(color)
                    };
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

fn is_video_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "flv" | "wmv" | "m4v" | "mpg" | "mpeg" | "3gp"
            | "ogv" | "ts" | "mts"
    )
}

fn is_archive_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    const TAR_SUFFIXES: &[&str] = &[
        ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst",
        ".tzst", ".tar.lz4",
    ];
    if TAR_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)) {
        return true;
    }
    matches!(
        path.extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default()
            .as_str(),
        "zip" | "7z" | "rar" | "gz" | "bz2" | "xz" | "zst" | "lz4" | "jar" | "apk" | "epub"
            | "docx" | "xlsx" | "odt" | "deb" | "rpm" | "iso"
    )
}

/// Run a file-listing command for an archive and return its lines.
fn archive_listing(path: &Path, pal: Palette) -> Option<Vec<Line<'static>>> {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut cmd = if name.ends_with(".tar")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tgz")
        || name.ends_with(".tar.bz2")
        || name.ends_with(".tbz2")
        || name.ends_with(".tar.xz")
        || name.ends_with(".txz")
        || name.ends_with(".tar.zst")
        || name.ends_with(".tzst")
        || name.ends_with(".tar.lz4")
    {
        let mut c = Command::new("tar");
        c.arg("-tf").arg(path);
        c
    } else {
        match ext.as_str() {
            "zip" | "jar" | "apk" | "epub" | "docx" | "xlsx" | "odt" => {
                let mut c = Command::new("unzip");
                c.arg("-l").arg(path);
                c
            }
            "7z" => {
                let mut c = Command::new("7z");
                c.args(["l", "-ba"]).arg(path);
                c
            }
            "rar" => {
                let mut c = Command::new("unrar");
                c.args(["lb"]).arg(path);
                c
            }
            "gz" | "bz2" | "xz" | "zst" | "lz4" => {
                let mut c = Command::new("tar");
                c.args(["-tf"]).arg(path);
                c
            }
            "deb" | "rpm" | "iso" => {
                let mut c = Command::new("7z");
                c.args(["l", "-ba"]).arg(path);
                c
            }
            _ => return None,
        }
    };
    let out = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() && out.stdout.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines: Vec<Line<'static>> = text
        .lines()
        .take(4000)
        .map(|line| {
            Line::from(Span::styled(
                line.to_string(),
                Style::default().fg(pal.panel_fg),
            ))
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "(empty archive)".to_string(),
            Style::default().fg(pal.footer_fg),
        )));
    }
    Some(lines)
}

/// Text preview for a PDF, using pdftotext when available.
fn pdf_text(path: &Path, pal: Palette) -> Vec<Line<'static>> {
    let out = Command::new("pdftotext")
        .args(["-layout", "-nopgbrk"])
        .arg(path)
        .arg("-")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Ok(out) = out {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            lines = text
                .lines()
                .take(4000)
                .map(|line| {
                    Line::from(Span::styled(
                        line.to_string(),
                        Style::default().fg(pal.panel_fg),
                    ))
                })
                .collect();
        }
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "PDF document (pdftotext not available or no text)".to_string(),
            Style::default().fg(pal.footer_fg),
        )));
    }
    lines
}

fn chafa_art(path: &Path, width: usize, height: usize) -> Vec<Line<'static>> {
    if width < 4 || height < 2 {
        return Vec::new();
    }
    let size = format!("{width}x{height}");
    let output = std::process::Command::new("chafa")
        .args([
            "-f",
            "symbols",
            "--symbols",
            "block",
            "-c",
            "full",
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
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .take(height)
        .map(|line| parse_ansi_line(line.trim_end()))
        .collect()
}

fn read_head(path: &Path, limit: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    f.by_ref().take(limit).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Osu! files that the osu! handler imports: beatmap archives, skins and
/// replays.
fn is_osu_archive_ext(ext: &str) -> bool {
    matches!(ext, "osz" | "osz2" | "osk" | "osr")
}

/// True when a file looks like text: not a known binary type, and the first
/// bytes are UTF-8 without NUL.
fn is_text_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    const NON_TEXT: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tiff", "tif", "svg", "avif", "heic",
        "jxl", "pdf", "ps", "eps", "zip", "7z", "rar", "gz", "bz2", "xz", "zst", "lz4", "tar",
        "jar", "apk", "epub", "iso", "deb", "rpm", "mp3", "flac", "ogg", "wav", "m4a", "opus",
        "aac", "wma", "ttf", "otf", "woff", "woff2", "so", "o", "a", "lib", "dll", "exe", "bin",
        "class", "wasm", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp",
        "sqlite", "db",
    ];
    if NON_TEXT.contains(&ext.as_str()) || is_video_ext(&ext) || is_archive_file(path) {
        return false;
    }
    if std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(true) {
        return false;
    }
    match read_head(path, 8192) {
        Some(bytes) => !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok(),
        None => false,
    }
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
        // Built-in keys win over legacy Superfile defaults that use the same key:
        // space toggles selection (not confirm), o opens (not the sort menu),
        // and ctrl+d/u page instead of focusing metadata.
        (Action::ToggleSelect, Action::Enter) => false,
        (Action::Open, Action::OpenSort) => false,
        (Action::Move(Motion::PageUp | Motion::PageDown, _), Action::FocusMetadata) => false,
        // Ctrl+C always closes a window; legacy Superfile hotkeys bind it to
        // copy_items/cancel_typing, which must not turn it into a no-op.
        (Action::CloseWindow, Action::CancelTyping | Action::Yank(..)) => false,
        // User-configured Superfile panel/focus/toggle/menu commands should beat
        // colliding vim scroll/search bindings (e.g. ctrl+f footer, n new panel
        // in vim-style superfile configs).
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
            | Action::OpenWith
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
            | Action::RgSearch
            | Action::Quit
            | Action::QuitCd
            | Action::Refresh
            | Action::HistoryBack
            | Action::HistoryForward
            | Action::VisualStart
            | Action::ConfirmTyping
            | Action::CancelTyping
            | Action::TabNew
            | Action::TabClose
            | Action::CloseWindow
            | Action::TabNext
            | Action::TabPrev
            | Action::TabRename
            | Action::PlayVideo,
        ) => true,
        _ => false,
    }
}

/// Set the desktop-wide default app for the target's MIME type with xdg-mime.
fn set_system_default(choice: &crate::modal::ProgramChoice, target: &Path) -> Result<(), String> {
    let Some(desktop_id) = &choice.desktop_id else {
        return Err("the chosen program is not a desktop application".to_string());
    };
    let out = Command::new("xdg-mime")
        .args(["query", "filetype"])
        .arg(target)
        .output()
        .map_err(|e| e.to_string())?;
    let mime = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || mime.is_empty() {
        return Err("could not detect the file type".to_string());
    }
    let status = Command::new("xdg-mime")
        .args(["default", desktop_id, &mime])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdg-mime default {desktop_id} {mime} failed"))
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
        assert!(!hotkey_override(
            &Action::ToggleSelect,
            &Action::Enter,
            false
        ));
        assert!(!hotkey_override(&Action::Open, &Action::OpenSort, false));
        assert!(!hotkey_override(
            &Action::Move(Motion::PageDown, 1),
            &Action::FocusMetadata,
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

