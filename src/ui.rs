use crate::app::{App, PreviewKind, SidebarRow};
use crate::fs::{self, Entry};
use crate::modal::Modal;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const DIR_ICON: &str = "\u{f07b}";
const LINK_DIR_ICON: &str = "\u{f482}";
const LINK_FILE_ICON: &str = "\u{f481}";
const FILE_ICON: &str = "\u{f15b}";
const SEARCH_ICON: &str = "\u{e68f}";

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

fn icon_for(entry: &Entry, pal: &crate::config::Palette, nerdfont: bool) -> (&'static str, Color) {
    if !nerdfont {
        return ("", pal.panel_fg);
    }
    if entry.is_symlink {
        return if entry.is_dir {
            (LINK_DIR_ICON, pal.top_path)
        } else {
            (LINK_FILE_ICON, pal.panel_fg)
        };
    }
    if entry.is_dir {
        let special = match entry.name.as_str() {
            ".git" => Some(("\u{e5fb}", rgb(241, 78, 50))),
            ".github" => Some(("\u{e5fd}", rgb(200, 200, 200))),
            ".config" | "config" => Some(("\u{e5fc}", rgb(255, 184, 108))),
            ".vscode" => Some(("\u{e70c}", rgb(0, 122, 204))),
            ".vim" => Some(("\u{e62b}", rgb(1, 152, 51))),
            "node_modules" => Some(("\u{e5fa}", rgb(203, 56, 55))),
            "Downloads" => Some(("\u{f03d4}", pal.dir_icon)),
            "Documents" => Some(("\u{f0219}", pal.dir_icon)),
            "Pictures" => Some(("\u{f02e9}", pal.dir_icon)),
            "Videos" => Some(("\u{f0381}", pal.dir_icon)),
            "Music" => Some(("\u{266c}", pal.dir_icon)),
            _ => None,
        };
        return special.unwrap_or((DIR_ICON, pal.dir_icon));
    }
    let ext = entry
        .path
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rs" => ("\u{e7a8}", rgb(243, 156, 18)),
        "go" => ("\u{e627}", rgb(110, 216, 229)),
        "py" => ("\u{e606}", rgb(52, 152, 219)),
        "js" | "mjs" | "cjs" => ("\u{e781}", rgb(243, 156, 18)),
        "jsx" => ("\u{e7ba}", rgb(230, 126, 34)),
        "ts" => ("\u{f06e6}", rgb(41, 128, 185)),
        "tsx" => ("\u{e7ba}", rgb(41, 128, 185)),
        "json" => ("\u{e60b}", rgb(241, 196, 15)),
        "toml" => ("\u{f016a}", rgb(243, 156, 18)),
        "yaml" | "yml" => ("\u{e601}", rgb(243, 156, 18)),
        "md" => ("\u{f48a}", rgb(127, 140, 141)),
        "txt" => ("\u{f15c}", rgb(127, 140, 141)),
        "pdf" => ("\u{f1c1}", rgb(211, 84, 0)),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" => {
            ("\u{f1c5}", rgb(155, 89, 182))
        }
        "mp4" | "mkv" | "webm" | "mov" | "avi" => ("\u{f1c8}", rgb(231, 76, 60)),
        "mp3" | "wav" | "flac" | "ogg" => ("\u{f1c7}", rgb(52, 152, 219)),
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" => ("\u{f410}", rgb(231, 76, 60)),
        "sh" | "bash" | "zsh" | "fish" => ("\u{e795}", rgb(46, 204, 113)),
        "lock" => ("\u{f023}", rgb(241, 196, 15)),
        "html" | "htm" => ("\u{f13b}", rgb(230, 126, 34)),
        "css" | "scss" | "sass" => ("\u{f13c}", rgb(45, 83, 229)),
        "lua" => ("\u{e620}", rgb(231, 76, 60)),
        "c" => ("\u{e649}", rgb(1, 136, 210)),
        "cpp" | "cc" | "cxx" | "hpp" => ("\u{e646}", rgb(1, 136, 210)),
        "h" => ("\u{f0fd}", rgb(52, 152, 219)),
        "java" => ("\u{e738}", rgb(230, 126, 34)),
        _ => (FILE_ICON, pal.panel_fg),
    }
}

fn str_width(s: &str) -> usize {
    s.width()
}

fn highlight_name(
    name: &str,
    query: &str,
    base: Style,
    hi: Style,
) -> Vec<Span<'static>> {
    let chars: Vec<char> = name.chars().collect();
    let lower: Vec<char> = name.to_lowercase().chars().collect();
    let q: Vec<char> = query.to_lowercase().chars().collect();
    if q.is_empty() || lower.len() != chars.len() {
        return vec![Span::styled(name.to_string(), base)];
    }
    let is_match = |i: usize| i + q.len() <= lower.len() && lower[i..i + q.len()] == q[..];
    let mut spans = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if is_match(i) {
            let end = i + q.len();
            spans.push(Span::styled(chars[i..end].iter().collect::<String>(), hi));
            i = end;
        } else {
            let start = i;
            i += 1;
            while i < chars.len() && !is_match(i) {
                i += 1;
            }
            spans.push(Span::styled(
                chars[start..i].iter().collect::<String>(),
                base,
            ));
        }
    }
    spans
}

