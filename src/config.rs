use ratatui::style::Color;
use ratatui::symbols::border::Set as BorderSet;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Resolve a well-known XDG user directory such as `XDG_DESKTOP_DIR` from
/// `~/.config/user-dirs.dirs`, falling back to `$HOME/<fallback>`.
pub fn user_dir(key: &str, fallback: &str) -> PathBuf {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    if let Ok(text) = std::fs::read_to_string(config_home.join("user-dirs.dirs")) {
        if let Some(path) = parse_user_dir(&text, key) {
            return path;
        }
    }
    home_dir().join(fallback)
}

fn parse_user_dir(text: &str, key: &str) -> Option<PathBuf> {
    let home = home_dir();
    let home_text = home.to_string_lossy();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let value = value.strip_prefix('"').unwrap_or(value);
        let value = value.strip_suffix('"').unwrap_or(value);
        if value.is_empty() {
            continue;
        }
        let expanded = value.replace("$HOME", &home_text);
        if expanded.is_empty() {
            continue;
        }
        return Some(PathBuf::from(expanded));
    }
    None
}

pub fn xdg_data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"))
}

pub fn data_dir() -> PathBuf {
    xdg_data_home().join("superfile")
}

pub fn trash_dir() -> PathBuf {
    xdg_data_home().join("Trash").join("files")
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/state"))
        .join("superfile")
}

pub fn last_dir_file() -> PathBuf {
    state_dir().join("lastdir")
}

pub fn read_bool_file(path: &std::path::Path, fallback: bool) -> bool {
    match std::fs::read_to_string(path).ok().as_deref() {
        Some("true") => true,
        Some("false") => false,
        _ => fallback,
    }
}

pub fn write_bool_file(path: &std::path::Path, value: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, if value { "true" } else { "false" })
}

pub fn pinned_file() -> PathBuf {
    data_dir().join("pinned.json")
}

/// One entry of Superfile's `pinned.json`. The name can be customised from
/// the sidebar, so it is kept separately from the path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedDir {
    pub path: PathBuf,
    pub name: Option<String>,
}

impl PinnedDir {
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                self.path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| self.path.display().to_string())
            })
    }
}

pub fn load_pinned_dirs() -> Vec<PinnedDir> {
    let Ok(text) = std::fs::read_to_string(pinned_file()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some((value, consumed)) = json_field(rest, "Location") {
        rest = &rest[consumed..];
        let boundary = rest.find("\"Location\"").unwrap_or(rest.len());
        let name = json_field(&rest[..boundary], "Name").map(|(value, _)| value);
        rest = &rest[boundary..];
        let path = PathBuf::from(value);
        if path.is_dir() {
            out.push(PinnedDir { path, name });
        }
    }
    out
}

pub fn save_pinned_dirs(dirs: &[PinnedDir]) {
    let mut text = String::from("[");
    for (i, dir) in dirs.iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        let location = json_escape(&dir.path.display().to_string());
        let name = json_escape(&dir.display_name());
        text.push_str(&format!(
            "{{\"Location\":\"{location}\",\"Name\":\"{name}\"}}"
        ));
    }
    text.push(']');
    let file = pinned_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, text);
}

/// Read the next `"<key>" : "<value>"` pair. Returns the unescaped value and
/// the byte offset just past the closing quote, so callers can keep scanning.
fn json_field(text: &str, key: &str) -> Option<(String, usize)> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)?;
    let mut rest = &text[start + needle.len()..];
    let colon = rest.find(':')?;
    rest = &rest[colon + 1..];
    let quote = rest.find('"')?;
    rest = &rest[quote + 1..];
    let offset = text.len() - rest.len();
    let mut value = String::new();
    let mut chars = rest.char_indices();
    let mut end = rest.len();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => {
                end = i + 1;
                break;
            }
            '\\' => {
                if let Some((_, next)) = chars.next() {
                    value.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                }
            }
            _ => value.push(c),
        }
    }
    Some((value, offset + end))
}

fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

pub fn toggle_footer_file() -> PathBuf {
    data_dir().join("toggleFooter")
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
        .join("superfile")
}

/// A subset of superfile's config.toml. Unknown keys are ignored.
#[derive(Debug, Clone)]
pub struct Config {
    pub theme: String,
    pub sidebar_width: u16,
    pub editor: String,
    pub dir_editor: String,
    pub auto_check_update: bool,
    pub cd_on_quit: bool,
    pub shell_close_on_success: bool,
    pub debug: bool,
    pub ignore_missing_fields: bool,
    pub code_previewer: String,
    pub zoxide_support: bool,
    pub find_file_support: bool,
    pub show_image_preview: bool,
    pub default_directory: String,
    pub file_size_use_si: bool,
    pub default_sort_type: u8,
    pub sort_order_reversed: bool,
    pub case_sensitive_sort: bool,
    pub page_scroll_size: usize,
    pub file_panel_extra_columns: u8,
    pub file_panel_name_percent: u8,
    pub sidebar_sections: Vec<String>,
    pub open_with: HashMap<String, String>,
    pub metadata: bool,
    pub enable_md5_checksum: bool,
    pub nerdfont: bool,
    pub show_select_icons: bool,
    pub transparent_background: bool,
    pub default_open_file_preview: bool,
    pub file_preview_width: u16,
    pub show_panel_footer_info: bool,
    pub enable_file_preview_border: bool,
    pub border_top: String,
    pub border_bottom: String,
    pub border_left: String,
    pub border_right: String,
    pub border_top_left: String,
    pub border_top_right: String,
    pub border_bottom_left: String,
    pub border_bottom_right: String,
    pub border_middle_left: String,
    pub border_middle_right: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "catppuccin-mocha".into(),
            sidebar_width: 20,
            editor: String::new(),
            dir_editor: String::new(),
            auto_check_update: true,
            cd_on_quit: false,
            shell_close_on_success: false,
            debug: false,
            ignore_missing_fields: false,
            code_previewer: String::new(),
            zoxide_support: false,
            find_file_support: true,
            show_image_preview: true,
            default_directory: ".".into(),
            file_size_use_si: false,
            default_sort_type: 0,
            sort_order_reversed: false,
            case_sensitive_sort: false,
            page_scroll_size: 0,
            file_panel_extra_columns: 0,
            file_panel_name_percent: 50,
            sidebar_sections: vec!["home".into(), "pinned".into(), "disks".into()],
            open_with: HashMap::new(),
            metadata: false,
            enable_md5_checksum: false,
            nerdfont: true,
            show_select_icons: true,
            transparent_background: false,
            default_open_file_preview: true,
            file_preview_width: 0,
            show_panel_footer_info: true,
            enable_file_preview_border: false,
            border_top: "─".into(),
            border_bottom: "─".into(),
            border_left: "│".into(),
            border_right: "│".into(),
            border_top_left: "┌".into(),
            border_top_right: "┐".into(),
            border_bottom_left: "└".into(),
            border_bottom_right: "┘".into(),
            border_middle_left: "├".into(),
            border_middle_right: "┤".into(),
        }
    }
}

