use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Visual,
    Command,
    Search,
    Rename,
    Create,
    Shell,
    Filter,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Visual => "VISUAL",
            Mode::Command => "COMMAND",
            Mode::Search => "SEARCH",
            Mode::Rename => "RENAME",
            Mode::Create => "NEW",
            Mode::Shell => "SPF",
            Mode::Filter => "FILTER",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Up,
    Down,
    Top,
    Middle,
    Bottom,
    HalfUp,
    HalfDown,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Delete,
    Yank,
    Cut,
}

impl Op {
    fn label(self) -> &'static str {
        match self {
            Op::Delete => "d",
            Op::Yank => "y",
            Op::Cut => "x",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkPending {
    Set,
    Jump,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Move(Motion, u32),
    GotoLine(u32),
    Enter,
    Parent,
    VisualStart,
    VisualExit,
    SelectExtend(bool),
    Trash(u32, bool),
    Yank(u32, bool),
    Cut(u32, bool),
    Paste,
    Repeat,
    Undo,
    Redo,
    HistoryBack,
    HistoryForward,
    PreviewScroll(i32),
    SearchStart,
    SearchCommit(String),
    SearchCancel,
    FilterStart,
    FilterCommit(String),
    FilterCancel,
    SearchNext,
    SearchPrev,
    CommandStart,
    CommandCommit(String),
    CommandCancel,
    RenameStart,
    RenameCommit(String),
    RenameCancel,
    CreateStart,
    CreateCommit(String),
    CreateCancel,
    EditFile,
    EditDir,
    GotoHome,
    GotoConfig,
    GotoDownloads,
    GotoTmp,
    GotoRoot,
    GotoTrash,
    FollowLink,
    CopyPath,
    CopyDirPath,
    CopyName,
    CopyStem,
    CopyUrl,
    CopyDirUrl,
    CopyCwd,
    DeleteForever,
    Compress,
    Extract,
    ToggleFooter,
    PinDir,
    Help,
    NewPanel,
    ClosePanel,
    NextPanel,
    PrevPanel,
    ShellStart,
    ShellCommit(String),
    ShellCancel,
    SortName(bool),
    SortSize(bool),
    SortTime(bool),
    SortExt(bool),
    SortNatural(bool),
    ConfirmTyping,
    CancelTyping,
    FocusSidebar,
    FocusJobs,
    OpenSort,
    OpenMeta,
    QuitCd,
    SetMark(char),
    JumpMark(char),
    Fd,
    Zoxide,
    ToggleSelect,
    ToggleSelectAll,
    TogglePreview,
    SortReverse,
    ToggleHidden,
    Refresh,
    Quit,
    Nop,
}

/// A terminal key normalised for matching `hotkeys.toml` entries.
///
/// Shift is folded into the character case, so `A` and `shift+a` match the
/// same event whether or not the terminal reports the SHIFT modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeySig {
    pub code: KeyCode,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeySig {
    pub fn from_event(key: KeyEvent) -> Self {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let (code, shift) = match key.code {
            KeyCode::Char(c) if c.is_ascii_uppercase() => {
                (KeyCode::Char(c.to_ascii_lowercase()), true)
            }
            KeyCode::Char(c) => (KeyCode::Char(c), false),
            KeyCode::Tab | KeyCode::BackTab => (key.code, false),
            other => (other, key.modifiers.contains(KeyModifiers::SHIFT)),
        };
        Self {
            code,
            ctrl,
            alt,
            shift,
        }
    }

    pub fn parse(spec: &str) -> Option<Self> {
        let spec = spec.trim();
        if spec.is_empty() {
            return None;
        }
        let mut parts: Vec<&str> = spec.split('+').collect();
        let base = parts.pop()?;
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        for part in parts {
            match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "meta" => alt = true,
                "shift" => shift = true,
                _ => {}
            }
        }
        let mut code = match base.trim().to_ascii_lowercase().as_str() {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backtab" => KeyCode::BackTab,
            "space" => KeyCode::Char(' '),
            "backspace" => KeyCode::Backspace,
            "delete" | "del" => KeyCode::Delete,
            "insert" | "ins" => KeyCode::Insert,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdown" => KeyCode::PageDown,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            _ => {
                let base = base.trim();
                let mut chars = base.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                if c.is_ascii_uppercase() {
                    shift = true;
                    KeyCode::Char(c.to_ascii_lowercase())
                } else {
                    KeyCode::Char(c)
                }
            }
        };
        if code == KeyCode::Tab && shift {
            code = KeyCode::BackTab;
        }
        if code == KeyCode::BackTab {
            shift = false;
        }
        Some(Self {
            code,
            ctrl,
            alt,
            shift,
        })
    }
}