fn visible_input(input: &str, cursor: usize, budget: usize) -> (String, usize) {
    if budget == 0 {
        return (String::new(), 0);
    }
    let cursor = cursor.min(input.len());
    if str_width(input) <= budget {
        let col = input.get(..cursor).map(str_width).unwrap_or(0);
        return (input.to_string(), col);
    }
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let cidx = chars
        .iter()
        .position(|&(i, _)| i >= cursor)
        .unwrap_or(chars.len());
    let mut start = cidx;
    let mut w = 0;
    while start > 0 {
        let cw = chars[start - 1].1.to_string().width();
        if w + cw > budget - 1 {
            break;
        }
        w += cw;
        start -= 1;
    }
    let start_byte = chars.get(start).map(|&(i, _)| i).unwrap_or(input.len());
    let mut out = String::new();
    let mut used = 0;
    for &(_, ch) in &chars[start..] {
        let cw = ch.to_string().width();
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    let cursor_col = input.get(start_byte..cursor).map(str_width).unwrap_or(0);
    (out, cursor_col)
}

/// Keep the first `width` display columns of a styled line.
fn styled_prefix(line: &Line<'static>, width: usize) -> Line<'static> {
    let mut used = 0usize;
    let mut spans: Vec<Span<'static>> = Vec::new();
    for span in &line.spans {
        if used >= width {
            break;
        }
        let mut text = String::new();
        for ch in span.content.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + w > width {
                break;
            }
            used += w;
            text.push(ch);
        }
        if !text.is_empty() {
            spans.push(Span::styled(text, span.style));
        }
    }
    Line::from(spans)
}

fn truncate_end(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if str_width(s) <= width {
        return s.to_string();
    }
    if width <= 3 {
        return ".".repeat(width);
    }
    let budget = width - 3;
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let w = ch.to_string().width();
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str("...");
    out
}

fn truncate_start(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if str_width(s) <= width {
        return s.to_string();
    }
    if width <= 3 {
        return ".".repeat(width);
    }
    let budget = width - 3;
    let mut chars: Vec<char> = Vec::new();
    let mut used = 0;
    for ch in s.chars().rev() {
        let w = ch.to_string().width();
        if used + w > budget {
            break;
        }
        chars.push(ch);
        used += w;
    }
    chars.reverse();
    format!("...{}", chars.into_iter().collect::<String>())
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let pal = app.palette;
    frame.render_widget(
        Block::default().style(Style::default().bg(pal.bg).fg(pal.fg)),
        area,
    );
    if area.height < 4 || area.width < 20 {
        return;
    }

    let jobs_h = app.jobs.len().min(4) as u16;
    let info_h = if app.cfg.show_panel_footer_info && area.height > 8 {
        1
    } else {
        0
    };
    let chunks = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(jobs_h),
        Constraint::Length(info_h),
        Constraint::Length(1),
    ])
    .split(area);
    let body = chunks[0];
    let jobs = chunks[1];
    let info = chunks[2];
    let status = chunks[3];

    let mut content_area = body;
    if app.cfg.sidebar_width > 0 && body.width >= 64 {
        let sidebar_w = (app.cfg.sidebar_width + 2).min(body.width / 3).max(7);
        let cols = Layout::horizontal([Constraint::Length(sidebar_w), Constraint::Min(10)]).split(body);
        draw_sidebar(frame, app, cols[0]);
        content_area = cols[1];
    }

    if app.preview_open && content_area.width >= 40 {
        let cols = if app.cfg.file_preview_width == 0 {
            // Superfile: 0 means the preview is as wide as the file panel.
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(content_area)
        } else {
            let ratio = app.cfg.file_preview_width.clamp(2, 10);
            let preview_w = (content_area.width / ratio)
                .max(15)
                .min(content_area.width.saturating_sub(20));
            Layout::horizontal([Constraint::Min(20), Constraint::Length(preview_w)])
                .split(content_area)
        };
        draw_panels(frame, app, cols[0]);
        draw_preview(frame, app, cols[1]);
    } else {
        draw_panels(frame, app, content_area);
    }

    draw_status(frame, app, status);
    if jobs_h > 0 {
        draw_jobs(frame, app, jobs);
    }
    if info_h > 0 {
        draw_footer_info(frame, app, info);
    }

    if app.modal.is_some() {
        draw_modal(frame, app, area);
    }
    if app.quit_prompt() {
        draw_quit_confirm(frame, app, area);
    }
    if let Some((permanent, count)) = app.delete_prompt() {
        draw_delete_confirm(frame, app, area, permanent, count);
    }
    if let Some((old, new)) = app.rename_prompt() {
        draw_rename_confirm(frame, app, area, &old, &new);
    }
}