impl Config {
    fn from_map(m: &HashMap<String, String>) -> Self {
        let d = Self::default();
        let s = |k: &str, fallback: &str| {
            m.get(k)
                .map(|v| v.to_string())
                .unwrap_or_else(|| fallback.to_string())
        };
        let b = |k: &str, fallback: bool| {
            m.get(k)
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(fallback)
        };
        let n = |k: &str, fallback: u16| {
            m.get(k)
                .and_then(|v| v.trim().parse::<u16>().ok())
                .unwrap_or(fallback)
        };
        Self {
            theme: s("theme", &d.theme),
            sidebar_width: n("sidebar_width", d.sidebar_width),
            editor: s("editor", &d.editor),
            dir_editor: s("dir_editor", &d.dir_editor),
            auto_check_update: b("auto_check_update", d.auto_check_update),
            cd_on_quit: b("cd_on_quit", d.cd_on_quit),
            shell_close_on_success: b("shell_close_on_success", d.shell_close_on_success),
            debug: b("debug", d.debug),
            ignore_missing_fields: b("ignore_missing_fields", d.ignore_missing_fields),
            code_previewer: s("code_previewer", &d.code_previewer),
            zoxide_support: b("zoxide_support", d.zoxide_support),
            find_file_support: b("find_file_support", d.find_file_support),
            show_image_preview: b("show_image_preview", d.show_image_preview),
            default_directory: s("default_directory", &d.default_directory),
            file_size_use_si: b("file_size_use_si", d.file_size_use_si),
            default_sort_type: m.get("default_sort_type")
                .and_then(|v| v.trim().parse::<u8>().ok())
                .unwrap_or(d.default_sort_type),
            sort_order_reversed: b("sort_order_reversed", d.sort_order_reversed),
            case_sensitive_sort: b("case_sensitive_sort", d.case_sensitive_sort),
            page_scroll_size: m.get("page_scroll_size")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(d.page_scroll_size),
            file_panel_extra_columns: m.get("file_panel_extra_columns")
                .and_then(|v| v.trim().parse::<u8>().ok())
                .unwrap_or(d.file_panel_extra_columns),
            file_panel_name_percent: m.get("file_panel_name_percent")
                .and_then(|v| v.trim().parse::<u8>().ok())
                .unwrap_or(d.file_panel_name_percent),
            sidebar_sections: m
                .get("sidebar_sections")
                .map(|v| parse_list(v))
                .filter(|v| !v.is_empty())
                .unwrap_or(d.sidebar_sections.clone()),
            open_with: HashMap::new(),
            metadata: b("metadata", d.metadata),
            enable_md5_checksum: b("enable_md5_checksum", d.enable_md5_checksum),
            nerdfont: b("nerdfont", d.nerdfont),
            show_select_icons: b("show_select_icons", d.show_select_icons),
            transparent_background: b("transparent_background", d.transparent_background),
            default_open_file_preview: b(
                "default_open_file_preview",
                d.default_open_file_preview,
            ),
            file_preview_width: n("file_preview_width", d.file_preview_width),
            show_panel_footer_info: b("show_panel_footer_info", d.show_panel_footer_info),
            enable_file_preview_border: b(
                "enable_file_preview_border",
                d.enable_file_preview_border,
            ),
            border_top: s("border_top", &d.border_top),
            border_bottom: s("border_bottom", &d.border_bottom),
            border_left: s("border_left", &d.border_left),
            border_right: s("border_right", &d.border_right),
            border_top_left: s("border_top_left", &d.border_top_left),
            border_top_right: s("border_top_right", &d.border_top_right),
            border_bottom_left: s("border_bottom_left", &d.border_bottom_left),
            border_bottom_right: s("border_bottom_right", &d.border_bottom_right),
            border_middle_left: s("border_middle_left", &d.border_middle_left),
            border_middle_right: s("border_middle_right", &d.border_middle_right),
        }
    }

    pub fn border_set(&self) -> BorderSet {
        // BorderSet requires &'static str. Config is loaded once, so leaking the
        // handful of border strings is harmless and keeps rendering simple.
        fn leak(s: &str) -> &'static str {
            Box::leak(s.to_string().into_boxed_str())
        }
        // Keep corners square even when a Superfile config has rounded glyphs.
        let corner = |s: &str| match s {
            "╭" => "┌",
            "╮" => "┐",
            "╰" => "└",
            "╯" => "┘",
            other => leak(other),
        };
        BorderSet {
            top_left: corner(&self.border_top_left),
            top_right: corner(&self.border_top_right),
            bottom_left: corner(&self.border_bottom_left),
            bottom_right: corner(&self.border_bottom_right),
            vertical_left: leak(&self.border_left),
            vertical_right: leak(&self.border_right),
            horizontal_top: leak(&self.border_top),
            horizontal_bottom: leak(&self.border_bottom),
        }
    }
}

