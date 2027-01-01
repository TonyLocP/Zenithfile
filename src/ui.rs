use crate::app::{App, PreviewKind, SidebarRow};
use crate::fs::{self, Entry};
use crate::modal::{HelpRow, Modal};
use crate::vim::Linemode;
use ratatui::layout::{Constraint, Layout, Position, Rect};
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

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            let mix = |x: u8, y: u8| -> u8 {
                (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8
            };
            Color::Rgb(mix(ar, br), mix(ag, bg), mix(ab, bb))
        }
        _ => a,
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
    app.preview_image_rect = None;
    frame.render_widget(
        Block::default().style(Style::default().bg(pal.bg).fg(pal.fg)),
        area,
    );
    if area.height < 4 || area.width < 20 {
        return;
    }

    let footer_h = if app.show_footer && area.height >= 12 {
        footer_content_height(area.height) + 2
    } else {
        0
    };
    let chunks = Layout::vertical([Constraint::Min(3), Constraint::Length(footer_h)]).split(area);
    let main_area = chunks[0];
    let footer_area = chunks[1];

    let mut content_area = main_area;
    if app.cfg.sidebar_width > 0 && main_area.width >= 60 {
        let sidebar_w = (app.cfg.sidebar_width + 2).min(main_area.width / 3).max(7);
        let cols = Layout::horizontal([Constraint::Length(sidebar_w), Constraint::Min(10)]).split(main_area);
        draw_sidebar(frame, app, cols[0]);
        content_area = cols[1];
    }
    if app.tabs.len() > 1 && content_area.height > 4 {
        let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(3)]).split(content_area);
        draw_tabs(frame, app, rows[0]);
        content_area = rows[1];
    }

    if app.preview_open && content_area.width >= 40 {
        let panels = app.panels.len().max(1) as u16;
        let preview_w = if app.cfg.file_preview_width == 0 {
            content_area.width / (panels + 1)
        } else {
            content_area.width / app.cfg.file_preview_width.clamp(2, 10)
        };
        let preview_w = preview_w
            .max(15)
            .min(content_area.width.saturating_sub(20));
        let cols = Layout::horizontal([Constraint::Min(20), Constraint::Length(preview_w)])
            .split(content_area);
        draw_panels(frame, app, cols[0]);
        draw_preview(frame, app, cols[1]);
    } else {
        draw_panels(frame, app, content_area);
    }

    if footer_h > 0 {
        draw_footer(frame, app, footer_area);
    }

    if app.modal.is_none() && !app.vim.is_input_mode() {
        if let Some((title, entries)) = app.vim.which_key() {
            draw_which_key(frame, app, main_area, title, entries);
        }
    }
    if matches!(
        app.vim.mode,
        crate::vim::Mode::Command
            | crate::vim::Mode::Shell
            | crate::vim::Mode::Rename
            | crate::vim::Mode::Create
    ) {
        draw_input_prompt(frame, app, area);
    }
    if app.modal.is_some() {
        draw_modal(frame, app, area);
    }
    // Draw toasts above modals so copy/open confirmations stay visible.
    if !app.vim.is_input_mode() {
        draw_toast(frame, app, main_area);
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

fn footer_content_height(height: u16) -> u16 {
    if height < 30 {
        6
    } else if height < 35 {
        7
    } else if height < 40 {
        8
    } else if height < 45 {
        9
    } else {
        10
    }
}

fn take_width(s: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let w = ch.to_string().width();
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn truncate_middle(s: &str, width: usize) -> String {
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
    let left = budget / 2;
    let right = budget - left;
    let head: String = s.chars().take(left).collect();
    let mut tail: Vec<char> = s.chars().rev().take(right).collect();
    tail.reverse();
    format!("{head}...{}", tail.into_iter().collect::<String>())
}

fn paint_border_top(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    color: Color,
    bg: Color,
    title: Option<&str>,
) {
    if area.width < 3 || area.height == 0 {
        return;
    }
    let inner = area.width.saturating_sub(2) as usize;
    if inner == 0 {
        return;
    }
    let top = &app.cfg.border_top;
    let mut text = String::new();
    if let Some(title) = title {
        if !title.is_empty() && inner >= 5 {
            let shown = take_width(title, inner.saturating_sub(4));
            let tw = str_width(&shown);
            let mut remaining = inner.saturating_sub(4 + tw);
            if remaining > 1 {
                text.push_str(top);
                remaining -= 1;
            }
            text.push_str(&app.cfg.border_middle_right);
            text.push(' ');
            text.push_str(&shown);
            text.push(' ');
            text.push_str(&app.cfg.border_middle_left);
            text.push_str(&top.repeat(remaining));
        } else {
            text.push_str(&top.repeat(inner));
        }
    } else {
        text.push_str(&top.repeat(inner));
    }
    let text = take_width(&text, inner);
    let buf = frame.buffer_mut();
    buf.set_stringn(
        area.x + 1,
        area.y,
        &text,
        inner,
        Style::default().fg(color).bg(bg),
    );
}

fn paint_border_bottom(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    color: Color,
    bg: Color,
    items: &[String],
) {
    if area.width < 3 || area.height == 0 {
        return;
    }
    let inner = area.width.saturating_sub(2) as usize;
    if inner == 0 {
        return;
    }
    let bottom = &app.cfg.border_bottom;
    let mut text = String::new();
    if !items.is_empty() && inner >= items.len() * 4 {
        let avail = (inner / items.len()).saturating_sub(3);
        let mut info = String::new();
        for item in items {
            let shown = take_width(item, avail);
            info.push_str(&app.cfg.border_middle_right);
            info.push_str(&shown);
            info.push_str(&app.cfg.border_middle_left);
            info.push_str(bottom);
        }
        let used = str_width(&info);
        if used <= inner {
            text.push_str(&bottom.repeat(inner - used));
            text.push_str(&info);
        } else {
            text.push_str(&bottom.repeat(inner));
        }
    } else {
        text.push_str(&bottom.repeat(inner));
    }
    let text = take_width(&text, inner);
    let buf = frame.buffer_mut();
    buf.set_stringn(
        area.x + 1,
        area.y + area.height - 1,
        &text,
        inner,
        Style::default().fg(color).bg(bg),
    );
}

fn paint_divider_row(frame: &mut Frame, rect: Rect, app: &App, color: Color, bg: Color) {
    if rect.width < 2 || rect.height == 0 {
        return;
    }
    let style = Style::default().fg(color).bg(bg);
    let buf = frame.buffer_mut();
    buf.set_stringn(rect.x, rect.y, &app.cfg.border_middle_left, 1, style);
    let inner = rect.width.saturating_sub(2) as usize;
    if inner > 0 {
        let fill = take_width(&app.cfg.border_top.repeat(inner), inner);
        buf.set_stringn(rect.x + 1, rect.y, &fill, inner, style);
    }
    buf.set_stringn(
        rect.x + rect.width - 1,
        rect.y,
        &app.cfg.border_middle_right,
        1,
        style,
    );
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut line = String::new();
        let mut used = 0;
        for ch in raw.chars() {
            let w = ch.to_string().width();
            if used + w > width && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push(ch);
            used += w;
        }
        lines.push(line);
    }
    lines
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

fn draw_tabs(frame: &mut Frame, app: &App, area: Rect) {
    let pal = app.palette;
    let mut spans: Vec<Span> = Vec::new();
    for (i, state) in app.tabs.iter().enumerate() {
        let active = i == app.active_tab;
        let title = if active {
            app.tab_titles.get(i).cloned().unwrap_or_default()
        } else {
            app.tab_titles.get(i).cloned().unwrap_or_default()
        };
        let title = if title.is_empty() {
            if active {
                app.panel().cwd.display().to_string()
            } else {
                state
                    .as_ref()
                    .and_then(|stash| stash.panels.get(stash.active))
                    .map(|panel| panel.cwd.display().to_string())
                    .unwrap_or_default()
            }
        } else {
            title
        };
        let label = format!(" {} {} ", i + 1, title);
        let style = if active {
            Style::default()
                .fg(pal.sidebar_sel_fg)
                .bg(pal.sidebar_sel_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(pal.footer_fg).bg(pal.bg)
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::styled(" ", Style::default().bg(pal.bg)));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(pal.bg)),
        area,
    );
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
    Owner,
}

impl ExtraCol {
    fn width(self) -> usize {
        match self {
            ExtraCol::Size => 15,
            ExtraCol::Time => 18,
            ExtraCol::Perms => 12,
            ExtraCol::Owner => 12,
        }
    }

    fn header(self) -> &'static str {
        match self {
            ExtraCol::Size => "Size",
            ExtraCol::Time => "Modify time",
            ExtraCol::Perms => "Permission",
            ExtraCol::Owner => "Owner",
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
            ExtraCol::Owner => {
                use std::os::unix::fs::MetadataExt;
                std::fs::symlink_metadata(&entry.path)
                    .map(|m| user_name(m.uid()))
                    .unwrap_or_else(|_| "?".to_string())
            }
        }
    }
}

fn panel_columns(app: &App, width: u16) -> Vec<ExtraCol> {
    if let Some(mode) = app.linemode {
        if width < 16 {
            return Vec::new();
        }
        return match mode {
            Linemode::None => Vec::new(),
            Linemode::Size => vec![ExtraCol::Size],
            Linemode::Perms => vec![ExtraCol::Perms],
            Linemode::Time => vec![ExtraCol::Time],
            Linemode::Owner => vec![ExtraCol::Owner],
        };
    }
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
    let focused = active
        && !app.focus_sidebar
        && !app.focus_jobs
        && !app.focus_meta;
    let search = if active {
        app.search_query.clone()
    } else {
        None
    };
    let border_color = if focused {
        pal.panel_border_active
    } else {
        pal.panel_border
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(pal.panel_bg).fg(pal.panel_fg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    // Top path line, separated from the entries by a divider row (Superfile layout).
    let pending = if active { app.vim.pending_display() } else { String::new() };
    let icon_w = if app.cfg.nerdfont { 3 } else { 1 };
    let pending_w = if pending.is_empty() { 0 } else { str_width(&pending) + 1 };
    let path_budget = (inner.width as usize).saturating_sub(icon_w + pending_w);
    let path = app.panels[idx].cwd.display().to_string();
    let shown_path = truncate_start(&path, path_budget);
    let mut path_spans = Vec::new();
    if app.cfg.nerdfont {
        path_spans.push(Span::styled(
            format!(" {} ", DIR_ICON),
            Style::default().fg(pal.top_dir_icon).bg(pal.panel_bg),
        ));
    } else {
        path_spans.push(Span::raw(" "));
    }
    path_spans.push(Span::styled(
        shown_path.clone(),
        Style::default().fg(pal.top_path).bg(pal.panel_bg),
    ));
    if !pending.is_empty() {
        let used = icon_w + str_width(&shown_path);
        let pad = (inner.width as usize).saturating_sub(used + str_width(&pending));
        if pad > 0 {
            path_spans.push(Span::raw(" ".repeat(pad)));
        }
        path_spans.push(Span::styled(
            pending,
            Style::default().fg(pal.cursor).bg(pal.panel_bg).add_modifier(Modifier::BOLD),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(path_spans)).style(Style::default().bg(pal.panel_bg)),
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        },
    );
    let bottom = inner.y + inner.height;
    let mut y = inner.y + 1;
    if y < bottom {
        paint_divider_row(
            frame,
            Rect {
                x: area.x,
                y,
                width: area.width,
                height: 1,
            },
            app,
            border_color,
            pal.panel_bg,
        );
        y += 1;
    }

    let search_typing = active && app.vim.mode == crate::vim::Mode::Search;
    let search_text = if search_typing {
        app.vim.input.as_str()
    } else if active {
        app.search_query.as_deref().unwrap_or("")
    } else {
        ""
    };
    if y < bottom {
        let mut spans = Vec::new();
        if search_typing || !search_text.is_empty() {
            if app.cfg.nerdfont {
                spans.push(Span::styled(
                    format!(" {} ", SEARCH_ICON),
                    Style::default().fg(pal.top_dir_icon).bg(pal.panel_bg),
                ));
            } else {
                spans.push(Span::styled(
                    " /",
                    Style::default().fg(pal.top_dir_icon).bg(pal.panel_bg),
                ));
            }
            spans.push(Span::styled(
                search_text.to_string(),
                Style::default().fg(pal.panel_fg).bg(pal.panel_bg),
            ));
            if search_typing {
                spans.push(Span::styled("\u{2588}", Style::default().fg(pal.cursor)));
                let prompt_w = if app.cfg.nerdfont { 3 } else { 2 };
                let x = inner.x
                    + (prompt_w + str_width(search_text))
                        .min(inner.width.saturating_sub(1) as usize) as u16;
                frame.set_cursor_position(Position::new(x, y));
            }
        } else {
            if app.cfg.nerdfont {
                spans.push(Span::styled(
                    format!(" {} ", SEARCH_ICON),
                    Style::default().fg(pal.top_dir_icon).bg(pal.panel_bg),
                ));
            } else {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(
                "(/) Type something".to_string(),
                Style::default().fg(pal.panel_fg).bg(pal.panel_bg),
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(pal.panel_bg)),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
        y += 1;
    }

    let filter_typing = active && app.vim.mode == crate::vim::Mode::Filter;
    let filter_text = if filter_typing {
        app.vim.input.as_str()
    } else {
        app.panels[idx].filter.as_str()
    };
    if (!filter_text.is_empty() || filter_typing) && y < bottom {
        let mut spans = vec![
            Span::styled(" /", Style::default().fg(pal.hint).bg(pal.panel_bg)),
            Span::styled(
                filter_text.to_string(),
                Style::default().fg(pal.correct).bg(pal.panel_bg),
            ),
        ];
        if filter_typing {
            spans.push(Span::styled("\u{2588}", Style::default().fg(pal.cursor)));
            let x = inner.x
                + (2 + str_width(filter_text)).min(inner.width.saturating_sub(1) as usize) as u16;
            frame.set_cursor_position(Position::new(x, y));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(pal.panel_bg)),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
        y += 1;
    }

    let columns = panel_columns(app, inner.width);
    let list_h = bottom.saturating_sub(y) as usize;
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

    let select_icons =
        app.cfg.show_select_icons && app.cfg.nerdfont && !app.selected.is_empty();
    let icon_prefix = if app.cfg.nerdfont { 2 } else { 1 };
    let prefix_w = 2 + icon_prefix + if select_icons { 2 } else { 0 };
    let extra_total: usize = columns.iter().map(|c| c.width() + 2).sum();
    let name_width = (inner.width as usize).saturating_sub(prefix_w + extra_total);
    let panel = &app.panels[idx];

    if header_h == 1 {
        let mut head = String::new();
        head.push_str(&" ".repeat(prefix_w));
        head.push_str("Name");
        let used = prefix_w + 4;
        if name_width > 4 {
            head.push_str(&" ".repeat(name_width - 4));
        }
        let _ = used;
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
                y,
                width: inner.width,
                height: 1,
            },
        );
    }

    let list_area = Rect {
        x: inner.x,
        y: y + header_h as u16,
        width: inner.width,
        height: entries_h as u16,
    };

    if panel.entries.is_empty() {
        let text = panel
            .error
            .clone()
            .unwrap_or_else(|| "No such file or directory".to_string());
        let line = Line::from(Span::styled(
            format!(
                " {} {}",
                "\u{f530}",
                truncate_end(&text, inner.width.saturating_sub(3) as usize)
            ),
            Style::default().fg(pal.panel_fg).bg(pal.panel_bg),
        ));
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(pal.panel_bg)),
            list_area,
        );
    } else if entries_h > 0 {
        let end = (panel.offset + entries_h).min(panel.entries.len());
        let mut lines: Vec<Line> = Vec::with_capacity(end.saturating_sub(panel.offset));
        for i in panel.offset..end {
            let entry = &panel.entries[i];
            let (icon, icon_color) = icon_for(entry, &pal, app.cfg.nerdfont);
            let is_cursor = i == panel.cursor;
            let is_selected = app.selected.contains(&entry.path);
            let base = if is_selected {
                Style::default()
                    .fg(pal.item_selected_fg)
                    .bg(pal.item_selected_bg)
            } else {
                Style::default().fg(pal.panel_fg).bg(pal.panel_bg)
            };
            let row_bg = base.bg.unwrap_or(pal.panel_bg);
            let cursor_glyph = if is_cursor
                && !(focused
                    && matches!(
                        app.vim.mode,
                        crate::vim::Mode::Search | crate::vim::Mode::Filter
                    ))
            {
                "\u{f054}"
            } else {
                " "
            };
            let mut spans = vec![Span::styled(
                format!("{cursor_glyph} "),
                Style::default().fg(pal.cursor).bg(row_bg),
            )];
            if select_icons {
                let mark = if is_selected {
                    "\u{f0856}"
                } else {
                    "\u{f0131}"
                };
                spans.push(Span::styled(
                    format!("{mark} "),
                    Style::default().fg(pal.correct).bg(row_bg),
                ));
            }
            if app.cfg.nerdfont {
                spans.push(Span::styled(
                    icon,
                    Style::default().fg(icon_color).bg(row_bg),
                ));
                spans.push(Span::raw(" "));
            } else {
                spans.push(Span::raw(" "));
            }
            match &search {
                Some(q) if !q.is_empty() => {
                    let hi = base.fg(pal.sidebar_sel_fg).add_modifier(Modifier::BOLD);
                    spans.extend(highlight_name(&entry.name, q, base, hi));
                }
                _ => spans.push(Span::styled(truncate_end(&entry.name, name_width), base)),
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
                    format!(
                        "{:>width$}",
                        col.value(entry, app.cfg.file_size_use_si),
                        width = col.width()
                    ),
                    base,
                ));
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(pal.panel_bg)),
            list_area,
        );
    }

    let len = panel.entries.len();
    let cursor = format!(
        "{}/{}",
        if len == 0 { 0 } else { panel.cursor + 1 },
        len
    );
    let sort_name = match panel.sort {
        fs::SortKey::Name => "Name",
        fs::SortKey::Size => "Size",
        fs::SortKey::Time => "Date",
        fs::SortKey::Ext => "Type",
        fs::SortKey::Natural => "Natural",
    };
    let sort_icon = if panel.reverse {
        if app.cfg.nerdfont { "\u{f0dd}" } else { "v" }
    } else if app.cfg.nerdfont {
        "\u{f0de}"
    } else {
        "^"
    };
    let (mode_icon, mode_label) = if app.vim.mode == crate::vim::Mode::Visual {
        ("\u{f0c8}", "Visual".to_string())
    } else if !app.selected.is_empty() {
        ("\u{f01bd}", format!("Select ({})", app.selected.len()))
    } else {
        ("\u{f0208}", "Browser".to_string())
    };
    let info_items: Vec<String> = if app.cfg.show_panel_footer_info {
        let mut items = if app.cfg.nerdfont {
            vec![
                format!("{sort_icon} {sort_name}"),
                format!("{mode_icon} {mode_label}"),
                cursor.clone(),
            ]
        } else {
            vec![
                format!("{sort_icon} {sort_name}"),
                mode_label.clone(),
                cursor.clone(),
            ]
        };
        let avail = (inner.width as usize / items.len()).saturating_sub(3);
        if items.iter().any(|item| str_width(item) > avail) && app.cfg.nerdfont {
            items = vec![
                sort_icon.to_string(),
                mode_icon.to_string(),
                cursor.clone(),
            ];
        }
        items
    } else {
        vec![cursor]
    };
    paint_border_bottom(frame, area, app, border_color, pal.panel_bg, &info_items);
}