fn draw_rename_confirm(frame: &mut Frame, app: &App, area: Rect, old: &str, new: &str) {
    if area.width < 30 || area.height < 8 {
        return;
    }
    let pal = app.palette;
    let width = 66u16.min(area.width.saturating_sub(4));
    let height = 9u16.min(area.height.saturating_sub(2));
    let popup = Rect::new(
        (area.width.saturating_sub(width)) / 2,
        (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.error))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg))
        .title(Line::from(Span::styled(
            " Overwrite? ",
            Style::default().fg(pal.error).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 2 {
        return;
    }
    let lines = vec![
        Line::from(Span::styled(
            " There is already a file or directory with that name",
            Style::default().fg(pal.modal_fg),
        )),
        Line::from(Span::styled(
            " This operation will override the existing file",
            Style::default().fg(pal.modal_fg),
        )),
        Line::from(Span::styled(
            format!(" {old} -> {new}"),
            Style::default().fg(pal.modal_fg),
        )),
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                " (enter) Confirm ",
                Style::default()
                    .fg(pal.modal_confirm_fg)
                    .bg(pal.modal_confirm_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                " (esc) Cancel ",
                Style::default()
                    .fg(pal.modal_cancel_fg)
                    .bg(pal.modal_cancel_bg),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        inner,
    );
}

fn draw_delete_confirm(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    permanent: bool,
    count: usize,
) {
    if area.width < 30 || area.height < 8 {
        return;
    }
    let pal = app.palette;
    let width = 78u16.min(area.width.saturating_sub(4));
    let height = 9u16.min(area.height.saturating_sub(2));
    let popup = Rect::new(
        (area.width.saturating_sub(width)) / 2,
        (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let title = if permanent {
        " Are you sure you want to completely delete "
    } else {
        " Are you sure you want to move this to trash can "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.error))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg))
        .title(Line::from(Span::styled(
            title,
            Style::default().fg(pal.error).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 2 {
        return;
    }
    let detail = if permanent {
        " This operation cannot be undone and your data will be completely lost."
    } else {
        " This operation will move file or directory to trash can."
    };
    let lines = vec![
        Line::from(Span::styled(detail, Style::default().fg(pal.modal_fg))),
        Line::from(Span::styled(
            format!(" {count} item(s) selected."),
            Style::default().fg(pal.modal_fg),
        )),
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                " (enter) Confirm ",
                Style::default()
                    .fg(pal.modal_confirm_fg)
                    .bg(pal.modal_confirm_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                " (esc) Cancel ",
                Style::default()
                    .fg(pal.modal_cancel_fg)
                    .bg(pal.modal_cancel_bg),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        inner,
    );
}

fn draw_quit_confirm(frame: &mut Frame, app: &App, area: Rect) {
    if area.width < 30 || area.height < 8 {
        return;
    }
    let pal = app.palette;
    let width = 58u16.min(area.width.saturating_sub(4));
    let height = 9u16.min(area.height.saturating_sub(2));
    let popup = Rect::new(
        (area.width.saturating_sub(width)) / 2,
        (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.error))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg))
        .title(Line::from(Span::styled(
            " Quit? ",
            Style::default().fg(pal.error).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 2 {
        return;
    }
    let running = app.jobs.len();
    let status = if running == 0 {
        " All background processes finished.".to_string()
    } else {
        format!(
            " {running} background process{} still running.",
            if running == 1 { "" } else { "es" }
        )
    };
    let lines = vec![
        Line::from(Span::styled(status, Style::default().fg(pal.modal_fg))),
        Line::from(Span::styled(
            " Quit anyway?",
            Style::default().fg(pal.modal_fg),
        )),
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                " (y) Quit ",
                Style::default()
                    .fg(pal.modal_confirm_fg)
                    .bg(pal.modal_confirm_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                " (n) Cancel ",
                Style::default()
                    .fg(pal.modal_cancel_fg)
                    .bg(pal.modal_cancel_bg),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        inner,
    );
}

fn panel_title(app: &App, width: u16, idx: usize) -> Line<'static> {
    let pal = app.palette;
    let path = app.panels[idx].cwd.display().to_string();
    let available = width.saturating_sub(6) as usize;
    let mut spans = Vec::new();
    if app.cfg.nerdfont {
        spans.push(Span::styled(
            format!(" {} ", DIR_ICON),
            Style::default().fg(pal.top_dir_icon),
        ));
    } else {
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        truncate_start(&path, available),
        Style::default().fg(pal.top_path),
    ));
    Line::from(spans)
}

fn draw_panels(frame: &mut Frame, app: &mut App, area: Rect) {
    let n = app.panels.len();
    if n <= 1 {
        draw_panel(frame, app, area, 0);
        return;
    }
    let visible = n.min((area.width / 16).max(1) as usize);
    let start = if app.active >= visible {
        app.active + 1 - visible
    } else {
        0
    };
    let widths = vec![Constraint::Ratio(1, visible as u32); visible];
    let cols = Layout::horizontal(widths).split(area);
    for (slot, col) in cols.iter().enumerate() {
        let idx = start + slot;
        if idx < n {
            draw_panel(frame, app, *col, idx);
        }
    }
}

#[derive(Clone, Copy)]
enum ExtraCol {
    Size,
    Time,
    Perms,
}

impl ExtraCol {
    fn width(self) -> usize {
        match self {
            ExtraCol::Size => 15,
            ExtraCol::Time => 18,
            ExtraCol::Perms => 12,
        }
    }

    fn header(self) -> &'static str {
        match self {
            ExtraCol::Size => "Size",
            ExtraCol::Time => "Modify time",
            ExtraCol::Perms => "Permission",
        }
    }

    fn value(self, entry: &Entry, si: bool) -> String {
        match self {
            ExtraCol::Size if entry.is_dir => "dir".to_string(),
            ExtraCol::Size => fs::human_size_with(entry.size, si),
            ExtraCol::Time => entry
                .modified
                .map(fs::format_system_time)
                .unwrap_or_default(),
            ExtraCol::Perms => fs::mode_string(entry.mode),
        }
    }
}

fn panel_columns(app: &App, width: u16) -> Vec<ExtraCol> {
    let count = app.cfg.file_panel_extra_columns.min(3) as usize;
    if count == 0 || width < 24 {
        return Vec::new();
    }
    let content = width as usize;
    let ratio = app.cfg.file_panel_name_percent.clamp(25, 100) as usize;
    let min_name = content * ratio / 100;
    let mut name = content;
    let mut cols = Vec::new();
    for col in [ExtraCol::Size, ExtraCol::Time, ExtraCol::Perms]
        .into_iter()
        .take(count)
    {
        let need = col.width() + 2;
        if name.saturating_sub(need) > min_name {
            name -= need;
            cols.push(col);
        } else {
            break;
        }
    }
    cols
}

fn draw_panel(frame: &mut Frame, app: &mut App, area: Rect, idx: usize) {
    let pal = app.palette;
    let active = idx == app.active;
    let search = if active {
        app.search_query.clone()
    } else {
        None
    };
    let border_color = if active {
        pal.panel_border_active
    } else {
        pal.panel_border
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(pal.panel_bg).fg(pal.panel_fg))
        .title(panel_title(app, area.width, idx));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let filter_bar = {
        let text = if active && app.vim.mode == crate::vim::Mode::Filter {
            app.vim.input.as_str()
        } else {
            app.panels[idx].filter.as_str()
        };
        let show = !text.is_empty() || (active && app.vim.mode == crate::vim::Mode::Filter);
        if show && inner.height > 2 {
            Some((text.to_string(), active && app.vim.mode == crate::vim::Mode::Filter))
        } else {
            None
        }
    };
    let bar_h = usize::from(filter_bar.is_some());
    let columns = panel_columns(app, inner.width);
    let list_h = (inner.height as usize).saturating_sub(bar_h);
    let header_h = if columns.is_empty() || list_h == 0 { 0 } else { 1 };
    let entries_h = list_h.saturating_sub(header_h);

    {
        let panel = &mut app.panels[idx];
        panel.view_height = entries_h.max(1);
        if entries_h > 0 {
            if panel.cursor < panel.offset {
                panel.offset = panel.cursor;
            }
            if panel.cursor >= panel.offset + entries_h {
                panel.offset = panel.cursor + 1 - entries_h;
            }
            let max_off = panel.entries.len().saturating_sub(entries_h);
            if panel.offset > max_off {
                panel.offset = max_off;
            }
        }
    }

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let select_icons =
        app.cfg.show_select_icons && app.cfg.nerdfont && !app.panels[idx].selected.is_empty();
    let prefix_w = if app.cfg.nerdfont { 3 } else { 1 } + if select_icons { 2 } else { 0 };
    let extra_total: usize = columns.iter().map(|c| c.width() + 2).sum();
    let name_width = (inner.width as usize).saturating_sub(prefix_w + extra_total);
    let panel = &app.panels[idx];

    if let Some((text, typing)) = &filter_bar {
        let mut spans = vec![
            Span::styled(" /", Style::default().fg(pal.hint)),
            Span::styled(text.clone(), Style::default().fg(pal.correct)),
        ];
        if *typing {
            spans.push(Span::styled("\u{2588}", Style::default().fg(pal.cursor)));
        }
        let line = Line::from(spans);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(pal.panel_bg)),
            Rect {
                x: inner.x,
                y: inner.y,
                width: inner.width,
                height: 1,
            },
        );
    }

    if header_h == 1 {
        let mut head = String::new();
        head.push_str(&" ".repeat(prefix_w));
        head.push_str("Name");
        let used = 4usize;
        if name_width > used {
            head.push_str(&" ".repeat(name_width - used));
        }
        for col in &columns {
            head.push_str("  ");
            head.push_str(&format!("{:>width$}", col.header(), width = col.width()));
        }
        let line = Line::from(Span::styled(
            truncate_end(&head, inner.width as usize),
            Style::default().fg(pal.sidebar_title).bg(pal.panel_bg),
        ));
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(pal.panel_bg)),
            Rect {
                x: inner.x,
                y: inner.y + bar_h as u16,
                width: inner.width,
                height: 1,
            },
        );
    }

    let list_area = Rect {
        x: inner.x,
        y: inner.y + (bar_h + header_h) as u16,
        width: inner.width,
        height: entries_h as u16,
    };

    if panel.entries.is_empty() {
        let text = panel
            .error
            .clone()
            .unwrap_or_else(|| "empty".to_string());
        let line = Line::from(Span::styled(
            format!(" {}", truncate_end(&text, inner.width.saturating_sub(1) as usize)),
            Style::default().fg(pal.cancel),
        ));
        frame.render_widget(Paragraph::new(line).style(Style::default().bg(pal.panel_bg)), list_area);
    } else if entries_h > 0 {
        let end = (panel.offset + entries_h).min(panel.entries.len());
        let mut lines: Vec<Line> = Vec::with_capacity(end.saturating_sub(panel.offset));
        for i in panel.offset..end {
            let entry = &panel.entries[i];
            let (icon, icon_color) = icon_for(entry, &pal, app.cfg.nerdfont);
            let is_cursor = i == panel.cursor;
            let is_selected = panel.selected.contains(&entry.path);
            let mut style = Style::default().fg(pal.panel_fg).bg(pal.panel_bg);
            if is_selected {
                style = style.fg(pal.correct);
            }
            if is_cursor {
                style = Style::default()
                    .fg(pal.item_selected_fg)
                    .bg(pal.item_selected_bg)
                    .add_modifier(Modifier::BOLD);
            }
            let mut spans = vec![Span::raw(" ")];
            if app.cfg.nerdfont {
                spans.push(Span::styled(
                    icon,
                    Style::default().fg(icon_color).bg(style.bg.unwrap_or(pal.panel_bg)),
                ));
                spans.push(Span::raw(" "));
            }
            if select_icons {
                let mark = if is_selected {
                    "\u{f0856}"
                } else {
                    "\u{f0131}"
                };
                spans.push(Span::styled(
                    format!("{mark} "),
                    Style::default().fg(pal.correct).bg(style.bg.unwrap_or(pal.panel_bg)),
                ));
            }
            match &search {
                Some(q) if !q.is_empty() => {
                    let hi = style.fg(pal.sidebar_sel_fg).add_modifier(Modifier::BOLD);
                    spans.extend(highlight_name(&entry.name, q, style, hi));
                }
                _ => spans.push(Span::styled(truncate_end(&entry.name, name_width), style)),
            }
            let used = if search.as_ref().is_some_and(|q| !q.is_empty()) {
                name_width
            } else {
                str_width(&truncate_end(&entry.name, name_width))
            };
            if used < name_width {
                spans.push(Span::raw(" ".repeat(name_width - used)));
            }
            for col in &columns {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(
                    format!("{:>width$}", col.value(entry, app.cfg.file_size_use_si), width = col.width()),
                    style,
                ));
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(pal.panel_bg)),
            list_area,
        );
    }

    // Superfile renders sort/mode/cursor information inside the bottom border.
    if area.height >= 3 {
        let mode = if app.vim.mode == crate::vim::Mode::Visual {
            ("\u{f0c8}", "Visual".to_string())
        } else if !panel.selected.is_empty() {
            ("\u{f01bd}", format!("Select ({})", panel.selected.len()))
        } else {
            ("\u{f0208}", "Browser".to_string())
        };
        let len = panel.entries.len();
        let cursor = format!(
            "{}/{}",
            if len == 0 { 0 } else { panel.cursor + 1 },
            len
        );
        let info = if app.cfg.show_panel_footer_info {
            let sort = match panel.sort {
                fs::SortKey::Name => "Name",
                fs::SortKey::Size => "Size",
                fs::SortKey::Time => "Date",
                fs::SortKey::Ext => "Type",
                fs::SortKey::Natural => "Natural",
            };
            let arrow = if panel.reverse {
                if app.cfg.nerdfont { "\u{f0dd}" } else { "v" }
            } else if app.cfg.nerdfont {
                "\u{f0de}"
            } else {
                "^"
            };
            if app.cfg.nerdfont {
                format!(" {arrow} {sort}  {} {}  {cursor} ", mode.0, mode.1)
            } else {
                format!(" {arrow} {sort}  {}  {cursor} ", mode.1)
            }
        } else {
            format!(" {cursor} ")
        };
        let max_w = area.width.saturating_sub(2) as usize;
        let info = truncate_end(&info, max_w);
        let width = str_width(&info) as u16;
        if width > 0 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    info,
                    Style::default().fg(pal.footer_fg).bg(pal.panel_bg),
                )))
                .alignment(Alignment::Right)
                .style(Style::default().bg(pal.panel_bg)),
                Rect {
                    x: area.x + 1,
                    y: area.y + area.height - 1,
                    width: area.width.saturating_sub(2),
                    height: 1,
                },
            );
        }
    }
}