/// A subset of superfile's theme file, with rose-pine-compatible fallback colors.
#[derive(Debug, Clone)]
pub struct Theme {
    pub full_screen_fg: String,
    pub full_screen_bg: String,
    pub directory_icon_color: String,
    pub file_panel_fg: String,
    pub file_panel_bg: String,
    pub file_panel_border: String,
    pub file_panel_border_active: String,
    pub file_panel_top_directory_icon: String,
    pub file_panel_top_path: String,
    pub file_panel_item_selected_fg: String,
    pub file_panel_item_selected_bg: String,
    pub footer_fg: String,
    pub footer_bg: String,
    pub footer_border: String,
    pub footer_border_active: String,
    pub sidebar_fg: String,
    pub sidebar_bg: String,
    pub sidebar_title: String,
    pub sidebar_border: String,
    pub sidebar_border_active: String,
    pub sidebar_item_selected_fg: String,
    pub sidebar_item_selected_bg: String,
    pub sidebar_divider: String,
    pub modal_fg: String,
    pub modal_bg: String,
    pub modal_border_active: String,
    pub modal_cancel_fg: String,
    pub modal_cancel_bg: String,
    pub modal_confirm_fg: String,
    pub modal_confirm_bg: String,
    pub help_menu_hotkey: String,
    pub help_menu_title: String,
    pub cursor: String,
    pub correct: String,
    pub error: String,
    pub hint: String,
    pub cancel: String,
    pub gradient_a: String,
    pub gradient_b: String,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            full_screen_fg: "#e0def4".into(),
            full_screen_bg: "#191724".into(),
            directory_icon_color: "".into(),
            file_panel_fg: "#e0def4".into(),
            file_panel_bg: "#191724".into(),
            file_panel_border: "#403d52".into(),
            file_panel_border_active: "#6e6e86".into(),
            file_panel_top_directory_icon: "#9ccfd8".into(),
            file_panel_top_path: "#ebbcba".into(),
            file_panel_item_selected_fg: "#c4a7e7".into(),
            file_panel_item_selected_bg: "#191724".into(),
            footer_fg: "#e0def4".into(),
            footer_bg: "#191724".into(),
            footer_border: "#403d52".into(),
            footer_border_active: "#f6c177".into(),
            sidebar_fg: "#e0def4".into(),
            sidebar_bg: "#191724".into(),
            sidebar_title: "#6e6e86".into(),
            sidebar_border: "#191724".into(),
            sidebar_border_active: "#c4a7e7".into(),
            sidebar_item_selected_fg: "#f6c177".into(),
            sidebar_item_selected_bg: "#191724".into(),
            sidebar_divider: "#868686".into(),
            modal_fg: "#e0def4".into(),
            modal_bg: "#191724".into(),
            modal_border_active: "#868686".into(),
            modal_cancel_fg: "#e0def4".into(),
            modal_cancel_bg: "#524f67".into(),
            modal_confirm_fg: "#e0def4".into(),
            modal_confirm_bg: "#eb6f92".into(),
            help_menu_hotkey: "#f6c177".into(),
            help_menu_title: "#9ccfd8".into(),
            cursor: "#9ccfd8".into(),
            correct: "#8ec07c".into(),
            error: "#ff6969".into(),
            hint: "#31784f".into(),
            cancel: "#838383".into(),
            gradient_a: "#31784f".into(),
            gradient_b: "#eb6f92".into(),
        }
    }
}

impl Theme {
    fn from_map(m: &HashMap<String, String>) -> Self {
        let d = Self::default();
        let s = |k: &str, fallback: &str| {
            m.get(k)
                .map(|v| v.to_string())
                .unwrap_or_else(|| fallback.to_string())
        };
        let gradient = m
            .get("gradient_color")
            .map(|value| parse_list(value))
            .unwrap_or_default();
        let gradient_a = gradient
            .first()
            .cloned()
            .unwrap_or_else(|| d.gradient_a.clone());
        let gradient_b = gradient
            .get(1)
            .cloned()
            .unwrap_or_else(|| d.gradient_b.clone());
        Self {
            full_screen_fg: s("full_screen_fg", &d.full_screen_fg),
            full_screen_bg: s("full_screen_bg", &d.full_screen_bg),
            directory_icon_color: s("directory_icon_color", &d.directory_icon_color),
            file_panel_fg: s("file_panel_fg", &d.file_panel_fg),
            file_panel_bg: s("file_panel_bg", &d.file_panel_bg),
            file_panel_border: s("file_panel_border", &d.file_panel_border),
            file_panel_border_active: s(
                "file_panel_border_active",
                &d.file_panel_border_active,
            ),
            file_panel_top_directory_icon: s(
                "file_panel_top_directory_icon",
                &d.file_panel_top_directory_icon,
            ),
            file_panel_top_path: s("file_panel_top_path", &d.file_panel_top_path),
            file_panel_item_selected_fg: s(
                "file_panel_item_selected_fg",
                &d.file_panel_item_selected_fg,
            ),
            file_panel_item_selected_bg: s(
                "file_panel_item_selected_bg",
                &d.file_panel_item_selected_bg,
            ),
            footer_fg: s("footer_fg", &d.footer_fg),
            footer_bg: s("footer_bg", &d.footer_bg),
            footer_border: s("footer_border", &d.footer_border),
            footer_border_active: s("footer_border_active", &d.footer_border_active),
            sidebar_fg: s("sidebar_fg", &d.sidebar_fg),
            sidebar_bg: s("sidebar_bg", &d.sidebar_bg),
            sidebar_title: s("sidebar_title", &d.sidebar_title),
            sidebar_border: s("sidebar_border", &d.sidebar_border),
            sidebar_border_active: s("sidebar_border_active", &d.sidebar_border_active),
            sidebar_item_selected_fg: s(
                "sidebar_item_selected_fg",
                &d.sidebar_item_selected_fg,
            ),
            sidebar_item_selected_bg: s(
                "sidebar_item_selected_bg",
                &d.sidebar_item_selected_bg,
            ),
            sidebar_divider: s("sidebar_divider", &d.sidebar_divider),
            modal_fg: s("modal_fg", &d.modal_fg),
            modal_bg: s("modal_bg", &d.modal_bg),
            modal_border_active: s("modal_border_active", &d.modal_border_active),
            modal_cancel_fg: s("modal_cancel_fg", &d.modal_cancel_fg),
            modal_cancel_bg: s("modal_cancel_bg", &d.modal_cancel_bg),
            modal_confirm_fg: s("modal_confirm_fg", &d.modal_confirm_fg),
            modal_confirm_bg: s("modal_confirm_bg", &d.modal_confirm_bg),
            help_menu_hotkey: s("help_menu_hotkey", &d.help_menu_hotkey),
            help_menu_title: s("help_menu_title", &d.help_menu_title),
            cursor: s("cursor", &d.cursor),
            correct: s("correct", &d.correct),
            error: s("error", &d.error),
            hint: s("hint", &d.hint),
            cancel: s("cancel", &d.cancel),
            gradient_a,
            gradient_b,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub fg: Color,
    pub bg: Color,
    pub panel_fg: Color,
    pub panel_bg: Color,
    pub panel_border: Color,
    pub panel_border_active: Color,
    pub top_dir_icon: Color,
    pub top_path: Color,
    pub item_selected_fg: Color,
    pub item_selected_bg: Color,
    pub footer_fg: Color,
    pub footer_bg: Color,
    pub footer_border: Color,
    pub footer_border_active: Color,
    pub sidebar_fg: Color,
    pub sidebar_bg: Color,
    pub sidebar_title: Color,
    pub sidebar_border: Color,
    pub sidebar_border_active: Color,
    pub sidebar_divider: Color,
    pub sidebar_sel_fg: Color,
    pub sidebar_sel_bg: Color,
    pub modal_fg: Color,
    pub modal_bg: Color,
    pub modal_border: Color,
    pub modal_cancel_fg: Color,
    pub modal_cancel_bg: Color,
    pub modal_confirm_fg: Color,
    pub modal_confirm_bg: Color,
    pub help_hotkey: Color,
    pub help_title: Color,
    pub cursor: Color,
    pub correct: Color,
    pub error: Color,
    pub hint: Color,
    pub cancel: Color,
    pub dir_icon: Color,
    pub gradient_start: Color,
    pub gradient_end: Color,
}

pub fn parse_color(s: &str, fallback: Color) -> Color {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") {
        return fallback;
    }
    if s.eq_ignore_ascii_case("transparent") {
        return Color::Reset;
    }
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16);
            let g = u8::from_str_radix(&hex[2..4], 16);
            let b = u8::from_str_radix(&hex[4..6], 16);
            if let (Ok(r), Ok(g), Ok(b)) = (r, g, b) {
                return Color::Rgb(r, g, b);
            }
        }
    }
    fallback
}