fn draw_preview(frame: &mut Frame, app: &mut App, area: Rect) {
    let pal = app.palette;
    let inner = if app.cfg.enable_file_preview_border {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(app.border)
            .border_style(Style::default().fg(pal.panel_border))
            .style(Style::default().bg(pal.panel_bg).fg(pal.panel_fg));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        area
    };
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let content = inner;
    let width = content.width.saturating_sub(1) as usize;
    app.preview_view_height = content.height as usize;
    app.preview_view_width = content.width as usize;
    let offset = app.preview_offset;
    let height = content.height as usize;
    app.preview_image_rect = None;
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
        PreviewKind::Image {
            info, art, kitty, ..
        } => {
            if kitty.is_some() {
                // The terminal paints the image over these blank cells.
                app.preview_image_rect = Some(content);
                for _ in 0..height {
                    lines.push(Line::from(""));
                }
            } else if art.is_empty() {
                for line in info.lines().skip(offset).take(height) {
                    lines.push(Line::from(Span::styled(
                        format!(" {}", truncate_end(line, width)),
                        Style::default().fg(pal.panel_fg),
                    )));
                }
            } else {
                for line in art.iter().skip(offset).take(height) {
                    lines.push(line.clone());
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
    let border_color = if app.focus_sidebar {
        pal.sidebar_border_active
    } else {
        pal.sidebar_border
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(pal.sidebar_bg).fg(pal.sidebar_fg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let bg = pal.sidebar_bg;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        " \u{e6ad} zenithfile",
        Style::default().fg(pal.sidebar_title).bg(bg),
    )));
    lines.push(Line::from(""));
    if let Some((_, name)) = &app.sidebar_rename {
        lines.push(Line::from(vec![
            Span::styled(" rename ", Style::default().fg(pal.error).bg(bg)),
            Span::styled(name.clone(), Style::default().fg(pal.sidebar_fg).bg(bg)),
        ]));
    }
    if app.sidebar.filter_input || !app.sidebar.filter.is_empty() {
        let active = app.sidebar.filter_input;
        lines.push(Line::from(vec![
            Span::styled(
                " /",
                Style::default()
                    .fg(if active { pal.cursor } else { pal.sidebar_title })
                    .bg(bg),
            ),
            Span::styled(
                app.sidebar.filter.clone(),
                Style::default().fg(pal.sidebar_fg).bg(bg),
            ),
        ]));
    }
    let current_cwd = app.panel().cwd.clone();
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
                if lines.last().is_some_and(|line| !line.spans.is_empty()) {
                    lines.push(Line::from(""));
                }
                if lines.len() >= inner.height as usize {
                    break;
                }
                let prefix = if app.cfg.nerdfont {
                    format!(" {} {} ", icon, title)
                } else {
                    format!(" {} ", title)
                };
                let prefix_w = str_width(&prefix);
                let dashes = (inner.width as usize).saturating_sub(prefix_w);
                lines.push(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(pal.sidebar_title).bg(bg)),
                    Span::styled(
                        truncate_end(
                            &app.cfg.border_top.repeat(dashes),
                            dashes,
                        ),
                        Style::default().fg(pal.sidebar_divider).bg(bg),
                    ),
                ]));
                if lines.len() < inner.height as usize {
                    lines.push(Line::from(""));
                }
            }
            SidebarRow::Item {
                icon,
                label,
                path,
            } => {
                let is_current = *path == current_cwd;
                let is_cursor = app.focus_sidebar && i == app.sidebar.cursor;
                let label_style = if is_current {
                    Style::default()
                        .fg(pal.sidebar_sel_fg)
                        .bg(pal.sidebar_sel_bg)
                } else {
                    Style::default().fg(pal.sidebar_fg).bg(bg)
                };
                let cursor_glyph = if is_cursor && !app.sidebar.filter_input {
                    "\u{f054}"
                } else {
                    " "
                };
                let mut spans = vec![Span::styled(
                    format!("{cursor_glyph} "),
                    Style::default()
                        .fg(pal.cursor)
                        .bg(label_style.bg.unwrap_or(bg)),
                )];
                if app.cfg.nerdfont {
                    spans.push(Span::styled(
                        format!("{icon} "),
                        label_style,
                    ));
                } else {
                    spans.push(Span::styled(" ", label_style));
                }
                let used = 2 + if app.cfg.nerdfont { 2 } else { 1 };
                let room = (inner.width as usize).saturating_sub(used);
                spans.push(Span::styled(truncate_end(label, room), label_style));
                lines.push(Line::from(spans));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(bg)),
        inner,
    );
}