fn draw_preview(frame: &mut Frame, app: &mut App, area: Rect) {
    let pal = app.palette;
    let borders = if app.cfg.enable_file_preview_border {
        Borders::ALL
    } else {
        Borders::LEFT
    };
    let block = Block::default()
        .borders(borders)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.panel_border))
        .style(Style::default().bg(pal.panel_bg).fg(pal.panel_fg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let content = if !app.cfg.enable_file_preview_border && inner.height > 1 {
        Rect {
            x: inner.x,
            y: inner.y + 1,
            width: inner.width,
            height: inner.height - 1,
        }
    } else {
        inner
    };
    let width = content.width.saturating_sub(1) as usize;
    app.preview_view_height = content.height as usize;
    app.preview_view_width = content.width as usize;
    let offset = app.preview_offset;
    let height = content.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    match &app.preview.kind {
        PreviewKind::None => {
            lines.push(Line::from(Span::styled(
                " no preview",
                Style::default().fg(pal.cancel),
            )));
        }
        PreviewKind::Text(text) => {
            for line in text.iter().skip(offset).take(height) {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(styled_prefix(line, width).spans);
                lines.push(Line::from(spans));
            }
        }
        PreviewKind::Info(info) => {
            for line in info.iter().skip(offset).take(height) {
                lines.push(Line::from(Span::styled(
                    format!(" {}", truncate_end(line, width)),
                    Style::default().fg(pal.footer_fg),
                )));
            }
        }
        PreviewKind::Image { info, art } => {
            if art.is_empty() {
                for line in info.lines().skip(offset).take(height) {
                    lines.push(Line::from(Span::styled(
                        format!(" {}", truncate_end(line, width)),
                        Style::default().fg(pal.panel_fg),
                    )));
                }
            } else {
                for line in art.iter().skip(offset).take(height) {
                    lines.push(Line::from(Span::styled(
                        line.clone(),
                        Style::default().fg(pal.top_dir_icon).bg(pal.panel_bg),
                    )));
                }
            }
        }
        PreviewKind::Dir(entries) => {
            for entry in entries.iter().skip(offset).take(height) {
                let (icon, color) = icon_for(entry, &pal, app.cfg.nerdfont);
                let mut spans = vec![Span::raw(" ")];
                if app.cfg.nerdfont {
                    spans.push(Span::styled(icon, Style::default().fg(color)));
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(
                    truncate_end(&entry.name, width.saturating_sub(2)),
                    Style::default().fg(if entry.is_dir {
                        pal.dir_icon
                    } else {
                        pal.panel_fg
                    }),
                ));
                lines.push(Line::from(spans));
            }
            if lines.is_empty() {
                lines.push(Line::from(Span::styled(
                    " empty",
                    Style::default().fg(pal.cancel),
                )));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.panel_bg)),
        content,
    );
}

fn draw_sidebar(frame: &mut Frame, app: &mut App, area: Rect) {
    let pal = app.palette;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(if app.focus_sidebar {
            pal.sidebar_title
        } else {
            pal.sidebar_border
        }))
        .style(Style::default().bg(pal.sidebar_bg).fg(pal.sidebar_fg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let mut lines: Vec<Line> = Vec::new();
    if let Some((_, name)) = &app.sidebar_rename {
        lines.push(Line::from(vec![
            Span::styled(" rename ", Style::default().fg(pal.error)),
            Span::styled(name.clone(), Style::default().fg(pal.sidebar_fg)),
        ]));
    }
    if app.sidebar.filter_input || !app.sidebar.filter.is_empty() {
        let active = app.sidebar.filter_input;
        lines.push(Line::from(vec![
            Span::styled(
                " /",
                Style::default().fg(if active { pal.cursor } else { pal.sidebar_title }),
            ),
            Span::styled(
                app.sidebar.filter.clone(),
                Style::default().fg(pal.sidebar_fg),
            ),
        ]));
    }
    let indices = app.sidebar.visible_indices();
    for i in indices {
        if lines.len() >= inner.height as usize {
            break;
        }
        let Some(row) = app.sidebar.rows.get(i) else {
            continue;
        };
        match row {
            SidebarRow::Header { icon, title } => {
                let prefix = if app.cfg.nerdfont {
                    format!(" {} {} ", icon, title)
                } else {
                    format!(" {} ", title)
                };
                let prefix_w = str_width(&prefix);
                let dashes = inner.width.saturating_sub(prefix_w as u16) as usize;
                lines.push(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(pal.sidebar_title)),
                    Span::styled(
                        app.cfg.border_top.repeat(dashes),
                        Style::default().fg(pal.sidebar_divider),
                    ),
                ]));
            }
            SidebarRow::Item { icon, label, .. } => {
                let selected = app.focus_sidebar && i == app.sidebar.cursor;
                let label_style = if selected {
                    Style::default()
                        .fg(pal.sidebar_sel_fg)
                        .bg(pal.sidebar_sel_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(pal.sidebar_fg).bg(pal.sidebar_bg)
                };
                let icon_style = if selected {
                    Style::default().fg(pal.sidebar_sel_fg).bg(pal.sidebar_sel_bg)
                } else {
                    Style::default().fg(pal.dir_icon).bg(pal.sidebar_bg)
                };
                let room = inner.width.saturating_sub(4) as usize;
                let mut spans = vec![Span::raw(" ")];
                if app.cfg.nerdfont {
                    spans.push(Span::styled(*icon, icon_style));
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(truncate_end(label, room), label_style));
                lines.push(Line::from(spans));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.sidebar_bg)),
        inner,
    );
}