/// Map a `hotkeys.toml` action name onto our vim-oriented action set.
/// Unknown actions are ignored so new superfile options stay harmless.
pub fn hotkey_action(name: &str) -> Option<Action> {
    Some(match name {
        "confirm" => Action::Enter,
        "cd_quit" => Action::QuitCd,
        "quit" => Action::Quit,
        "list_up" => Action::Move(Motion::Up, 1),
        "list_down" => Action::Move(Motion::Down, 1),
        "page_up" => Action::Move(Motion::PageUp, 1),
        "page_down" => Action::Move(Motion::PageDown, 1),
        "close_file_panel" => Action::ClosePanel,
        "create_new_file_panel" | "split_file_panel" => Action::NewPanel,
        "next_file_panel" => Action::NextPanel,
        "previous_file_panel" => Action::PrevPanel,
        "toggle_file_preview_panel" => Action::TogglePreview,
        "open_sort_options_menu" => Action::OpenSort,
        "toggle_reverse_sort" => Action::SortReverse,
        "focus_on_sidebar" => Action::FocusSidebar,
        "focus_on_process_bar" => Action::FocusJobs,
        "focus_on_metadata" => Action::OpenMeta,
        "file_panel_item_create" => Action::CreateStart,
        "file_panel_item_rename" => Action::RenameStart,
        "copy_items" => Action::Yank(1, false),
        "cut_items" => Action::Cut(1, false),
        "delete_items" => Action::Trash(1, false),
        "paste_items" => Action::Paste,
        "permanently_delete_items" => Action::DeleteForever,
        "compress_file" => Action::Compress,
        "extract_file" => Action::Extract,
        "open_file_with_editor" => Action::EditFile,
        "open_current_directory_with_editor" => Action::EditDir,
        "pinned_directory" => Action::PinDir,
        "toggle_dot_file" => Action::ToggleHidden,
        "change_panel_mode" => Action::VisualStart,
        "open_help_menu" => Action::Help,
        "open_spf_prompt" => Action::ShellStart,
        "open_command_line" => Action::CommandStart,
        "search_bar" => Action::SearchStart,
        "open_zoxide" => Action::Zoxide,
        "find_file" => Action::Fd,
        "copy_path" => Action::CopyPath,
        "copy_present_working_directory" => Action::CopyCwd,
        "toggle_footer" => Action::ToggleFooter,
        "parent_directory" => Action::Parent,
        "file_panel_select_mode_items_select_down" => Action::SelectExtend(true),
        "file_panel_select_mode_items_select_up" => Action::SelectExtend(false),
        "file_panel_select_all_items" => Action::ToggleSelectAll,
        "history_back" => Action::HistoryBack,
        "history_forward" => Action::HistoryForward,
        "confirm_typing" => Action::ConfirmTyping,
        "cancel_typing" => Action::CancelTyping,
        _ => return None,
    })
}

pub struct Vim {
    pub mode: Mode,
    pub input: String,
    input_cursor: usize,
    input_fresh: bool,
    count: Option<u32>,
    op: Option<Op>,
    g_pending: bool,
    prefix: Option<char>,
    awaiting_register: bool,
    mark: Option<MarkPending>,
    pub register: Option<char>,
    command_history: Vec<String>,
    search_history: Vec<String>,
    history_index: Option<usize>,
}

impl Default for Vim {
    fn default() -> Self {
        Self::new()
    }
}

impl Vim {
    pub fn new() -> Self {
        Self {
            mode: Mode::Normal,
            input: String::new(),
            input_cursor: 0,
            input_fresh: false,
            count: None,
            op: None,
            g_pending: false,
            prefix: None,
            awaiting_register: false,
            mark: None,
            register: None,
            command_history: Vec::new(),
            search_history: Vec::new(),
            history_index: None,
        }
    }

    pub fn start_input(&mut self, mode: Mode, prefill: String) {
        self.mode = mode;
        self.input_fresh = !prefill.is_empty();
        self.input_cursor = prefill.len();
        self.input = prefill;
        self.reset_pending();
        self.history_index = match mode {
            Mode::Command => Some(self.command_history.len()),
            Mode::Search => Some(self.search_history.len()),
            _ => None,
        };
    }

    pub fn input_cursor(&self) -> usize {
        self.input_cursor
    }

    /// True while a count, operator, prefix, register or mark is being typed.
    pub fn pending(&self) -> bool {
        self.count.is_some()
            || self.op.is_some()
            || self.g_pending
            || self.prefix.is_some()
            || self.awaiting_register
            || self.mark.is_some()
    }