fn footer_box(frame: &mut Frame, app: &App, area: Rect, title: &str, color: Color) -> Rect {
    let pal = app.palette;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(color))
        .style(Style::default().bg(pal.footer_bg).fg(pal.footer_fg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    paint_border_top(frame, area, app, color, pal.footer_bg, Some(title));
    inner
}

fn draw_footer(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 12 || area.height < 4 {
        return;
    }
    let w = area.width / 3;
    let last = area.width.saturating_sub(w.saturating_mul(2));
    let cols = Layout::horizontal([
        Constraint::Length(w),
        Constraint::Length(w),
        Constraint::Length(last),
    ])
    .split(area);
    draw_footer_processes(frame, app, cols[0]);
    draw_footer_metadata(frame, app, cols[1]);
    draw_footer_clipboard(frame, app, cols[2]);
}

fn draw_footer_processes(frame: &mut Frame, app: &App, area: Rect) {
    let pal = app.palette;
    let color = if app.focus_jobs {
        pal.footer_border_active
    } else {
        pal.footer_border
    };
    let inner = footer_box(frame, app, area, "Processes", color);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let bg = pal.footer_bg;
    let base = Style::default().fg(pal.footer_fg).bg(bg);
    let mut lines = Vec::new();
    if app.jobs.is_empty() {
        lines.push(Line::from(""));
        if inner.height > 1 {
            lines.push(Line::from(Span::styled(
                " \u{f530}  No processes running",
                base,
            )));
        }
    } else {
        let bar_w = inner.width.saturating_sub(3).max(4) as usize;
        let name_w = (inner.width as usize).saturating_sub(3);
        for (idx, job) in app.jobs.iter().enumerate() {
            if lines.len() + 2 > inner.height as usize {
                break;
            }
            let is_cursor = idx == app.job_cursor;
            let cursor_text = if is_cursor { "┃ " } else { "  " };
            let cursor_style = Style::default().fg(pal.cursor).bg(bg);
            let detail = if job.path.is_empty() {
                format!("{}/{}", job.done, job.total)
            } else {
                job.path.clone()
            };
            let title = format!("{} {}", job.label, detail);
            let mut title_spans = vec![
                Span::styled(cursor_text, cursor_style),
                Span::styled(truncate_end(&title, name_w), base),
            ];
            if job.finished {
                let dot_color = if job.failed { pal.error } else { pal.correct };
                title_spans.push(Span::styled(
                    " \u{25cf}".to_string(),
                    Style::default().fg(dot_color).bg(bg),
                ));
            }
            lines.push(Line::from(title_spans));
            if lines.len() < inner.height as usize {
                let frac = if job.finished {
                    1.0
                } else if job.total == 0 {
                    0.0
                } else {
                    job.done as f64 / job.total as f64
                };
                let filled = ((frac * bar_w as f64).round() as usize).min(bar_w);
                let mut spans = vec![Span::styled(cursor_text, cursor_style)];
                for i in 0..bar_w {
                    if i < filled {
                        let t = if bar_w > 1 {
                            i as f32 / (bar_w - 1) as f32
                        } else {
                            1.0
                        };
                        let color = lerp_color(pal.gradient_start, pal.gradient_end, t);
                        spans.push(Span::styled(
                            "\u{2588}".to_string(),
                            Style::default().fg(color).bg(bg),
                        ));
                    } else {
                        spans.push(Span::styled(
                            "\u{2591}".to_string(),
                            Style::default().fg(pal.panel_border).bg(bg),
                        ));
                    }
                }
                lines.push(Line::from(spans));
            }
            if lines.len() < inner.height as usize {
                lines.push(Line::from(""));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(bg).fg(pal.footer_fg)),
        inner,
    );
    if !app.jobs.is_empty() {
        let idx = app.job_cursor.min(app.jobs.len() - 1) + 1;
        paint_border_bottom(
            frame,
            area,
            app,
            color,
            bg,
            &[format!("{idx}/{}", app.jobs.len())],
        );
    }
}

fn draw_footer_metadata(frame: &mut Frame, app: &mut App, area: Rect) {
    let pal = app.palette;
    let color = if app.focus_meta {
        pal.footer_border_active
    } else {
        pal.footer_border
    };
    let inner = footer_box(frame, app, area, "Metadata", color);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let bg = pal.footer_bg;
    let data = meta_lines(app);
    if data.is_empty() {
        let mut lines = vec![Line::from("")];
        if inner.height > 1 {
            lines.push(Line::from(Span::styled(
                " No metadata present",
                Style::default().fg(pal.footer_fg).bg(bg),
            )));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(bg)),
            inner,
        );
        return;
    }
    let len = data.len();
    let max_off = len.saturating_sub(1);
    if app.meta_offset > max_off {
        app.meta_offset = max_off;
    }
    let start = app.meta_offset;
    let view_width = inner.width.saturating_sub(1) as usize;
    let max_key = data.iter().map(|(key, _)| str_width(key)).max().unwrap_or(0);
    let mut key_len = max_key;
    let mut value_len = view_width.saturating_sub(key_len);
    if value_len < view_width / 2 {
        value_len = view_width / 2;
        key_len = view_width.saturating_sub(value_len);
    }
    let mut lines = Vec::new();
    for (key, value) in data.iter().skip(start).take(inner.height as usize) {
        let key = truncate_middle(key, key_len);
        let value = truncate_middle(value, value_len);
        let line = format!("{key:<width$} {value}", width = key_len);
        lines.push(Line::from(Span::styled(
            truncate_end(&line, inner.width as usize),
            Style::default().fg(pal.footer_fg).bg(bg),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(bg).fg(pal.footer_fg)),
        inner,
    );
    paint_border_bottom(
        frame,
        area,
        app,
        color,
        bg,
        &[format!("{}/{}", start + 1, len)],
    );
}

fn draw_footer_clipboard(frame: &mut Frame, app: &App, area: Rect) {
    let pal = app.palette;
    let color = pal.footer_border;
    let inner = footer_box(frame, app, area, "Clipboard", color);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let bg = pal.footer_bg;
    let base = Style::default().fg(pal.footer_fg).bg(bg);
    let paths: &[std::path::PathBuf] = app
        .unnamed
        .as_ref()
        .map(|reg| reg.paths.as_slice())
        .unwrap_or(&[]);
    if paths.is_empty() {
        let mut lines = vec![Line::from("")];
        if inner.height > 1 {
            lines.push(Line::from(Span::styled(
                " \u{f530}  No content in clipboard",
                base,
            )));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(bg)),
            inner,
        );
        return;
    }
    let mut lines = Vec::new();
    for path in paths.iter().take(inner.height as usize) {
        let meta = std::fs::symlink_metadata(path).ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let is_link = meta
            .as_ref()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let entry = Entry {
            name,
            path: path.clone(),
            is_dir,
            is_symlink: is_link,
            size: 0,
            modified: None,
            mode: 0,
        };
        let (icon, icon_color) = icon_for(&entry, &pal, app.cfg.nerdfont);
        let icon_part = if app.cfg.nerdfont {
            format!("{icon} ")
        } else {
            String::new()
        };
        let icon_w = str_width(&icon_part);
        let text = truncate_start(
            &path.display().to_string(),
            (inner.width as usize).saturating_sub(icon_w + 1),
        );
        lines.push(Line::from(vec![
            Span::styled(" ", base),
            Span::styled(icon_part, Style::default().fg(icon_color).bg(bg)),
            Span::styled(text, base),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(bg)),
        inner,
    );
}

fn draw_toast(frame: &mut Frame, app: &App, area: Rect) {
    let Some(msg) = app.message() else {
        return;
    };
    if area.width < 12 || area.height < 4 {
        return;
    }
    let pal = app.palette;
    let max_w = area.width.saturating_sub(4).min(64) as usize;
    let wrapped = wrap_text(&msg.text, max_w.saturating_sub(4));
    if wrapped.is_empty() {
        return;
    }
    let text_w = wrapped.iter().map(|l| str_width(l)).max().unwrap_or(0);
    let width = (text_w + 4).min(max_w).max(6) as u16;
    let height = (wrapped.len().min(area.height.saturating_sub(3) as usize) + 2) as u16;
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height + 1);
    let popup = Rect::new(x, y, width, height);
    let color = if msg.error {
        pal.error
    } else {
        pal.modal_border
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(color))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);
    let lines: Vec<Line> = wrapped
        .into_iter()
        .take(inner.height as usize)
        .map(|line| {
            Line::from(Span::styled(
                format!(" {line}"),
                Style::default()
                    .fg(if msg.error { pal.error } else { pal.modal_fg })
                    .bg(pal.modal_bg),
            ))
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        inner,
    );
}

fn draw_input_prompt(frame: &mut Frame, app: &App, area: Rect) {
    if area.width < 20 || area.height < 5 {
        return;
    }
    let pal = app.palette;
    let mode = app.vim.mode;
    let (title, prompt) = match mode {
        crate::vim::Mode::Command => ("Command", ": "),
        crate::vim::Mode::Shell => ("Shell", "> "),
        crate::vim::Mode::Rename => ("Rename", "rename: "),
        crate::vim::Mode::Create => ("Create", "new: "),
        _ => ("Input", ""),
    };
    let width = ((area.width as u32 * 60 / 100) as u16)
        .clamp(24, 76)
        .min(area.width.saturating_sub(4));
    let shell_line = usize::from(mode == crate::vim::Mode::Shell && app.shell_result.is_some());
    let height = (3 + shell_line) as u16;
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.modal_border))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    paint_border_top(frame, popup, app, pal.modal_border, pal.modal_bg, Some(title));
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let budget = (inner.width as usize).saturating_sub(str_width(prompt) + 1);
    let (shown, cursor_col) = visible_input(&app.vim.input, app.vim.input_cursor(), budget);
    let spans = vec![
        Span::styled(
            prompt,
            Style::default().fg(pal.top_path).bg(pal.modal_bg),
        ),
        Span::styled(
            shown,
            Style::default().fg(pal.modal_fg).bg(pal.modal_bg),
        ),
    ];
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(pal.modal_bg)),
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        },
    );
    let cx = inner.x + (str_width(prompt) + cursor_col) as u16;
    frame.set_cursor_position(Position::new(
        cx.min(inner.right().saturating_sub(1)),
        inner.y,
    ));
    if shell_line == 1 && inner.height >= 2 {
        if let Some((ok, result)) = &app.shell_result {
            let style = if *ok { pal.correct } else { pal.error };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(
                        " {}",
                        truncate_end(result, inner.width.saturating_sub(2) as usize)
                    ),
                    Style::default().fg(style).bg(pal.modal_bg),
                )))
                .style(Style::default().bg(pal.modal_bg)),
                Rect {
                    x: inner.x,
                    y: inner.y + 1,
                    width: inner.width,
                    height: 1,
                },
            );
        }
    }
}