fn draw_footer_info(frame: &mut Frame, app: &App, area: Rect) {
    if area.width < 12 || area.height == 0 {
        return;
    }
    let pal = app.palette;
    let third = (area.width / 3) as usize;
    let process = if app.jobs.is_empty() {
        "process: idle".to_string()
    } else {
        let job = app.jobs.get(app.job_cursor).unwrap_or(&app.jobs[0]);
        format!(
            "process: {} {}/{}",
            job.label, job.done, job.total
        )
    };
    let metadata = match app.panel().current() {
        Some(entry) => format!(
            "meta: {} {}",
            entry.name,
            fs::human_size_with(entry.size, app.cfg.file_size_use_si)
        ),
        None => "meta: none".to_string(),
    };
    let register_count = app.registers.len() + usize::from(app.unnamed.is_some());
    let clipboard = if let Some(reg) = app.unnamed.as_ref() {
        format!(
            "clip: {} item(s){}",
            reg.paths.len(),
            if reg.cut { " cut" } else { " copied" }
        )
    } else if register_count > 0 {
        format!("clip: {register_count} named register(s)")
    } else {
        "clip: empty".to_string()
    };

    let base = Style::default().fg(pal.footer_fg).bg(pal.footer_bg);
    let selected = Style::default()
        .fg(pal.item_selected_fg)
        .bg(pal.item_selected_bg)
        .add_modifier(Modifier::BOLD);
    let meta_selected = matches!(app.modal, Some(Modal::Meta(_)));
    let spans = vec![
        Span::styled(
            truncate_end(&process, third.saturating_sub(1)),
            if app.focus_jobs { selected } else { base },
        ),
        Span::styled(" │ ", base),
        Span::styled(
            truncate_end(&metadata, third.saturating_sub(1)),
            if meta_selected { selected } else { base },
        ),
        Span::styled(" │ ", base),
        Span::styled(truncate_end(&clipboard, third.saturating_sub(1)), base),
    ];
    frame.render_widget(Paragraph::new(Line::from(spans)).style(base), area);
}