impl Palette {
    pub fn from_theme(t: &Theme) -> Self {
        let c = parse_color;
        let dir_icon = if t.directory_icon_color.trim().is_empty() {
            c(&t.cursor, Color::Rgb(156, 207, 216))
        } else {
            c(&t.directory_icon_color, Color::Rgb(156, 207, 216))
        };
        Self {
            fg: c(&t.full_screen_fg, Color::Rgb(224, 222, 244)),
            bg: c(&t.full_screen_bg, Color::Rgb(25, 23, 36)),
            panel_fg: c(&t.file_panel_fg, Color::Rgb(224, 222, 244)),
            panel_bg: c(&t.file_panel_bg, Color::Rgb(25, 23, 36)),
            panel_border: c(&t.file_panel_border, Color::Rgb(64, 61, 82)),
            panel_border_active: c(&t.file_panel_border_active, Color::Rgb(110, 110, 134)),
            top_dir_icon: c(&t.file_panel_top_directory_icon, Color::Rgb(156, 207, 216)),
            top_path: c(&t.file_panel_top_path, Color::Rgb(235, 188, 186)),
            item_selected_fg: c(&t.file_panel_item_selected_fg, Color::Rgb(196, 167, 231)),
            item_selected_bg: c(&t.file_panel_item_selected_bg, Color::Rgb(25, 23, 36)),
            footer_fg: c(&t.footer_fg, Color::Rgb(224, 222, 244)),
            footer_bg: c(&t.footer_bg, Color::Rgb(25, 23, 36)),
            footer_border: c(&t.footer_border, Color::Rgb(64, 61, 82)),
            footer_border_active: c(&t.footer_border_active, Color::Rgb(246, 193, 119)),
            sidebar_fg: c(&t.sidebar_fg, Color::Rgb(224, 222, 244)),
            sidebar_bg: c(&t.sidebar_bg, Color::Rgb(25, 23, 36)),
            sidebar_title: c(&t.sidebar_title, Color::Rgb(110, 110, 134)),
            sidebar_border: c(&t.sidebar_border, Color::Rgb(25, 23, 36)),
            sidebar_border_active: c(&t.sidebar_border_active, Color::Rgb(196, 167, 231)),
            sidebar_divider: c(&t.sidebar_divider, Color::Rgb(134, 134, 134)),
            sidebar_sel_fg: c(&t.sidebar_item_selected_fg, Color::Rgb(246, 193, 119)),
            sidebar_sel_bg: c(&t.sidebar_item_selected_bg, Color::Rgb(25, 23, 36)),
            modal_fg: c(&t.modal_fg, Color::Rgb(224, 222, 244)),
            modal_bg: c(&t.modal_bg, Color::Rgb(25, 23, 36)),
            modal_border: c(&t.modal_border_active, Color::Rgb(134, 134, 134)),
            modal_cancel_fg: c(&t.modal_cancel_fg, Color::Rgb(224, 222, 244)),
            modal_cancel_bg: c(&t.modal_cancel_bg, Color::Rgb(82, 79, 103)),
            modal_confirm_fg: c(&t.modal_confirm_fg, Color::Rgb(224, 222, 244)),
            modal_confirm_bg: c(&t.modal_confirm_bg, Color::Rgb(235, 111, 146)),
            help_hotkey: c(&t.help_menu_hotkey, Color::Rgb(246, 193, 119)),
            help_title: c(&t.help_menu_title, Color::Rgb(156, 207, 216)),
            cursor: c(&t.cursor, Color::Rgb(156, 207, 216)),
            correct: c(&t.correct, Color::Rgb(142, 192, 124)),
            error: c(&t.error, Color::Rgb(255, 105, 105)),
            hint: c(&t.hint, Color::Rgb(49, 120, 79)),
            cancel: c(&t.cancel, Color::Rgb(131, 131, 131)),
            dir_icon,
            gradient_start: c(&t.gradient_a, Color::Rgb(49, 120, 79)),
            gradient_end: c(&t.gradient_b, Color::Rgb(235, 111, 146)),
        }
    }