pub fn meta_lines(app: &mut App) -> Vec<(String, String)> {
    let focus = app.panels[app.active]
        .current()
        .map(|entry| entry.path.clone());
    if focus != app.meta_cache_path {
        app.meta_cache_path = focus;
        app.meta_offset = 0;
        app.meta_cache = compute_meta(app);
    }
    app.meta_cache.clone()
}

fn compute_meta(app: &mut App) -> Vec<(String, String)> {
    use std::os::unix::fs::MetadataExt;
    let entry = match app.panels[app.active].current() {
        Some(entry) => entry.clone(),
        None => return Vec::new(),
    };
    let path = entry.path.clone();
    let file_size_use_si = app.cfg.file_size_use_si;
    let mut out: Vec<(String, String)> = Vec::new();
    if entry.is_symlink {
        let target = match std::fs::read_link(&path) {
            Ok(target) => target.display().to_string(),
            Err(_) => "Link file is broken!".to_string(),
        };
        out.push(("Path".to_string(), target));
        return out;
    }
    out.push(("Name".to_string(), entry.name.clone()));
    let size = if entry.is_dir {
        match app.cached_dir_size(&path) {
            Some(bytes) => fs::human_size_with(bytes, file_size_use_si),
            None => "calculating...".to_string(),
        }
    } else {
        fs::human_size_with(entry.size, file_size_use_si)
    };
    out.push(("Size".to_string(), size));
    let meta = std::fs::symlink_metadata(&path).ok();
    let modified = entry
        .modified
        .or_else(|| meta.as_ref().and_then(|m| m.modified().ok()));
    if let Some(modified) = modified {
        out.push((
            "Date Modified".to_string(),
            fs::format_system_time_long(modified),
        ));
    }
    let type_char = match &meta {
        Some(m) if m.is_symlink() => 'l',
        Some(m) if m.is_dir() => 'd',
        _ if entry.is_symlink => 'l',
        _ if entry.is_dir => 'd',
        _ => '-',
    };
    let mut permissions = String::new();
    permissions.push(type_char);
    permissions.push_str(&fs::mode_string(entry.mode));
    out.push(("Permissions".to_string(), permissions));
    if let Some(meta) = &meta {
        out.push(("Owner".to_string(), user_name(meta.uid())));
        out.push(("Group".to_string(), group_name(meta.gid())));
        out.push(("Inode".to_string(), meta.ino().to_string()));
        out.push(("Links".to_string(), meta.nlink().to_string()));
        if let Ok(created) = meta.created() {
            out.push((
                "Date Created".to_string(),
                fs::format_system_time_long(created),
            ));
        }
    }
    if path.is_file() {
        if let Ok(out_cmd) = std::process::Command::new("file")
            .args(["--mime-type", "-b"])
            .arg(&path)
            .output()
        {
            if out_cmd.status.success() {
                let mime = String::from_utf8_lossy(&out_cmd.stdout).trim().to_string();
                if !mime.is_empty() {
                    out.push(("MIME".to_string(), mime));
                }
            }
        }
    }
    let attributes = std::process::Command::new("lsattr")
        .arg("-d")
        .arg(&path)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .next()
                .map(str::to_string)
        })
        .unwrap_or_else(|| "-".repeat(22));
    out.push(("Attributes".to_string(), attributes));
    if app.cfg.enable_md5_checksum && path.is_file() {
        if let Some(sum) = md5_checksum(&path) {
            out.push(("MD5Checksum".to_string(), sum));
        }
    }
    if app.cfg.metadata && path.is_file() {
        out.extend(exiftool_fields(&path));
    }
    const PRIORITY: [&str; 12] = [
        "Name",
        "Size",
        "Date Modified",
        "Date Accessed",
        "Permissions",
        "Owner",
        "Group",
        "Attributes",
        "MD5Checksum",
        "Path",
        "Architecture",
        "MIME",
    ];
    out.sort_by_key(|(key, _)| {
        let priority = PRIORITY
            .iter()
            .position(|p| p == key)
            .unwrap_or(PRIORITY.len());
        (priority, key.to_lowercase())
    });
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
    let help_modal = matches!(app.modal, Some(Modal::Help(_)));
    let width = if help_modal {
        ((area.width as u32 * 72 / 100) as u16)
            .clamp(50, 110)
            .min(area.width.saturating_sub(4))
            .max(10)
    } else {
        ((area.width as u32 * 62 / 100) as u16)
            .clamp(40, 110)
            .min(area.width.saturating_sub(4))
            .max(10)
    };
    let height = if help_modal {
        ((area.height as u32 * 82 / 100) as u16)
            .clamp(14, 36)
            .min(area.height.saturating_sub(4))
            .max(8)
    } else {
        ((area.height as u32 * 55 / 100) as u16)
            .clamp(10, 24)
            .min(area.height.saturating_sub(4))
            .max(6)
    };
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
        Some(Modal::Rg(_)) => (SEARCH_ICON, "Search Content (rg)"),
        Some(Modal::Help(_)) => ("?", "Help"),
        Some(Modal::Meta(_)) => ("\u{f05a}", "Metadata"),
        Some(Modal::Sort(_)) => ("\u{f0dc}", "Sort"),
        Some(Modal::OpenWith(_)) => ("\u{f0ad}", "Open With"),
        Some(Modal::Cd(_)) => (DIR_ICON, "Jump to Directory"),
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
        let key_w = 26usize.min(inner.width.saturating_sub(2) as usize);
        let desc_w = (inner.width as usize).saturating_sub(key_w + 2);
        let lines: Vec<Line> = entries
            .iter()
            .skip(offset)
            .take(rows)
            .map(|row| match row {
                HelpRow::Header(title) => {
                    let label = format!(" {} ", title);
                    let used = str_width(&label);
                    let dashes = (inner.width as usize).saturating_sub(used + 1);
                    Line::from(vec![
                        Span::styled(
                            label,
                            Style::default()
                                .fg(pal.help_title)
                                .bg(pal.modal_bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            app.cfg.border_top.repeat(dashes),
                            Style::default().fg(pal.modal_border).bg(pal.modal_bg),
                        ),
                    ])
                }
                HelpRow::Entry(key, desc) => Line::from(vec![
                    Span::styled(
                        format!(" {:<width$}", key, width = key_w),
                        Style::default()
                            .fg(pal.help_hotkey)
                            .bg(pal.modal_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        truncate_end(desc, desc_w),
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg),
                    ),
                ]),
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

    if matches!(app.modal, Some(Modal::Meta(_))) {
        let start_y = sep_y + 1;
        let total_rows = popup.bottom().saturating_sub(1).saturating_sub(start_y) as usize;
        if total_rows < 2 {
            return;
        }
        let rows = total_rows - 1;
        app.meta_view_rows = rows;
        let lines_data = meta_lines(app);
        let len = lines_data.len();
        let cursor = match app.modal.as_ref() {
            Some(Modal::Meta(m)) => m.cursor.min(len.saturating_sub(1)),
            _ => 0,
        };
        let mut offset = match app.modal.as_ref() {
            Some(Modal::Meta(m)) => m.offset,
            _ => 0,
        };
        let max = len.saturating_sub(rows);
        offset = offset.min(max);
        if cursor < offset {
            offset = cursor;
        } else if rows > 0 && cursor >= offset + rows {
            offset = cursor + 1 - rows;
        }
        if let Some(Modal::Meta(m)) = app.modal.as_mut() {
            m.offset = offset;
        }
        let label_w = 12usize;
        let value_w = (inner.width as usize).saturating_sub(label_w + 2);
        let c_pending = matches!(app.modal.as_ref(), Some(Modal::Meta(m)) if m.c_pending);
        let lines: Vec<Line> = lines_data
            .iter()
            .enumerate()
            .skip(offset)
            .take(rows)
            .map(|(i, (label, value))| {
                let selected = i == cursor;
                let row_style = if selected {
                    Style::default()
                        .fg(pal.modal_fg)
                        .bg(pal.panel_border)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().bg(pal.modal_bg)
                };
                let key_style = if selected {
                    Style::default()
                        .fg(pal.help_hotkey)
                        .bg(pal.panel_border)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(pal.correct).bg(pal.modal_bg)
                };
                Line::from(vec![
                    Span::styled(
                        format!(" {}{:<width$}", if selected { "\u{258c} " } else { "  " }, label, width = label_w.saturating_sub(2)),
                        key_style,
                    ),
                    Span::styled(
                        format!(" {}", truncate_end(value, value_w.saturating_sub(1))),
                        Style::default().fg(pal.modal_fg).bg(row_style.bg.unwrap_or(pal.modal_bg)),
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
        let hint = if c_pending {
            " c: press c again to copy value · Esc cancel".to_string()
        } else {
            format!(
                " j/k move · h/l prev/next file · y copy line · cc copy value{} / {}",
                cursor + 1,
                len.max(1)
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_end(&hint, inner.width as usize),
                Style::default().fg(pal.cancel).bg(pal.modal_bg),
            )))
            .style(Style::default().bg(pal.modal_bg)),
            Rect {
                x: inner.x,
                y: start_y + rows as u16,
                width: inner.width,
                height: 1,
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
        Some(Modal::Rg(f)) => {
            let mut spans = vec![Span::styled(
                " (/) ",
                Style::default().fg(pal.modal_border),
            )];
            if f.query.is_empty() {
                spans.push(Span::styled(
                    "Type a pattern to search file contents".to_string(),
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
        Some(Modal::OpenWith(o)) => {
            let mut spans = vec![Span::styled(
                " > ",
                Style::default().fg(pal.modal_border),
            )];
            if o.query.is_empty() {
                spans.push(Span::styled(
                    "Type to filter programs".to_string(),
                    Style::default().fg(pal.cancel),
                ));
            } else {
                spans.push(Span::styled(
                    truncate_end(&o.query, inner.width.saturating_sub(4) as usize),
                    Style::default().fg(pal.modal_fg),
                ));
            }
            (o.query.clone(), 3usize, spans)
        }
        Some(Modal::Cd(c)) => {
            let mut spans = vec![Span::styled(
                " (/) ",
                Style::default().fg(pal.modal_border),
            )];
            if c.query.is_empty() {
                spans.push(Span::styled(
                    "Type a directory or path".to_string(),
                    Style::default().fg(pal.cancel),
                ));
            } else {
                spans.push(Span::styled(
                    truncate_end(&c.query, inner.width.saturating_sub(6) as usize),
                    Style::default().fg(pal.modal_fg),
                ));
            }
            (c.query.clone(), 5usize, spans)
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
        Some(Modal::Rg(f)) => {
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
                    if f.query.trim().is_empty() {
                        " Type a pattern to search file contents"
                    } else {
                        " No matches found"
                    },
                    Style::default().fg(pal.cancel),
                )));
            } else {
                let end = (f.offset + list_h as usize).min(f.results.len());
                for i in f.offset..end {
                    let hit = &f.results[i];
                    let style = if i == f.cursor {
                        Style::default()
                            .fg(pal.cursor)
                            .bg(pal.modal_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg)
                    };
                    let rel = hit
                        .path
                        .strip_prefix(&f.cwd)
                        .unwrap_or(&hit.path)
                        .display()
                        .to_string();
                    let (num, text) = hit.line.clone().unwrap_or((0, String::new()));
                    let label = format!("{rel}:{num}: {text}");
                    lines.push(Line::from(Span::styled(
                        format!(
                            " {}",
                            truncate_end(&label, inner.width.saturating_sub(2) as usize)
                        ),
                        style,
                    )));
                }
            }
        }
        Some(Modal::OpenWith(o)) => {
            let indices = o.visible_indices();
            o.clamp_offset(list_h as usize, indices.len());
            if indices.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No matching programs",
                    Style::default().fg(pal.cancel),
                )));
            } else {
                let end = (o.offset + list_h as usize).min(indices.len());
                for i in o.offset..end {
                    let choice = &o.all[indices[i]];
                    let style = if i == o.cursor {
                        Style::default()
                            .fg(pal.cursor)
                            .bg(pal.modal_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg)
                    };
                    let detail_style = if i == o.cursor {
                        Style::default().fg(pal.hint).bg(pal.modal_bg)
                    } else {
                        Style::default().fg(pal.cancel).bg(pal.modal_bg)
                    };
                    let name_w = 30usize.min((inner.width as usize).saturating_sub(8));
                    let detail_w = (inner.width as usize).saturating_sub(name_w + 4);
                    lines.push(Line::from(vec![
                        Span::raw(" "),
                        Span::styled(
                            format!("{:<width$}", truncate_end(&choice.name, name_w), width = name_w),
                            style,
                        ),
                        Span::styled(
                            format!("  {}", truncate_end(&choice.detail, detail_w)),
                            detail_style,
                        ),
                    ]));
                }
            }
        }
        Some(Modal::Cd(c)) => {
            let indices = c.visible_indices();
            c.clamp_offset(list_h as usize, indices.len());
            if indices.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No matching directories",
                    Style::default().fg(pal.cancel),
                )));
            } else {
                let end = (c.offset + list_h as usize).min(indices.len());
                for i in c.offset..end {
                    let path = &c.dirs[indices[i]];
                    let rel = path
                        .strip_prefix(&c.cwd)
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_else(|_| path.to_string_lossy().to_string());
                    let style = if i == c.cursor {
                        Style::default()
                            .fg(pal.cursor)
                            .bg(pal.modal_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(pal.modal_fg).bg(pal.modal_bg)
                    };
                    let mut spans = vec![Span::raw(" ")];
                    if app.cfg.nerdfont {
                        spans.push(Span::styled(
                            format!("{} ", DIR_ICON),
                            Style::default().fg(pal.dir_icon),
                        ));
                    }
                    spans.push(Span::styled(
                        truncate_end(&rel, inner.width.saturating_sub(4) as usize),
                        style,
                    ));
                    lines.push(Line::from(spans));
                }
            }
        }
        Some(Modal::Help(_)) | Some(Modal::Meta(_)) | Some(Modal::Sort(_)) | None => {}
    }
    if let Some(Modal::OpenWith(o)) = app.modal.as_ref() {
        let ext = o
            .target
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_else(|| "(no extension)".to_string());
        if lines.len() >= list_h as usize {
            lines.truncate((list_h as usize).saturating_sub(1));
        }
        lines.push(Line::from(Span::styled(
            truncate_end(
                &format!(" Enter open · ctrl+s set default for .{ext} · Esc cancel"),
                inner.width as usize,
            ),
            Style::default().fg(pal.cancel).bg(pal.modal_bg),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        list_area,
    );
}

fn draw_which_key(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    title: &str,
    entries: &[(&str, &str)],
) {
    if area.width < 24 || area.height < 5 || entries.is_empty() {
        return;
    }
    let pal = app.palette;
    let max_rows = 8usize;
    let cols = entries.len().div_ceil(max_rows);
    let rows = entries.len().min(max_rows);
    let key_w = entries
        .iter()
        .map(|(key, _)| str_width(key))
        .max()
        .unwrap_or(1)
        .min(14)
        .max(3);
    let desc_w = 30usize;
    let col_w = key_w + desc_w + 4;
    let width = ((col_w * cols + 2) as u16)
        .min(area.width.saturating_sub(2))
        .max(16);
    let height = (rows as u16 + 2)
        .min(area.height.saturating_sub(2))
        .max(4);
    let popup = Rect::new(
        area.x + 1,
        area.y + area.height.saturating_sub(height + 1),
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(app.border)
        .border_style(Style::default().fg(pal.modal_border))
        .style(Style::default().bg(pal.modal_bg).fg(pal.modal_fg))
        .title(Line::from(Span::styled(
            format!(" {}  which-key ", title),
            Style::default()
                .fg(pal.help_title)
                .bg(pal.modal_bg)
                .add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let avail_w = inner.width as usize;
    let actual_desc_w = if cols == 1 {
        desc_w.min(avail_w.saturating_sub(key_w + 3)).max(4)
    } else {
        desc_w.min((avail_w / cols).saturating_sub(key_w + 3)).max(4)
    };
    let mut lines: Vec<Line> = Vec::new();
    for row in 0..rows {
        let mut spans: Vec<Span> = Vec::new();
        for col in 0..cols {
            let idx = col * max_rows + row;
            if let Some((key, desc)) = entries.get(idx) {
                spans.push(Span::styled(
                    format!(" {:<width$} ", key, width = key_w),
                    Style::default()
                        .fg(pal.help_hotkey)
                        .bg(pal.modal_bg)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    truncate_end(desc, actual_desc_w),
                    Style::default().fg(pal.modal_fg).bg(pal.modal_bg),
                ));
                spans.push(Span::raw("  "));
            }
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(pal.modal_bg)),
        inner,
    );
}