fn draw_jobs(frame: &mut Frame, app: &App, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let pal = app.palette;
    let bar_w = (area.width as usize / 6).clamp(8, 24);
    let mut lines = Vec::new();
    for job in app.jobs.iter().take(area.height as usize) {
        let frac = if job.total == 0 {
            0.0
        } else {
            job.done as f64 / job.total as f64
        };
        let filled = ((frac * bar_w as f64).round() as usize).min(bar_w);
        let bar = format!(
            "{}{}",
            "\u{2588}".repeat(filled),
            "\u{2591}".repeat(bar_w - filled)
        );
        let prefix = format!(" {} ", job.label);
        let counter = format!(" {}/{} ", job.done, job.total);
        let used = str_width(&prefix) + bar_w + str_width(&counter);
        let path_budget = (area.width as usize).saturating_sub(used + 1);
        let path = truncate_start(&job.path, path_budget);
        lines.push(Line::from(vec![
            Span::styled(prefix, Style::default().fg(pal.top_path)),
            Span::styled(bar, Style::default().fg(pal.correct)),
            Span::styled(counter, Style::default().fg(pal.footer_fg)),
            Span::styled(path, Style::default().fg(pal.footer_fg)),
        ]));
        if app.focus_jobs && lines.len() - 1 == app.job_cursor {
            let line = lines.pop().unwrap_or_default();
            lines.push(line.style(
                Style::default()
                    .bg(pal.item_selected_bg)
                    .fg(pal.item_selected_fg)
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.footer_bg).fg(pal.footer_fg)),
        area,
    );
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    if area.width == 0 {
        return;
    }
    let pal = app.palette;
    let mode = app.vim.mode.label();
    let mode_color = match app.vim.mode {
        crate::vim::Mode::Normal => pal.cursor,
        crate::vim::Mode::Visual => pal.item_selected_fg,
        crate::vim::Mode::Command => pal.top_path,
        crate::vim::Mode::Search => pal.correct,
        crate::vim::Mode::Rename => pal.error,
        crate::vim::Mode::Create => pal.correct,
        crate::vim::Mode::Shell => pal.top_path,
        crate::vim::Mode::Filter => pal.hint,
    };
    let mut right = String::new();
    let pending = app.vim.pending_display();
    if !pending.is_empty() {
        right.push_str(&pending);
        right.push(' ');
    }
    if let Some(q) = &app.search_query {
        right.push('/');
        right.push_str(q);
        right.push(' ');
    }
    let panel_filter = &app.panels[app.active].filter;
    if !panel_filter.is_empty() {
        right.push_str("filter:");
        right.push_str(panel_filter);
        right.push(' ');
    }
    if app.focus_sidebar {
        right.push_str("SIDEBAR ");
    }
    if let Some((ok, result)) = &app.shell_result {
        right.push_str(if *ok { "ok: " } else { "err: " });
        right.push_str(&result.chars().take(96).collect::<String>());
        right.push(' ');
    }
    right.push_str(&format!(
        "{}/{} ",
        if app.panels[app.active].entries.is_empty() {
            0
        } else {
            app.panels[app.active].cursor + 1
        },
        app.panels[app.active].entries.len()
    ));
    let right_w = str_width(&right);
    let left_budget = area.width.saturating_sub(right_w as u16) as usize;

    let mut left_spans = vec![
        Span::styled(
            format!(" {} ", mode),
            Style::default().fg(mode_color).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
    ];
    let input_mode = matches!(
        app.vim.mode,
        crate::vim::Mode::Command
            | crate::vim::Mode::Search
            | crate::vim::Mode::Rename
            | crate::vim::Mode::Create
            | crate::vim::Mode::Shell
            | crate::vim::Mode::Filter
    );
    if input_mode {
        let prompt = match app.vim.mode {
            crate::vim::Mode::Command => ":",
            crate::vim::Mode::Search => "/",
            crate::vim::Mode::Rename => "rename: ",
            crate::vim::Mode::Create => "new: ",
            crate::vim::Mode::Shell => "> ",
            crate::vim::Mode::Filter => "filter: ",
            _ => "",
        };
        let budget = (area.width as usize).saturating_sub(str_width(mode) + 2 + str_width(prompt));
        let (shown, cursor_col) =
            visible_input(&app.vim.input, app.vim.input_cursor(), budget);
        left_spans.push(Span::styled(
            prompt.to_string(),
            Style::default().fg(pal.top_path),
        ));
        left_spans.push(Span::styled(shown, Style::default().fg(pal.modal_fg)));
        let x = area.x + (str_width(mode) + 2 + str_width(prompt) + cursor_col) as u16;
        frame.set_cursor_position(Position::new(
            x.min(area.right().saturating_sub(1)),
            area.y,
        ));
    } else if let Some(msg) = app.message() {
        left_spans.push(Span::styled(
            msg.text.clone(),
            Style::default().fg(if msg.error { pal.error } else { pal.correct }),
        ));
    } else {
        let cwd = app.panels[app.active].cwd.display().to_string();
        left_spans.push(Span::styled(
            truncate_start(&cwd, left_budget.saturating_sub(str_width(mode) + 3)),
            Style::default().fg(pal.footer_fg),
        ));
    }
    let style = Style::default().bg(pal.footer_bg).fg(pal.footer_fg);
    frame.render_widget(
        Paragraph::new(Line::from(left_spans)).style(style),
        Rect { height: 1, ..area },
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            right,
            Style::default().fg(pal.sidebar_title).bg(pal.footer_bg),
        )))
        .alignment(Alignment::Right)
        .style(style),
        Rect { height: 1, ..area },
    );
}

fn meta_lines(app: &App) -> Vec<(String, String)> {
    use std::os::unix::fs::MetadataExt;
    let panel = &app.panels[app.active];
    let Some(entry) = panel.current() else {
        return Vec::new();
    };
    let path = &entry.path;
    let mut out = Vec::new();
    out.push(("Name".to_string(), entry.name.clone()));
    out.push(("Path".to_string(), path.display().to_string()));
    let kind = if entry.is_symlink {
        match std::fs::read_link(path) {
            Ok(target) => format!("symlink -> {}", target.display()),
            Err(_) => "symlink".to_string(),
        }
    } else if entry.is_dir {
        let count = std::fs::read_dir(path).map(|it| it.count()).unwrap_or(0);
        format!("directory ({} entries)", count)
    } else {
        path.extension()
            .map(|e| format!("file ({})", e.to_string_lossy()))
            .unwrap_or_else(|| "file".to_string())
    };
    out.push(("Type".to_string(), kind));
    let size = if entry.is_dir {
        let count = std::fs::read_dir(path).map(|it| it.count()).unwrap_or(0);
        format!("{count} entries")
    } else {
        format!(
            "{} ({} bytes)",
            fs::human_size_with(entry.size, app.cfg.file_size_use_si),
            entry.size
        )
    };
    out.push(("Size".to_string(), size));
    if let Some(modified) = entry.modified {
        out.push(("Modified".to_string(), fs::format_system_time(modified)));
    }
    out.push(("Permissions".to_string(), fs::mode_string(entry.mode)));
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        out.push((
            "Owner".to_string(),
            format!("{} ({})", user_name(meta.uid()), meta.uid()),
        ));
        out.push((
            "Group".to_string(),
            format!("{} ({})", group_name(meta.gid()), meta.gid()),
        ));
        out.push(("Inode".to_string(), meta.ino().to_string()));
        out.push(("Links".to_string(), meta.nlink().to_string()));
    }
    if app.cfg.enable_md5_checksum && path.is_file() {
        if let Some(sum) = md5_checksum(path) {
            out.push(("MD5".to_string(), sum));
        }
    }
    if app.cfg.metadata && path.is_file() {
        out.extend(exiftool_fields(path));
    }
    if panel.selected.contains(&entry.path) {
        out.push(("Selected".to_string(), "yes".to_string()));
    }
    out
}