    pub fn transparent(mut self) -> Self {
        for bg in [
            &mut self.bg,
            &mut self.panel_bg,
            &mut self.item_selected_bg,
            &mut self.footer_bg,
            &mut self.sidebar_bg,
            &mut self.sidebar_sel_bg,
            &mut self.modal_bg,
        ] {
            *bg = Color::Reset;
        }
        self
    }
}

pub struct LoadedConfig {
    pub config: Config,
    pub theme: Theme,
}

/// Keys upstream Superfile expects in `config.toml`. Missing keys are reported
/// unless `ignore_missing_fields` is set, matching Superfile's config loader.
const CONFIG_KEYS: &[&str] = &[
    "theme",
    "editor",
    "dir_editor",
    "auto_check_update",
    "cd_on_quit",
    "default_open_file_preview",
    "show_image_preview",
    "show_panel_footer_info",
    "default_directory",
    "file_size_use_si",
    "default_sort_type",
    "sort_order_reversed",
    "case_sensitive_sort",
    "shell_close_on_success",
    "debug",
    "ignore_missing_fields",
    "page_scroll_size",
    "file_panel_extra_columns",
    "file_panel_name_percent",
    "nerdfont",
    "show_select_icons",
    "transparent_background",
    "file_preview_width",
    "enable_file_preview_border",
    "code_previewer",
    "sidebar_width",
    "sidebar_sections",
    "metadata",
    "enable_md5_checksum",
    "zoxide_support",
    "border_top",
    "border_bottom",
    "border_left",
    "border_right",
    "border_top_left",
    "border_top_right",
    "border_bottom_left",
    "border_bottom_right",
    "border_middle_left",
    "border_middle_right",
];