    pub fn is_input_mode(&self) -> bool {
        matches!(
            self.mode,
            Mode::Command
                | Mode::Search
                | Mode::Rename
                | Mode::Create
                | Mode::Shell
                | Mode::Filter
        )
    }

    pub fn pending_display(&self) -> String {        let mut s = String::new();
        if let Some(n) = self.count {
            s.push_str(&n.to_string());
        }
        if let Some(op) = self.op {
            s.push_str(op.label());
        }
        if self.g_pending {
            s.push('g');
        }
        if let Some(c) = self.prefix {
            s.push(c);
        }
        if self.awaiting_register {
            s.push('"');
        }
        s
    }

    fn reset_pending(&mut self) {
        self.count = None;
        self.op = None;
        self.g_pending = false;
        self.prefix = None;
        self.awaiting_register = false;
        self.mark = None;
    }

    pub fn clear_pending(&mut self) {
        self.reset_pending();
    }

    fn take_count(&mut self, default: u32) -> u32 {
        match self.count.take() {
            Some(0) | None => default,
            Some(n) => n,
        }
    }

    fn op_action(&self, op: Op, n: u32, up: bool) -> Action {
        match op {
            Op::Delete => Action::Trash(n, up),
            Op::Yank => Action::Yank(n, up),
            Op::Cut => Action::Cut(n, up),
        }
    }