fn user_name(uid: u32) -> String {
    name_from_id("/etc/passwd", uid).unwrap_or_else(|| "?".to_string())
}

fn group_name(gid: u32) -> String {
    name_from_id("/etc/group", gid).unwrap_or_else(|| "?".to_string())
}

fn name_from_id(path: &str, id: u32) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() > 2 && fields[2].parse::<u32>().ok() == Some(id) {
            return Some(fields[0].to_string());
        }
    }
    None
}

fn md5_checksum(path: &std::path::Path) -> Option<String> {
    let out = std::process::Command::new("md5sum")
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().next().map(str::to_string)
}

fn exiftool_fields(path: &std::path::Path) -> Vec<(String, String)> {
    let out = std::process::Command::new("exiftool")
        .args(["-s", "-s", "-s"])
        .arg(path)
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                None
            } else {
                Some((key.to_string(), value.to_string()))
            }
        })
        .collect()
}

fn draw_modal(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 20 || area.height < 8 {
        return;
    }
    let width = ((area.width as u32 * 62 / 100) as u16)
        .clamp(40, 110)
        .min(area.width.saturating_sub(4))
        .max(10);
    let height = ((area.height as u32 * 55 / 100) as u16)
        .clamp(10, 24)
        .min(area.height.saturating_sub(4))
        .max(6);
    let popup = Rect::new(
        (area.width.saturating_sub(width)) / 2,
        (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );
    let pal = app.palette;
    frame.render_widget(Clear, popup);

    let (icon, title) = match app.modal.as_ref() {
        Some(Modal::Zoxide(_)) => (SEARCH_ICON, "Zoxide Navigation"),
        Some(Modal::Find(_)) => (SEARCH_ICON, "Find File"),
        Some(Modal::Help(_)) => ("?", "Help"),
        Some(Modal::Meta(_)) => ("\u{f05a}", "Metadata"),
        Some(Modal::Sort(_)) => ("\u{f0dc}", "Sort"),
        None => return,
    };
    let title_line = Line::from(vec![
        Span::styled(
            app.cfg.border_top.clone(),
            Style::default().fg(pal.modal_border),
        ),
        Span::styled(
            format!("{}  {} ", app.cfg.border_middle_right, icon),
            Style::default().fg(pal.modal_border),
        ),
        Span::styled(
            title.to_string(),
            Style::default().fg(if matches!(app.modal, Some(Modal::Help(_))) {
                pal.help_title
            } else {
                pal.hint
            }),
        ),
        Span::styled(
            format!(" {}", app.cfg.border_middle_left),
            Style::default().fg(pal.modal_border),
        ),
    ]);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.modal_border))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg))
        .title(title_line);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 2 || inner.width == 0 {
        return;
    }

    let sep_y = inner.y + 1;
    let sep_style = Style::default().fg(pal.modal_border).bg(pal.modal_bg);
    {
        let buf = frame.buffer_mut();
        buf.set_string(popup.x, sep_y, &app.cfg.border_middle_left, sep_style);
        buf.set_string(popup.right().saturating_sub(1), sep_y, &app.cfg.border_middle_right, sep_style);
        for x in (popup.x + 1)..popup.right().saturating_sub(1) {
            buf.set_string(x, sep_y, &app.cfg.border_top, sep_style);
        }
    }

    if let Some(Modal::Help(h)) = app.modal.as_ref() {
        let start_y = sep_y + 1;
        let bar = Line::from(vec![
            Span::styled(
                " /",
                Style::default().fg(if h.filtering { pal.cursor } else { pal.hint }),
            ),
            Span::styled(
                if h.filter.is_empty() {
                    "search".to_string()
                } else {
                    h.filter.clone()
                },
                Style::default().fg(if h.filter.is_empty() {
                    pal.hint
                } else {
                    pal.modal_fg
                }),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(bar).style(Style::default().bg(pal.modal_bg)),
            Rect {
                x: inner.x,
                y: start_y,
                width: inner.width,
                height: 1,
            },
        );
        let list_y = start_y + 1;
        let rows = popup.bottom().saturating_sub(1).saturating_sub(list_y) as usize;
        if rows == 0 {
            return;
        }
        let entries = h.visible();
        let max = entries.len().saturating_sub(rows);
        let offset = h.offset.min(max);
        let key_w = 24usize.min(inner.width.saturating_sub(2) as usize);
        let desc_w = (inner.width as usize).saturating_sub(key_w + 2);
        let lines: Vec<Line> = entries
            .iter()
            .skip(offset)
            .take(rows)
            .map(|(key, desc)| {
                Line::from(vec![
                    Span::styled(
                        format!(" {:<width$}", key, width = key_w),
                        Style::default().fg(pal.help_hotkey).bg(pal.modal_bg),
                    ),
                    Span::styled(
                        truncate_end(desc, desc_w),
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg),
                    ),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
            Rect {
                x: inner.x,
                y: list_y,
                width: inner.width,
                height: rows as u16,
            },
        );
        return;
    }

    if let Some(Modal::Meta(m)) = app.modal.as_ref() {
        let start_y = sep_y + 1;
        let rows = popup.bottom().saturating_sub(1).saturating_sub(start_y) as usize;
        if rows == 0 {
            return;
        }
        let lines_data = meta_lines(app);
        let max = lines_data.len().saturating_sub(rows);
        let offset = m.offset.min(max);
        let label_w = 12usize;
        let value_w = (inner.width as usize).saturating_sub(label_w + 1);
        let lines: Vec<Line> = lines_data
            .iter()
            .skip(offset)
            .take(rows)
            .map(|(label, value)| {
                Line::from(vec![
                    Span::styled(
                        format!(" {:<width$}", label, width = label_w),
                        Style::default().fg(pal.correct).bg(pal.modal_bg),
                    ),
                    Span::styled(
                        truncate_end(value, value_w),
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg),
                    ),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
            Rect {
                x: inner.x,
                y: start_y,
                width: inner.width,
                height: rows as u16,
            },
        );
        return;
    }

    if let Some(Modal::Sort(sm)) = app.modal.as_ref() {
        let start_y = sep_y + 1;
        let rows = popup.bottom().saturating_sub(1).saturating_sub(start_y) as usize;
        if rows == 0 {
            return;
        }
        let current_idx = match app.panels[app.active].sort {
            fs::SortKey::Name => 0,
            fs::SortKey::Size => 1,
            fs::SortKey::Time => 2,
            fs::SortKey::Ext => 3,
            fs::SortKey::Natural => 4,
        };
        let entries: Vec<(&str, &str)> = vec![
            ("Name", "by file name"),
            ("Size", "by size, largest first"),
            ("Date Modified", "by modification time, newest first"),
            ("Type", "by extension"),
            ("Natural", "natural number order"),
        ];
        let lines: Vec<Line> = entries
            .iter()
            .enumerate()
            .map(|(i, (key, desc))| {
                let selected = i == sm.cursor;
                let active = i == current_idx;
                let marker = if active {
                    if app.cfg.nerdfont {
                        "\u{f00c}"
                    } else {
                        "*"
                    }
                } else {
                    " "
                };
                let style = if selected {
                    Style::default()
                        .fg(pal.cursor)
                        .bg(pal.modal_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(pal.modal_fg).bg(pal.modal_bg)
                };
                Line::from(vec![
                    Span::styled(format!(" {} ", marker), style.fg(pal.correct)),
                    Span::styled(
                        format!("{:<14}", key),
                        style,
                    ),
                    Span::styled(
                        truncate_end(desc, (inner.width as usize).saturating_sub(20)),
                        style,
                    ),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
            Rect {
                x: inner.x,
                y: start_y,
                width: inner.width,
                height: rows.min(5) as u16,
            },
        );
        return;
    }

    let input_y = inner.y;
    let (query, input_prefix_w, spans) = match app.modal.as_ref() {
        Some(Modal::Zoxide(z)) => {
            let mut spans = vec![Span::raw(" ")];
            if z.query.is_empty() {
                spans.push(Span::styled(
                    "Type to filter...".to_string(),
                    Style::default().fg(pal.cancel),
                ));
            } else {
                spans.push(Span::styled(
                    truncate_end(&z.query, inner.width.saturating_sub(2) as usize),
                    Style::default().fg(pal.modal_fg),
                ));
            }
            (z.query.clone(), 1usize, spans)
        }
        Some(Modal::Find(f)) => {
            let mut spans = vec![Span::styled(
                " (/) ",
                Style::default().fg(pal.modal_border),
            )];
            if f.query.is_empty() {
                spans.push(Span::styled(
                    "Type something".to_string(),
                    Style::default().fg(pal.cancel),
                ));
            } else {
                spans.push(Span::styled(
                    truncate_end(&f.query, inner.width.saturating_sub(6) as usize),
                    Style::default().fg(pal.modal_fg),
                ));
            }
            (f.query.clone(), 5usize, spans)
        }
        Some(Modal::Help(_)) | Some(Modal::Meta(_)) | Some(Modal::Sort(_)) | None => return,
    };
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(pal.modal_bg)),
        Rect {
            x: inner.x,
            y: input_y,
            width: inner.width,
            height: 1,
        },
    );
    let qw = str_width(&query).min(inner.width.saturating_sub(input_prefix_w as u16 + 1) as usize);
    let cursor_x = inner
        .x
        .saturating_add(input_prefix_w as u16)
        .saturating_add(qw as u16);
    if cursor_x < popup.right().saturating_sub(1) {
        frame.set_cursor_position(Position::new(cursor_x, input_y));
    }

    let list_y = sep_y + 1;
    let list_h = popup.bottom().saturating_sub(1).saturating_sub(list_y);
    if list_h == 0 {
        return;
    }
    let list_area = Rect {
        x: inner.x,
        y: list_y,
        width: inner.width,
        height: list_h,
    };

    let mut lines: Vec<Line> = Vec::new();
    match app.modal.as_mut() {
        Some(Modal::Zoxide(z)) => {
            z.clamp_offset(list_h as usize);
            if let Some(err) = &z.error {
                lines.push(Line::from(Span::styled(
                    format!(" {}", truncate_end(err, inner.width.saturating_sub(1) as usize)),
                    Style::default().fg(pal.error),
                )));
            } else if z.results.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No zoxide results found",
                    Style::default().fg(pal.cancel),
                )));
            } else {
                let end = (z.offset + list_h as usize).min(z.results.len());
                for i in z.offset..end {
                    let (score, path) = &z.results[i];
                    let path = truncate_start(
                        &path.display().to_string(),
                        inner.width.saturating_sub(14) as usize,
                    );
                    let style = if i == z.cursor {
                        Style::default()
                            .fg(pal.cursor)
                            .bg(pal.modal_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg)
                    };
                    lines.push(Line::from(Span::styled(
                        format!(" {:>6.1} | {}", score, path),
                        style,
                    )));
                }
            }
        }
        Some(Modal::Find(f)) => {
            f.clamp_offset(list_h as usize);
            if f.loading && f.results.is_empty() {
                lines.push(Line::from(Span::styled(
                    " Searching...",
                    Style::default().fg(pal.cancel),
                )));
            } else if let Some(err) = &f.error {
                lines.push(Line::from(Span::styled(
                    format!(" {}", truncate_end(err, inner.width.saturating_sub(1) as usize)),
                    Style::default().fg(pal.error),
                )));
            } else if f.results.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No results found",
                    Style::default().fg(pal.cancel),
                )));
            } else {
                let end = (f.offset + list_h as usize).min(f.results.len());
                for i in f.offset..end {
                    let hit = &f.results[i];
                    let (icon, icon_color) = if hit.is_dir {
                        (DIR_ICON, pal.dir_icon)
                    } else {
                        (FILE_ICON, pal.panel_fg)
                    };
                    let style = if i == f.cursor {
                        Style::default()
                            .fg(pal.cursor)
                            .bg(pal.modal_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg)
                    };
                    let path = truncate_start(
                        &hit.path.display().to_string(),
                        inner.width.saturating_sub(6) as usize,
                    );
                    lines.push(Line::from(vec![
                        Span::raw(" "),
                        Span::styled(icon, Style::default().fg(icon_color)),
                        Span::styled(format!(" | {}", path), style),
                    ]));
                }
            }
        }
        Some(Modal::Help(_)) | Some(Modal::Meta(_)) | Some(Modal::Sort(_)) | None => {}
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        list_area,
    );
}