fn active_config_path() -> PathBuf {
    std::env::var_os("SPF_CONFIG_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("config.toml"))
}

fn active_hotkey_path() -> PathBuf {
    std::env::var_os("SPF_HOTKEY_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("hotkeys.toml"))
}

/// Effective paths for `--debug-info`, including CLI overrides.
pub fn config_file_path() -> PathBuf {
    active_config_path()
}

pub fn hotkey_file_path() -> PathBuf {
    active_hotkey_path()
}

pub fn debug_log_path() -> PathBuf {
    data_dir().join("infiniteifle.log")
}

/// Append a line to `infiniteifle.log` when `debug = true`, mirroring Superfile's
/// log file without touching the Go binary's log.
pub fn debug_log(cfg: &Config, message: &str) {
    if !cfg.debug {
        return;
    }
    let path = debug_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let line = format!("{secs} {message}\n");
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

fn toml_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// First-run setup, matching Superfile's `InitConfigFile`: create the config,
/// data, state and theme folders and write default config files when missing.
pub fn init_default_files() {
    for dir in [
        config_dir(),
        data_dir(),
        state_dir(),
        config_dir().join("theme"),
    ] {
        let _ = std::fs::create_dir_all(dir);
    }
    if !active_config_path().exists() {
        fix_config_file();
    }
    if !active_hotkey_path().exists() {
        fix_hotkeys_file();
    }
}

/// Append missing top-level keys before any `[table]` section, as Superfile's
/// `--fix-config-file` does. Existing values and comments are preserved.
pub fn fix_config_file() {
    let defaults = Config::default();
    let entries: Vec<(&str, String)> = vec![
        ("theme", toml_string(&defaults.theme)),
        ("editor", toml_string(&defaults.editor)),
        ("dir_editor", toml_string(&defaults.dir_editor)),
        ("auto_check_update", defaults.auto_check_update.to_string()),
        ("cd_on_quit", defaults.cd_on_quit.to_string()),
        (
            "default_open_file_preview",
            defaults.default_open_file_preview.to_string(),
        ),
        ("show_image_preview", defaults.show_image_preview.to_string()),
        (
            "show_panel_footer_info",
            defaults.show_panel_footer_info.to_string(),
        ),
        ("default_directory", toml_string(&defaults.default_directory)),
        ("file_size_use_si", defaults.file_size_use_si.to_string()),
        ("default_sort_type", defaults.default_sort_type.to_string()),
        (
            "sort_order_reversed",
            defaults.sort_order_reversed.to_string(),
        ),
        (
            "case_sensitive_sort",
            defaults.case_sensitive_sort.to_string(),
        ),
        (
            "shell_close_on_success",
            defaults.shell_close_on_success.to_string(),
        ),
        ("debug", defaults.debug.to_string()),
        ("ignore_missing_fields", defaults.ignore_missing_fields.to_string()),
        ("page_scroll_size", defaults.page_scroll_size.to_string()),
        (
            "file_panel_extra_columns",
            defaults.file_panel_extra_columns.to_string(),
        ),
        (
            "file_panel_name_percent",
            defaults.file_panel_name_percent.to_string(),
        ),
        ("nerdfont", defaults.nerdfont.to_string()),
        ("show_select_icons", defaults.show_select_icons.to_string()),
        (
            "transparent_background",
            defaults.transparent_background.to_string(),
        ),
        ("file_preview_width", defaults.file_preview_width.to_string()),
        (
            "enable_file_preview_border",
            defaults.enable_file_preview_border.to_string(),
        ),
        ("code_previewer", toml_string(&defaults.code_previewer)),
        ("sidebar_width", defaults.sidebar_width.to_string()),
        (
            "sidebar_sections",
            "[\"home\", \"pinned\", \"disks\"]".to_string(),
        ),
        ("metadata", defaults.metadata.to_string()),
        (
            "enable_md5_checksum",
            defaults.enable_md5_checksum.to_string(),
        ),
        ("zoxide_support", defaults.zoxide_support.to_string()),
        ("border_top", toml_string(&defaults.border_top)),
        ("border_bottom", toml_string(&defaults.border_bottom)),
        ("border_left", toml_string(&defaults.border_left)),
        ("border_right", toml_string(&defaults.border_right)),
        ("border_top_left", toml_string(&defaults.border_top_left)),
        ("border_top_right", toml_string(&defaults.border_top_right)),
        (
            "border_bottom_left",
            toml_string(&defaults.border_bottom_left),
        ),
        (
            "border_bottom_right",
            toml_string(&defaults.border_bottom_right),
        ),
        ("border_middle_left", toml_string(&defaults.border_middle_left)),
        (
            "border_middle_right",
            toml_string(&defaults.border_middle_right),
        ),
    ];
    append_missing(&active_config_path(), &entries);
}

/// Append missing hotkey defaults from Superfile v1.6.1.
pub fn fix_hotkeys_file() {
    const ENTRIES: &[(&str, &str)] = &[
        ("confirm", "['enter', 'right', 'l']"),
        ("cd_quit", "['Q', '']"),
        ("quit", "['q', 'esc']"),
        ("list_down", "['down', 'j']"),
        ("list_up", "['up', 'k']"),
        ("page_down", "['pgdown', '']"),
        ("page_up", "['pgup', '']"),
        ("close_file_panel", "['w', '']"),
        ("create_new_file_panel", "['n', '']"),
        ("next_file_panel", "['tab', 'L']"),
        ("open_sort_options_menu", "['o', '']"),
        ("pinned_directory", "['P', '']"),
        ("previous_file_panel", "['shift+left', 'H']"),
        ("split_file_panel", "['N', '']"),
        ("toggle_file_preview_panel", "['f', '']"),
        ("toggle_reverse_sort", "['R', '']"),
        ("focus_on_metadata", "['m', '']"),
        ("focus_on_process_bar", "['p', '']"),
        ("focus_on_sidebar", "['s', '']"),
        ("file_panel_item_create", "['ctrl+n', '']"),
        ("file_panel_item_rename", "['ctrl+r', '']"),
        ("copy_items", "['ctrl+c', '']"),
        ("cut_items", "['ctrl+x', '']"),
        ("delete_items", "['ctrl+d', 'delete', '']"),
        ("paste_items", "['ctrl+v', 'ctrl+w', '']"),
        ("permanently_delete_items", "['D', '']"),
        ("compress_file", "['ctrl+a', '']"),
        ("extract_file", "['ctrl+e', '']"),
        ("open_current_directory_with_editor", "['E', '']"),
        ("open_file_with_editor", "['e', '']"),
        ("change_panel_mode", "['v', '']"),
        ("copy_path", "['ctrl+p', '']"),
        ("copy_present_working_directory", "['c', '']"),
        ("open_command_line", "[':', '']"),
        ("open_help_menu", "['?', '']"),
        ("open_spf_prompt", "['>', '']"),
        ("open_zoxide", "['z', '']"),
        ("toggle_dot_file", "['.', '']"),
        ("toggle_footer", "['F', '']"),
        ("confirm_typing", "['enter', '']"),
        ("cancel_typing", "['ctrl+c', 'esc']"),
        ("parent_directory", "['h', 'left', 'backspace']"),
        ("search_bar", "['/', '']"),
        (
            "file_panel_select_mode_items_select_down",
            "['shift+down', 'J']",
        ),
        (
            "file_panel_select_mode_items_select_up",
            "['shift+up', 'K']",
        ),
        ("file_panel_select_all_items", "['A', '']"),
    ];
    let entries: Vec<(&str, String)> = ENTRIES
        .iter()
        .map(|(key, value)| (*key, (*value).to_string()))
        .collect();
    append_missing(&active_hotkey_path(), &entries);
}

fn append_missing(path: &Path, entries: &[(&str, String)]) {
    let src = std::fs::read_to_string(path).unwrap_or_default();
    let existing = parse_simple(&src);
    let missing: Vec<String> = entries
        .iter()
        .filter(|(key, _)| !existing.contains_key(*key))
        .map(|(key, value)| format!("{key} = {value}"))
        .collect();
    if missing.is_empty() {
        return;
    }
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();
    let insert_at = lines
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    for (offset, line) in missing.into_iter().enumerate() {
        lines.insert(insert_at + offset, line);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format!("{}\n", lines.join("\n")));
}

impl Config {
    /// Reject invalid values before the TUI starts, like Superfile's
    /// `ValidateConfig`. This keeps a bad shared config from silently changing
    /// the layout or sort order.
    pub fn validate(&self) -> Result<(), String> {
        let invalid = |key: &str, message: &str| {
            Err(format!("invalid config field {key:?}: {message}"))
        };
        if self.file_preview_width != 0 && !(2..=10).contains(&self.file_preview_width) {
            return invalid(
                "file_preview_width",
                "must be 0 or between 2 and 10",
            );
        }
        if self.sidebar_width != 0 && !(5..=20).contains(&self.sidebar_width) {
            return invalid("sidebar_width", "must be 0 or between 5 and 20");
        }
        if self.default_sort_type > 4 {
            return invalid("default_sort_type", "must be between 0 and 4");
        }
        if !(25..=100).contains(&self.file_panel_name_percent) {
            return invalid("file_panel_name_percent", "must be between 25 and 100");
        }
        for section in &self.sidebar_sections {
            if !matches!(section.as_str(), "home" | "pinned" | "disks") {
                return invalid(
                    "sidebar_sections",
                    "allowed values are home, pinned and disks",
                );
            }
        }
        for (key, value) in [
            ("border_top", &self.border_top),
            ("border_bottom", &self.border_bottom),
            ("border_left", &self.border_left),
            ("border_right", &self.border_right),
            ("border_top_left", &self.border_top_left),
            ("border_top_right", &self.border_top_right),
            ("border_bottom_left", &self.border_bottom_left),
            ("border_bottom_right", &self.border_bottom_right),
            ("border_middle_left", &self.border_middle_left),
            ("border_middle_right", &self.border_middle_right),
        ] {
            if unicode_width::UnicodeWidthStr::width(value.as_str()) != 1 {
                return invalid(key, "border character must be exactly one cell wide");
            }
        }
        Ok(())
    }
}

/// Minimal TOML reader for the flat `key = value` shape superfile uses.
/// Supports comments, double-quoted strings with escapes, and single-quoted
/// literal strings. Tables/arrays/inline values are ignored because no
/// supported key uses them.
fn parse_simple(src: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for raw in src.lines() {
        let line = strip_comment(raw);
        let line = line.trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = match value.chars().next() {
            Some('"') | Some('\'') => unquote(value).unwrap_or_default(),
            _ => value.to_string(),
        };
        out.insert(key.to_string(), value);
    }
    out
}

fn parse_list(value: &str) -> Vec<String> {
    let inner = value.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|item| item.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn parse_open_with(src: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut active = false;
    for raw in src.lines() {
        let line = strip_comment(raw);
        let line = line.trim();
        if line.starts_with('[') {
            active = line.trim_start_matches('[').trim_end_matches(']') == "open_with";
            continue;
        }
        if !active || line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim().to_lowercase();
            let value = value.trim().trim_matches('"').trim_matches('\'').to_string();
            if !key.is_empty() && !value.is_empty() {
                out.insert(key, value);
            }
        }
    }
    out
}

fn strip_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match quote {
            Some(q) => {
                out.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' && q == '"' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                out.push(ch);
            }
            None if ch == '#' => break,
            None => out.push(ch),
        }
    }
    out
}

fn unquote(value: &str) -> Option<String> {
    let quote = value.chars().next()?;
    let rest = value.strip_prefix(quote)?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == quote {
            return Some(out);
        }
        if c == '\\' && quote == '"' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Read superfile's flat `hotkeys.toml` map of action -> key list.
pub fn load_hotkeys() -> HashMap<String, Vec<String>> {
    let path = std::env::var_os("SPF_HOTKEY_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("hotkeys.toml"));
    let Ok(src) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for raw in src.lines() {
        let line = strip_comment(raw);
        let line = line.trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        out.insert(key.to_string(), parse_list(value));
    }
    out
}

pub fn load() -> Result<LoadedConfig, String> {
    let dir = config_dir();
    let config_path = active_config_path();
    let config_src = std::fs::read_to_string(config_path).unwrap_or_default();
    let file_map = parse_simple(&config_src);
    let mut map = file_map.clone();
    if let Ok(overrides) = std::env::var("SPF_CONFIG_OVERRIDES") {
        for item in overrides.lines() {
            let Some((key, value)) = item.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            map.insert(
                key.to_string(),
                value.trim().trim_matches('"').trim_matches('\'').to_string(),
            );
        }
    }
    let mut config = Config::from_map(&map);
    config.open_with = parse_open_with(&config_src);
    if !config.ignore_missing_fields {
        let missing: Vec<&str> = CONFIG_KEYS
            .iter()
            .copied()
            .filter(|key| !file_map.contains_key(*key))
            .collect();
        if !missing.is_empty() {
            eprintln!(
                "infiniteifle: config.toml is missing {} field(s): {} (set ignore_missing_fields = true to silence)",
                missing.len(),
                missing.join(", ")
            );
        }
    }
    config.validate()?;

    let theme_name = if config.theme.trim().is_empty() {
        "catppuccin-mocha"
    } else {
        config.theme.trim()
    };
    let theme_src =
        std::fs::read_to_string(dir.join("theme").join(format!("{theme_name}.toml")))
            .unwrap_or_default();
    let theme = Theme::from_map(&parse_simple(&theme_src));

    Ok(LoadedConfig { config, theme })
}

/// Set the default program for an extension in `[open_with]` in the active
/// config file, creating the section when it is missing.
pub fn save_open_with(ext: &str, command: &str) -> Result<(), String> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty() {
        return Err("file has no extension".to_string());
    }
    let path = active_config_path();
    let src = std::fs::read_to_string(&path).unwrap_or_default();
    let next = upsert_open_with(&src, &ext, command);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, next).map_err(|e| e.to_string())
}

fn upsert_open_with(src: &str, ext: &str, command: &str) -> String {
    let line = format!("{} = {}", ext, toml_string(command));
    let lines: Vec<&str> = src.lines().collect();
    let header = lines
        .iter()
        .position(|l| l.trim() == "[open_with]");
    let Some(header) = header else {
        let mut out = src.to_string();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("[open_with]\n");
        out.push_str(&line);
        out.push('\n');
        return out;
    };
    let end = lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .find(|(_, l)| l.trim_start().starts_with('['))
        .map(|(i, _)| i)
        .unwrap_or(lines.len());
    let existing = (header + 1..end).find(|&i| {
        lines[i]
            .split_once('=')
            .map(|(k, _)| k.trim().trim_matches('"').trim_matches('\'').eq_ignore_ascii_case(ext))
            .unwrap_or(false)
    });
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match existing {
        Some(i) => out[i] = line,
        None => {
            let mut insert_at = end;
            while insert_at > header + 1 && out[insert_at - 1].trim().is_empty() {
                insert_at -= 1;
            }
            out.insert(insert_at, line);
        }
    }
    let mut text = out.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Superfile checks GitHub once a day when `auto_check_update` is enabled.
/// `infiniteifle` reports newer *Superfile* releases (the behavior it models), using
/// its own cache file so the installed Go Superfile's footprint is untouched.
pub fn check_for_updates(config: &Config) {
    if !config.auto_check_update || std::env::var_os("SPF_NO_UPDATE_CHECK").is_some() {
        return;
    }
    const BASELINE: &str = "1.6.1";
    const CHECK_URL: &str =
        "https://api.github.com/repos/yorukot/superfile/releases/latest";
    const ONE_DAY: u64 = 24 * 60 * 60;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cache = data_dir().join("infiniteifle-lastCheckVersion");
    if let Ok(previous) = std::fs::read_to_string(&cache) {
        if let Ok(previous) = previous.trim().parse::<u64>() {
            if now.saturating_sub(previous) < ONE_DAY {
                return;
            }
        }
    }
    if let Some(parent) = cache.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&cache, now.to_string());

    let Ok(output) = std::process::Command::new("curl")
        .args(["-fsSL", "--max-time", "5", CHECK_URL])
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let body = String::from_utf8_lossy(&output.stdout);
    let Some(tag) = json_string_field(&body, "tag_name") else {
        return;
    };
    if semver_parts(&tag) > semver_parts(BASELINE) {
        println!("A new Superfile version {tag} is available.");
        println!("infiniteifle currently models Superfile {BASELINE}.");
        println!("See https://github.com/yorukot/superfile/releases/latest");
    }
}

fn json_string_field(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let colon = text.get(start..)?.find(':')? + start + 1;
    let quote = text.get(colon..)?.find('"')? + colon + 1;
    let rest = text.get(quote..)?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn semver_parts(version: &str) -> (u64, u64, u64) {
    let cleaned = version.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    let mut parts = cleaned.split('.');
    let mut next = || {
        parts
            .next()
            .and_then(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok())
            .unwrap_or(0)
    };
    (next(), next(), next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_toml_values() {
        let src = r#"
theme = "rose-pine"      # inline comment
sidebar_width = 20
border_top = '─'
hash = '#not-a-comment'
quoted = "a # b"
"#;
        let m = parse_simple(src);
        assert_eq!(m.get("theme").unwrap(), "rose-pine");
        assert_eq!(m.get("sidebar_width").unwrap(), "20");
        assert_eq!(m.get("border_top").unwrap(), "─");
        assert_eq!(m.get("hash").unwrap(), "#not-a-comment");
        assert_eq!(m.get("quoted").unwrap(), "a # b");
    }

    #[test]
    fn border_set_keeps_corners_square() {
        let mut cfg = Config::default();
        assert_eq!(cfg.border_set().top_left, "┌");
        cfg.border_top_left = "╭".into();
        cfg.border_top_right = "╮".into();
        cfg.border_bottom_left = "╰".into();
        cfg.border_bottom_right = "╯".into();
        let set = cfg.border_set();
        assert_eq!(set.top_left, "┌");
        assert_eq!(set.top_right, "┐");
        assert_eq!(set.bottom_left, "└");
        assert_eq!(set.bottom_right, "┘");
    }

    #[test]
    fn parses_pinned_json_fields() {
        let src = r#"[{"Location":"/a/b","Name":"Bee"},{"Location":"/c","Name":"C"}]"#;
        let (location, used) = json_field(src, "Location").unwrap();
        assert_eq!(location, "/a/b");
        let rest = &src[used..];
        let boundary = rest.find("\"Location\"").unwrap_or(rest.len());
        let (name, _) = json_field(&rest[..boundary], "Name").unwrap();
        assert_eq!(name, "Bee");
        let (escaped, _) = json_field(r#"{"Name":"a\"b"}"#, "Name").unwrap();
        assert_eq!(escaped, "a\"b");
    }

    #[test]
    fn fix_flags_append_missing_fields_before_tables() {
        let path = std::env::temp_dir().join(format!(
            "infiniteifle-fix-test-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "theme = \"custom\"\n\n[open_with]\npng = \"feh\"\n",
        )
        .unwrap();
        append_missing(
            &path,
            &[
                ("theme", "\"default\"".to_string()),
                ("debug", "false".to_string()),
            ],
        );
        let fixed = std::fs::read_to_string(&path).unwrap();
        assert!(fixed.starts_with("theme = \"custom\""));
        assert!(fixed.contains("debug = false"));
        assert!(fixed.find("debug = false").unwrap() < fixed.find("[open_with]").unwrap());
        assert!(fixed.contains("png = \"feh\""));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn validates_superfile_config_bounds() {
        let c = Config::default();
        assert!(c.validate().is_ok());
        assert!(Config {
            file_preview_width: 1,
            ..Config::default()
        }
        .validate()
        .is_err());
        assert!(Config {
            sidebar_width: 4,
            ..Config::default()
        }
        .validate()
        .is_err());
        assert!(Config {
            border_top: "──".into(),
            ..Config::default()
        }
        .validate()
        .is_err());
        assert!(Config {
            border_top: "界".into(),
            ..Config::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn saves_open_with_default_and_keeps_other_keys() {
        let src = "theme = \"rose-pine\"\n\n[open_with]\npng = \"feh %f\"\n\n[other]\nx = 1\n";
        let updated = upsert_open_with(src, "jpg", "gimp %f");
        assert!(updated.contains("theme = \"rose-pine\""));
        assert!(updated.contains("png = \"feh %f\""));
        assert!(updated.contains("jpg = \"gimp %f\""));
        assert!(updated.find("jpg = ").unwrap() < updated.find("[other]").unwrap());
        let replaced = upsert_open_with(&updated, "png", "nsxiv %f");
        assert!(replaced.contains("png = \"nsxiv %f\""));
        assert!(!replaced.contains("feh"));
        let appended = upsert_open_with("theme = \"rose-pine\"\n", "mp4", "mpv");
        assert!(appended.contains("[open_with]\nmp4 = \"mpv\""));
    }

    #[test]
    fn compares_semver_tags() {
        assert!(semver_parts("v1.7.0") > semver_parts("1.6.1"));
        assert!(semver_parts("v1.6.1") == semver_parts("1.6.1"));
        assert!(semver_parts("v1.6.0") < semver_parts("1.6.1"));
        assert_eq!(json_string_field(r#"{"tag_name":"v2.0.0"}"#, "tag_name").as_deref(), Some("v2.0.0"));
    }

    #[test]
    fn missing_keys_fall_back_to_defaults() {
        let c = Config::from_map(&parse_simple("theme = \"rose-pine\""));
        assert_eq!(c.sidebar_width, 20);
        assert_eq!(c.editor, "");
        assert_eq!(c.border_top, "─");
        let t = Theme::from_map(&parse_simple("cursor = \"#112233\""));
        assert_eq!(t.cursor, "#112233");
        assert_eq!(t.correct, "#8ec07c");
    }
}