    pub fn handle(&mut self, key: KeyEvent) -> Action {
        if matches!(
            self.mode,
            Mode::Command | Mode::Search | Mode::Rename | Mode::Create | Mode::Shell | Mode::Filter
        ) {
            return self.handle_input(key);
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if alt {
            return Action::Nop;
        }

        if key.code == KeyCode::Esc {
            let was_visual = self.mode == Mode::Visual;
            self.mode = Mode::Normal;
            self.reset_pending();
            return if was_visual {
                Action::VisualExit
            } else {
                Action::Nop
            };
        }

        if let Some(pending) = self.mark.take() {
            if let KeyCode::Char(c) = key.code {
                if c.is_ascii_lowercase() {
                    return match pending {
                        MarkPending::Set => Action::SetMark(c),
                        MarkPending::Jump => Action::JumpMark(c),
                    };
                }
            }
            self.reset_pending();
            return Action::Nop;
        }

        if self.awaiting_register {
            self.awaiting_register = false;
            if let KeyCode::Char(c) = key.code {
                if c.is_ascii_lowercase() {
                    self.register = Some(c);
                } else if c == '"' {
                    self.register = None;
                }
            }
            return Action::Nop;
        }

        if ctrl {
            let n = self.take_count(1);
            return match key.code {
                KeyCode::Char('d') => Action::Move(Motion::HalfDown, n),
                KeyCode::Char('u') => Action::Move(Motion::HalfUp, n),
                KeyCode::Char('f') => Action::Move(Motion::PageDown, n),
                KeyCode::Char('b') => Action::Move(Motion::PageUp, n),
                KeyCode::Char('l') => Action::Refresh,
                KeyCode::Char('r') => Action::Redo,
                KeyCode::Char('o') => Action::HistoryBack,
                KeyCode::Char('i') => Action::HistoryForward,
                KeyCode::Char('n') => Action::NewPanel,
                KeyCode::Char('w') => Action::ClosePanel,
                KeyCode::Char('j') => Action::Move(Motion::Down, 1),
                KeyCode::Char('k') => Action::Move(Motion::Up, 1),
                KeyCode::Char('c') => Action::Quit,
                KeyCode::Char('a') => Action::Compress,
                KeyCode::Char('e') => Action::Extract,
                KeyCode::Char('p') => Action::FocusJobs,
                _ => Action::Nop,
            };
        }

        // Count prefix.
        if let KeyCode::Char(c) = key.code {
            if c.is_ascii_digit() {
                if c == '0' && self.count.is_none() {
                    return Action::Nop;
                }
                let d = c.to_digit(10).unwrap_or(0);
                self.count = Some(
                    self.count
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(d),
                );
                return Action::Nop;
            }
        }

        if self.g_pending {
            self.g_pending = false;
            if key.code == KeyCode::Char('g') {
                if let Some(op) = self.op.take() {
                    self.count = None;
                    return self.op_action(op, u32::MAX, true);
                }
                let n = self.take_count(0);
                return if n == 0 {
                    Action::Move(Motion::Top, 1)
                } else {
                    Action::GotoLine(n)
                };
            }
            self.reset_pending();
            // Fall through: `g` followed by anything else is a no-op prefix.
        }

        // Yazi-style letter prefixes (g, c, ...).
        if let Some(prefix) = self.prefix.take() {
            return self.resolve_prefix(prefix, key);
        }

        // An operator is waiting for a motion (dd, d3j, dgg, dG, ...).
        if let Some(op) = self.op {
            if key.code == KeyCode::Char('g') {
                self.g_pending = true;
                return Action::Nop;
            }
            let n = self.take_count(1);
            let action = match key.code {
                KeyCode::Char('d') if op == Op::Delete => Some(self.op_action(op, n, false)),
                KeyCode::Char('y') if op == Op::Yank => Some(self.op_action(op, n, false)),
                KeyCode::Char('x') if op == Op::Cut => Some(self.op_action(op, n, false)),
                KeyCode::Char('j') | KeyCode::Down => {
                    Some(self.op_action(op, n.saturating_add(1), false))
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    Some(self.op_action(op, n.saturating_add(1), true))
                }
                KeyCode::Char('G') => Some(self.op_action(op, u32::MAX, false)),
                _ => None,
            };
            self.op = None;
            self.count = None;
            if let Some(action) = action {
                return action;
            }
            // Unsupported key cancels the operator and is processed normally,
            // so `:` or `/` still open input mode after a stray `d`/`y`/`x`.
        }

        if key.code == KeyCode::Char('G') {
            let n = self.count.take().unwrap_or(0);
            return Action::GotoLine(n);
        }

        if matches!(key.code, KeyCode::Down | KeyCode::Up)
            && key.modifiers.contains(KeyModifiers::SHIFT)
        {
            self.count = None;
            return Action::SelectExtend(key.code == KeyCode::Down);
        }

        let n = self.take_count(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => Action::Move(Motion::Down, n),
            KeyCode::Char('k') | KeyCode::Up => Action::Move(Motion::Up, n),
            KeyCode::Char('h') | KeyCode::Left => Action::Parent,
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => Action::Enter,
            KeyCode::Char('H') => Action::Move(Motion::Top, n),
            KeyCode::Char('M') => Action::Move(Motion::Middle, n),
            KeyCode::Char('L') => Action::Move(Motion::Bottom, n),
            KeyCode::PageUp => Action::Move(Motion::PageUp, n),
            KeyCode::PageDown => Action::Move(Motion::PageDown, n),
            KeyCode::Home => Action::Move(Motion::Top, n),
            KeyCode::End => Action::Move(Motion::Bottom, n),
            KeyCode::Char('g') => {
                self.prefix = Some('g');
                Action::Nop
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                if self.mode == Mode::Visual {
                    self.mode = Mode::Normal;
                    Action::VisualExit
                } else {
                    self.mode = Mode::Visual;
                    Action::VisualStart
                }
            }
            KeyCode::Char('d') => {
                if self.mode == Mode::Visual {
                    self.mode = Mode::Normal;
                    Action::Trash(0, false)
                } else {
                    self.op = Some(Op::Delete);
                    Action::Nop
                }
            }
            KeyCode::Char('y') => {
                if self.mode == Mode::Visual {
                    self.mode = Mode::Normal;
                    Action::Yank(0, false)
                } else {
                    self.op = Some(Op::Yank);
                    Action::Nop
                }
            }
            KeyCode::Char('x') => {
                if self.mode == Mode::Visual {
                    self.mode = Mode::Normal;
                    Action::Cut(0, false)
                } else {
                    self.op = Some(Op::Cut);
                    Action::Nop
                }
            }
            KeyCode::Char('p') => Action::Paste,
            KeyCode::Char('u') => Action::Undo,
            KeyCode::Char('a') if self.mode == Mode::Normal => {
                self.start_input(Mode::Create, String::new());
                Action::CreateStart
            }
            KeyCode::Char('e') if self.mode == Mode::Normal => Action::EditFile,
            KeyCode::Char('E') if self.mode == Mode::Normal => Action::EditDir,
            KeyCode::Char('c') if self.mode == Mode::Normal => {
                self.prefix = Some('c');
                Action::Nop
            }
            KeyCode::Char('t') if self.mode == Mode::Normal => {
                self.prefix = Some('t');
                Action::Nop
            }
            KeyCode::Char(',') if self.mode == Mode::Normal => {
                self.prefix = Some(',');
                Action::Nop
            }
            KeyCode::Char('r') => Action::RenameStart,
            KeyCode::Char('m') => {
                self.mark = Some(MarkPending::Set);
                Action::Nop
            }
            KeyCode::Char('\'') => {
                self.mark = Some(MarkPending::Jump);
                Action::Nop
            }
            KeyCode::Char('"') => {
                self.awaiting_register = true;
                Action::Nop
            }
            KeyCode::Char('/') => {
                self.start_input(Mode::Search, String::new());
                Action::SearchStart
            }
            KeyCode::Char(':') => {
                self.start_input(Mode::Command, String::new());
                Action::CommandStart
            }
            KeyCode::Char('n') => Action::SearchNext,
            KeyCode::Char('N') => Action::SearchPrev,
            KeyCode::Char('s') => Action::Fd,
            KeyCode::Char('z') => Action::Zoxide,
            KeyCode::Char(' ') => Action::ToggleSelect,
            KeyCode::Char('A') => Action::ToggleSelectAll,
            KeyCode::Char('f') => Action::TogglePreview,
            KeyCode::Char('o') => Action::OpenSort,
            KeyCode::Char('I') => Action::OpenMeta,
            KeyCode::Char('R') => Action::SortReverse,
            KeyCode::Char('.') if self.mode == Mode::Normal => Action::Repeat,
            KeyCode::Char('D') => {
                if self.mode == Mode::Visual {
                    self.mode = Mode::Normal;
                }
                Action::DeleteForever
            }
            KeyCode::Char('P') => Action::PinDir,
            KeyCode::Char('F') => Action::ToggleFooter,
            KeyCode::Char('S') => Action::FocusSidebar,
            KeyCode::Char('J') => {
                if self.mode == Mode::Visual {
                    Action::Move(Motion::Down, n)
                } else {
                    Action::PreviewScroll(5 * n as i32)
                }
            }
            KeyCode::Char('K') => {
                if self.mode == Mode::Visual {
                    Action::Move(Motion::Up, n)
                } else {
                    Action::PreviewScroll(-(5 * n as i32))
                }
            }
            KeyCode::Char('?') | KeyCode::Char('~') => Action::Help,
            KeyCode::Char('>') => {
                self.start_input(Mode::Shell, String::new());
                Action::ShellStart
            }
            KeyCode::Char('q') => Action::Quit,
            KeyCode::Char('Q') => Action::QuitCd,
            _ => Action::Nop,
        }
    }

    fn start_command_prefill(&mut self, prefill: &str) -> Action {
        self.start_input(Mode::Command, prefill.to_string());
        self.input_fresh = false;
        Action::CommandStart
    }

    fn resolve_prefix(&mut self, prefix: char, key: KeyEvent) -> Action {
        let KeyCode::Char(c) = key.code else {
            return Action::Nop;
        };
        match prefix {
            'g' => match c {
                'g' => {
                    let n = self.take_count(0);
                    if n == 0 {
                        Action::Move(Motion::Top, 1)
                    } else {
                        Action::GotoLine(n)
                    }
                }
                'h' => Action::GotoHome,
                'c' => Action::GotoConfig,
                'd' => Action::GotoDownloads,
                't' => Action::GotoTmp,
                'T' => Action::GotoTrash,
                'r' => Action::GotoRoot,
                'f' => Action::FollowLink,
                'o' | ' ' => self.start_command_prefill("cd "),
                '/' => Action::FilterStart,
                '.' => Action::ToggleHidden,
                _ => Action::Nop,
            },
            't' => match c {
                't' | 'n' => Action::NewPanel,
                'w' | 'c' => Action::ClosePanel,
                ']' | 'l' => Action::NextPanel,
                '[' | 'h' => Action::PrevPanel,
                _ => Action::Nop,
            },
            ',' => match c {
                'a' => Action::SortName(false),
                'A' => Action::SortName(true),
                's' => Action::SortSize(false),
                'S' => Action::SortSize(true),
                'm' => Action::SortTime(false),
                'M' => Action::SortTime(true),
                'e' => Action::SortExt(false),
                'E' => Action::SortExt(true),
                'n' => Action::SortNatural(false),
                'N' => Action::SortNatural(true),
                'r' => Action::SortReverse,
                _ => Action::Nop,
            },
            'c' => match c {
                'c' => Action::CopyPath,
                'd' => Action::CopyDirPath,
                'f' => Action::CopyName,
                'n' => Action::CopyStem,
                'C' => Action::CopyUrl,
                'D' => Action::CopyDirUrl,
                'w' => Action::CopyCwd,
                _ => Action::Nop,
            },
            _ => Action::Nop,
        }
    }

    fn handle_input(&mut self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Esc {
            let mode = self.mode;
            self.mode = Mode::Normal;
            self.input.clear();
            self.input_cursor = 0;
            self.input_fresh = false;
            return match mode {
                Mode::Command => Action::CommandCancel,
                Mode::Search => Action::SearchCancel,
                Mode::Rename => Action::RenameCancel,
                Mode::Create => Action::CreateCancel,
                Mode::Shell => Action::ShellCancel,
                Mode::Filter => Action::FilterCancel,
                _ => Action::Nop,
            };
        }
        if key.code == KeyCode::Enter {
            let text = self.input.clone();
            let mode = self.mode;
            self.mode = Mode::Normal;
            self.input.clear();
            self.input_cursor = 0;
            self.input_fresh = false;
            return match mode {
                Mode::Command => {
                    let text = text.trim().to_string();
                    if !text.is_empty() && self.command_history.last() != Some(&text) {
                        self.command_history.push(text.clone());
                    }
                    Action::CommandCommit(text)
                }
                Mode::Search => {
                    if !text.is_empty() && self.search_history.last() != Some(&text) {
                        self.search_history.push(text.clone());
                    }
                    Action::SearchCommit(text)
                }
                Mode::Rename => Action::RenameCommit(text),
                Mode::Create => Action::CreateCommit(text),
                Mode::Shell => Action::ShellCommit(text),
                Mode::Filter => Action::FilterCommit(text),
                _ => Action::Nop,
            }
        } else if !ctrl
            && self.input.is_empty()
            && matches!(
                (self.mode, key.code),
                (Mode::Command, KeyCode::Char('>')) | (Mode::Shell, KeyCode::Char(':'))
            )
        {
            let target = if self.mode == Mode::Command {
                Mode::Shell
            } else {
                Mode::Command
            };
            self.start_input(target, String::new());
            return Action::Nop;
        } else if matches!(key.code, KeyCode::Up | KeyCode::Down)
            && matches!(self.mode, Mode::Command | Mode::Search)
        {
            self.recall_history(key.code == KeyCode::Up);
            return Action::Nop;
        } else if ctrl {
            match key.code {
                KeyCode::Char('u') => self.delete_before_cursor(),
                KeyCode::Char('w') => self.delete_word_before_cursor(),
                KeyCode::Char('k') => {
                    self.input.truncate(self.input_cursor);
                    self.input_fresh = false;
                }
                KeyCode::Char('a') => {
                    self.input_cursor = 0;
                    self.input_fresh = false;
                }
                KeyCode::Char('e') => {
                    self.input_cursor = self.input.len();
                    self.input_fresh = false;
                }
                KeyCode::Char('c') => {
                    let mode = self.mode;
                    self.mode = Mode::Normal;
                    self.input.clear();
                    self.input_cursor = 0;
                    self.input_fresh = false;
                    return match mode {
                        Mode::Command => Action::CommandCancel,
                        Mode::Search => Action::SearchCancel,
                        Mode::Rename => Action::RenameCancel,
                        Mode::Create => Action::CreateCancel,
                        Mode::Shell => Action::ShellCancel,
                        Mode::Filter => Action::FilterCancel,
                        _ => Action::Nop,
                    };
                }
                _ => {}
            }
            return Action::Nop;
        }
        match key.code {
            KeyCode::Left => {
                self.input_cursor = self.prev_boundary(self.input_cursor);
                self.input_fresh = false;
            }
            KeyCode::Right => {
                self.input_cursor = self.next_boundary(self.input_cursor);
                self.input_fresh = false;
            }
            KeyCode::Home => {
                self.input_cursor = 0;
                self.input_fresh = false;
            }
            KeyCode::End => {
                self.input_cursor = self.input.len();
                self.input_fresh = false;
            }
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete_at_cursor(),
            KeyCode::Char(c) => self.insert_char(c),
            _ => {}
        }
        Action::Nop
    }

    fn prev_boundary(&self, i: usize) -> usize {
        if i == 0 {
            return 0;
        }
        self.input[..i]
            .char_indices()
            .last()
            .map(|(j, _)| j)
            .unwrap_or(0)
    }

    fn next_boundary(&self, i: usize) -> usize {
        if i >= self.input.len() {
            return self.input.len();
        }
        self.input[i..]
            .char_indices()
            .nth(1)
            .map(|(j, _)| i + j)
            .unwrap_or(self.input.len())
    }

    fn insert_char(&mut self, c: char) {
        if self.input_fresh {
            self.input.clear();
            self.input_cursor = 0;
            self.input_fresh = false;
        }
        self.input.insert(self.input_cursor, c);
        self.input_cursor += c.len_utf8();
    }

    fn backspace(&mut self) {
        self.input_fresh = false;
        if self.input_cursor == 0 {
            return;
        }
        let prev = self.prev_boundary(self.input_cursor);
        self.input.replace_range(prev..self.input_cursor, "");
        self.input_cursor = prev;
    }

    fn delete_at_cursor(&mut self) {
        self.input_fresh = false;
        if self.input_cursor >= self.input.len() {
            return;
        }
        let next = self.next_boundary(self.input_cursor);
        self.input.replace_range(self.input_cursor..next, "");
    }

    fn delete_before_cursor(&mut self) {
        self.input_fresh = false;
        self.input.replace_range(..self.input_cursor, "");
        self.input_cursor = 0;
    }

    fn delete_word_before_cursor(&mut self) {
        self.input_fresh = false;
        let mut i = self.input_cursor;
        while i > 0 {
            let prev = self.prev_boundary(i);
            if !self.input[prev..i].chars().all(char::is_whitespace) {
                break;
            }
            i = prev;
        }
        while i > 0 {
            let prev = self.prev_boundary(i);
            if self.input[prev..i].chars().all(char::is_whitespace) {
                break;
            }
            i = prev;
        }
        self.input.replace_range(i..self.input_cursor, "");
        self.input_cursor = i;
    }

    fn recall_history(&mut self, up: bool) {
        let (new_index, text) = {
            let list = match self.mode {
                Mode::Command => &self.command_history,
                Mode::Search => &self.search_history,
                _ => return,
            };
            if list.is_empty() {
                return;
            }
            let len = list.len();
            let mut index = self.history_index.unwrap_or(len);
            if up {
                index = index.saturating_sub(1);
            } else if index < len {
                index += 1;
            }
            (
                index,
                if index < len {
                    Some(list[index].clone())
                } else {
                    None
                },
            )
        };
        self.history_index = Some(new_index);
        self.input = text.unwrap_or_default();
        self.input_cursor = self.input.len();
        self.input_fresh = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn shift_arrows_extend_selection() {
        let mut vim = Vim::new();
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT);
        let up = KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(vim.handle(down), Action::SelectExtend(true));
        assert_eq!(vim.handle(up), Action::SelectExtend(false));
    }

    #[test]
    fn counts_apply_to_motion() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('3')), Action::Nop);
        assert_eq!(vim.handle(key('j')), Action::Move(Motion::Down, 3));
    }

    #[test]
    fn yazi_prefixes() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('h')), Action::GotoHome);
        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('d')), Action::GotoDownloads);
        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('t')), Action::GotoTmp);

        assert_eq!(vim.handle(key('c')), Action::Nop);
        assert_eq!(vim.handle(key('c')), Action::CopyPath);
        assert_eq!(vim.handle(key('c')), Action::Nop);
        assert_eq!(vim.handle(key('f')), Action::CopyName);

        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('.')), Action::ToggleHidden);

        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('/')), Action::FilterStart);
    }

    #[test]
    fn tab_and_sort_prefixes() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('t')), Action::Nop);
        assert_eq!(vim.handle(key('t')), Action::NewPanel);
        assert_eq!(vim.handle(key('t')), Action::Nop);
        assert_eq!(vim.handle(key('w')), Action::ClosePanel);

        assert_eq!(vim.handle(key(',')), Action::Nop);
        assert_eq!(vim.handle(key('m')), Action::SortTime(false));
        assert_eq!(vim.handle(key(',')), Action::Nop);
        assert_eq!(vim.handle(key('S')), Action::SortSize(true));
    }

    #[test]
    fn gg_and_g() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('g')), Action::Move(Motion::Top, 1));
        assert_eq!(vim.handle(key('G')), Action::GotoLine(0));
        assert_eq!(vim.handle(key('4')), Action::Nop);
        assert_eq!(vim.handle(key('G')), Action::GotoLine(4));
    }

    #[test]
    fn dd_and_yj() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('d')), Action::Nop);
        assert_eq!(vim.handle(key('d')), Action::Trash(1, false));

        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('y')), Action::Nop);
        assert_eq!(vim.handle(key('2')), Action::Nop);
        assert_eq!(vim.handle(key('j')), Action::Yank(3, false));
    }

    #[test]
    fn delete_to_top_and_bottom() {
        let mut vim = Vim::new();
        vim.handle(key('d'));
        assert_eq!(vim.handle(key('G')), Action::Trash(u32::MAX, false));

        let mut vim = Vim::new();
        vim.handle(key('d'));
        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('g')), Action::Trash(u32::MAX, true));
    }

    #[test]
    fn select_all_key() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('A')), Action::ToggleSelectAll);
    }

    #[test]
    fn dot_repeats_and_g_dot_toggles_hidden() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('.')), Action::Repeat);
        assert_eq!(vim.handle(key('g')), Action::Nop);
        assert_eq!(vim.handle(key('.')), Action::ToggleHidden);
    }

    #[test]
    fn empty_prompt_switches_between_shell_and_spf() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key(':')), Action::CommandStart);
        assert_eq!(vim.mode, Mode::Command);
        assert_eq!(vim.handle(key('>')), Action::Nop);
        assert_eq!(vim.mode, Mode::Shell);
        assert_eq!(vim.input, "");
        assert_eq!(vim.handle(key(':')), Action::Nop);
        assert_eq!(vim.mode, Mode::Command);
        vim.handle(key('a'));
        vim.handle(key('>'));
        assert_eq!(vim.mode, Mode::Command);
        assert_eq!(vim.input, "a>");
    }

    #[test]
    fn visual_select_all_and_delete_exit() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('v')), Action::VisualStart);
        assert_eq!(vim.handle(key('A')), Action::ToggleSelectAll);
        assert_eq!(vim.handle(key('D')), Action::DeleteForever);
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn visual_yank() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('v')), Action::VisualStart);
        assert_eq!(vim.mode, Mode::Visual);
        assert_eq!(vim.handle(key('y')), Action::Yank(0, false));
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn ctrl_j_and_k_are_movements() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(ctrl('j')), Action::Move(Motion::Down, 1));
        assert_eq!(vim.handle(ctrl('k')), Action::Move(Motion::Up, 1));
    }

    #[test]
    fn command_input() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key(':')), Action::CommandStart);
        assert_eq!(vim.mode, Mode::Command);
        assert_eq!(vim.handle(key('q')), Action::Nop);
        assert_eq!(
            vim.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::CommandCommit("q".into())
        );
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn create_prompt() {
        let mut vim = Vim::new();
        assert_eq!(vim.handle(key('a')), Action::CreateStart);
        assert_eq!(vim.mode, Mode::Create);
        for c in "new.txt".chars() {
            vim.handle(key(c));
        }
        assert_eq!(
            vim.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::CreateCommit("new.txt".into())
        );
        assert_eq!(vim.mode, Mode::Normal);
    }

    #[test]
    fn command_line_editing() {
        let mut vim = Vim::new();
        vim.handle(key(':'));
        for c in "abc".chars() {
            vim.handle(key(c));
        }
        assert_eq!(vim.input, "abc");
        vim.handle(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        vim.handle(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        vim.handle(key('X'));
        assert_eq!(vim.input, "aXbc");
        vim.handle(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        vim.handle(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        assert_eq!(vim.input, "Xbc");
        vim.handle(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        vim.handle(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(vim.input, "Xb");
        vim.handle(ctrl('w'));
        assert_eq!(vim.input, "");
        assert_eq!(vim.input_cursor(), 0);
    }

    #[test]
    fn rename_prefill_replaces_until_cursor_moves() {
        let mut vim = Vim::new();
        vim.start_input(Mode::Rename, "old".into());
        vim.handle(key('n'));
        assert_eq!(vim.input, "n");

        vim.start_input(Mode::Rename, "abc".into());
        vim.handle(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        vim.handle(key('X'));
        assert_eq!(vim.input, "abXc");
    }
    #[test]
    fn parses_hotkey_specs() {
        let sig = KeySig::parse("ctrl+c").unwrap();
        assert_eq!(sig.code, KeyCode::Char('c'));
        assert!(sig.ctrl && !sig.shift);
        assert_eq!(
            sig,
            KeySig::from_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
        );

        let sig = KeySig::parse("Q").unwrap();
        assert_eq!(sig.code, KeyCode::Char('q'));
        assert!(sig.shift);
        assert_eq!(
            sig,
            KeySig::from_event(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT))
        );

        let sig = KeySig::parse("shift+tab").unwrap();
        assert_eq!(sig.code, KeyCode::BackTab);
        assert_eq!(
            sig,
            KeySig::from_event(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT))
        );

        assert_eq!(KeySig::parse("pgdown").unwrap().code, KeyCode::PageDown);
        assert_eq!(KeySig::parse("").unwrap_or(sig).code, KeyCode::BackTab);
    }

    #[test]
    fn maps_superfile_hotkey_names() {
        assert_eq!(hotkey_action("paste_items"), Some(Action::Paste));
        assert_eq!(hotkey_action("split_file_panel"), Some(Action::NewPanel));
        assert_eq!(hotkey_action("toggle_footer"), Some(Action::ToggleFooter));
        assert_eq!(hotkey_action("no_such_action"), None);
    }

}
