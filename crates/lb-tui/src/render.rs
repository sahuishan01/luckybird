use lb_core::{Buffer, Selection};
use ratatui::{
    buffer::Buffer as RatBuf,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Widget,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::overlay::{self, OverlayModel};
use crate::statusline::StatusLine;

// ─── Data types consumed by the render layer ────────────────────────────────

/// A syntax-highlight span: byte range plus foreground colour. Spans must be
/// sorted by `start` and must not overlap.
#[derive(Debug, Clone)]
pub struct Highlight {
    pub start: usize,
    pub end: usize,
    pub rgb: (u8, u8, u8),
}

/// LSP diagnostic attached to a byte range.
/// Produced by lb-lsp (LB-0006); ignored until then.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub start: usize,
    pub end: usize,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

/// One entry of the top buffer bar.
#[derive(Debug, Clone)]
pub struct TabItem {
    pub label: String,
    pub active: bool,
    /// Highlighted by keyboard focus.
    pub selected: bool,
}

// ─── View ────────────────────────────────────────────────────────────────────

/// Everything the render layer needs for one frame. Built per-frame by lb-app;
/// never stored across frames.
pub struct View<'a> {
    pub buffer: &'a Buffer,
    pub selection: &'a Selection,
    /// Syntax highlights (sorted, non-overlapping).
    pub highlights: &'a [Highlight],
    /// LSP diagnostics (empty until lb-lsp is wired in).
    pub diagnostics: &'a [Diagnostic],
    pub status: StatusLine,
    /// Index of the first visible line (0-based).
    pub scroll_offset: usize,
    /// Overlay card drawn on top of the editor, if open.
    pub overlay: Option<&'a OverlayModel>,
    /// Left-hand panel, if shown.
    pub sidebar: Option<&'a OverlayModel>,
    /// One-row bar of open buffers above the text, if shown.
    pub tabs: Option<&'a [TabItem]>,
    /// Set while a panel has keyboard focus.
    pub hide_cursor: bool,
}

// ─── Editor widget ───────────────────────────────────────────────────────────

/// A full-screen editor widget (buffer + status line).
/// Split into a gutter, text area, and a status bar and a 1-row shortcut hint bar.
pub struct EditorWidget<'a> {
    view: &'a View<'a>,
}

impl<'a> EditorWidget<'a> {
    pub fn new(view: &'a View<'a>) -> Self {
        Self { view }
    }
}

impl Widget for EditorWidget<'_> {
    fn render(self, area: Rect, buf: &mut RatBuf) {
        let areas = areas(self.view, area);
        if let (Some(rect), Some(tabs)) = (areas.tabs, self.view.tabs) {
            render_tabs(tabs, rect, buf);
        }
        if let (Some(rect), Some(model)) = (areas.sidebar, self.view.sidebar) {
            overlay::render_sidebar(model, rect, buf);
        }
        render_content(self.view, areas.text, buf);
        render_statusline(&self.view.status, areas.status, buf);
        render_hints(&self.view.status, areas.hint, buf);
    }
}

/// Where each part of the screen goes.
struct Areas {
    tabs: Option<Rect>,
    sidebar: Option<Rect>,
    text: Rect,
    status: Rect,
    hint: Rect,
}

const SIDEBAR_MAX_WIDTH: u16 = 32;
/// Terminals narrower than this have no room for a sidebar.
const SIDEBAR_MIN_SCREEN: u16 = 30;

fn areas(view: &View, area: Rect) -> Areas {
    let tab_rows = u16::from(view.tabs.is_some() && area.height > 3);
    let body_height = area.height.saturating_sub(2 + tab_rows);
    let row = |y: u16| Rect { y: area.y + y, height: u16::from(y < area.height), ..area };

    let body = Rect { y: area.y + tab_rows, height: body_height, ..area };
    let side_width = if view.sidebar.is_some() && area.width >= SIDEBAR_MIN_SCREEN {
        SIDEBAR_MAX_WIDTH.min(area.width / 3)
    } else {
        0
    };

    Areas {
        tabs: (tab_rows > 0).then(|| row(0)),
        sidebar: (side_width > 0).then(|| Rect { width: side_width, ..body }),
        text: Rect { x: body.x + side_width, width: body.width - side_width, ..body },
        status: row(tab_rows + body_height),
        hint: row(tab_rows + body_height + 1),
    }
}

fn render_tabs(tabs: &[TabItem], area: Rect, buf: &mut RatBuf) {
    let bar = Style::new().bg(Color::Rgb(24, 28, 38)).fg(Color::Rgb(150, 160, 180));
    buf.set_string(area.x, area.y, " ".repeat(area.width as usize), bar);

    // Scroll so the focused tab (or else the active one) is on screen.
    let target = tabs
        .iter()
        .position(|t| t.selected)
        .or_else(|| tabs.iter().position(|t| t.active))
        .unwrap_or(0);
    let width_of = |t: &TabItem| t.label.width() as u16 + 3;
    let mut first = 0;
    while first < target
        && tabs.iter().take(target + 1).skip(first).map(width_of).sum::<u16>() > area.width
    {
        first += 1;
    }

    let mut x = area.x;
    for tab in tabs.iter().skip(first) {
        if x >= area.right() {
            break;
        }
        let style = if tab.selected {
            Style::new().bg(Color::Rgb(70, 90, 140)).fg(Color::White).add_modifier(Modifier::BOLD)
        } else if tab.active {
            Style::new().bg(Color::Rgb(50, 60, 80)).fg(Color::White)
        } else {
            bar
        };
        let text = format!(" {} ", tab.label);
        buf.set_stringn(x, area.y, &text, (area.right() - x) as usize, style);
        x = x.saturating_add(width_of(tab));
    }
}

// ─── render_frame (called by Tui::render) ───────────────────────────────────

/// Top-level render entry point: draws the editor widget and positions the
/// terminal cursor.
pub fn render_frame(frame: &mut Frame, view: &View) {
    let area = frame.area();
    frame.render_widget(EditorWidget::new(view), area);
    if let Some(model) = view.overlay {
        overlay::render(model, area, frame.buffer_mut());
        return;
    }
    if view.hide_cursor {
        return;
    }

    // Position the terminal cursor.
    if let Some(pos) = cursor_screen_pos(view, areas(view, area).text) {
        frame.set_cursor_position(pos);
    }
}

// ─── Content area ────────────────────────────────────────────────────────────

fn render_content(view: &View, area: Rect, buf: &mut RatBuf) {
    let gutter_w = gutter_width(view.buffer.len_lines());

    let areas = Layout::horizontal([
        Constraint::Length(gutter_w),
        Constraint::Fill(1),
    ])
    .split(area);

    match areas.as_ref() {
        [gutter_area, text_area] => {
            render_gutter(view, *gutter_area, buf);
            render_text(view, *text_area, buf);
        }
        _ => {}
    }
}

fn render_gutter(view: &View, area: Rect, buf: &mut RatBuf) {
    let cursor_line = view
        .buffer
        .byte_to_line(view.selection.cursor())
        .unwrap_or(0);
    let digits = (gutter_width(view.buffer.len_lines()) as usize).saturating_sub(1);

    for screen_row in 0..(area.height as usize) {
        let line_idx = view.scroll_offset + screen_row;
        let y = area.top() + screen_row as u16;

        if line_idx < view.buffer.len_lines() {
            let num = format!("{:>digits$} ", line_idx + 1);
            let style = if line_idx == cursor_line {
                Style::new().fg(Color::Yellow)
            } else {
                Style::new().fg(Color::DarkGray)
            };
            buf.set_string(area.left(), y, &num, style);
        } else {
            buf.set_string(area.left(), y, "~ ", Style::new().fg(Color::DarkGray));
        }
    }
}

fn render_text(view: &View, area: Rect, buf: &mut RatBuf) {
    let cursor_byte = view.selection.cursor();
    let cursor_line = view.buffer.byte_to_line(cursor_byte).unwrap_or(0);
    let cursor_line_start = view.buffer.line_to_byte(cursor_line).unwrap_or(0);

    for screen_row in 0..(area.height as usize) {
        let line_idx = view.scroll_offset + screen_row;
        let y = area.top() + screen_row as u16;

        let Some(rope_line) = view.buffer.line(line_idx) else {
            continue;
        };

        let line_str = rope_line.to_string();
        let line_text = line_str.trim_end_matches(['\n', '\r']);

        // Cursor-line highlight
        let line_style = if line_idx == cursor_line {
            Style::new().bg(Color::Rgb(40, 40, 50))
        } else {
            Style::default()
        };

        // Fill the line background
        let filler = " ".repeat(area.width as usize);
        buf.set_string(area.left(), y, &filler, line_style);

        // Selection highlight for this line
        let sel_ranges: Vec<(usize, usize)> = view
            .selection
            .ranges()
            .iter()
            .filter_map(|r| {
                if r.is_empty() {
                    return None;
                }
                let line_start = view.buffer.line_to_byte(line_idx).unwrap_or(0);
                let line_end = view
                    .buffer
                    .line_to_byte(line_idx + 1)
                    .unwrap_or(view.buffer.len_bytes());
                let sel_start = r.start().max(line_start);
                let sel_end = r.end().min(line_end);
                if sel_start < sel_end {
                    Some((sel_start - line_start, sel_end - line_start))
                } else {
                    None
                }
            })
            .collect();

        // Write text with syntax colours and selection highlight per character.
        let line_abs_start = view.buffer.line_to_byte(line_idx).unwrap_or(0);
        let mut span_idx = view.highlights.partition_point(|h| h.end <= line_abs_start);
        let mut visual_col: u16 = 0;
        let mut byte_pos: usize = 0;
        for ch in line_text.chars() {
            if visual_col >= area.width {
                break;
            }
            let ch_w = UnicodeWidthStr::width(ch.encode_utf8(&mut [0u8; 4])) as u16;
            let in_sel = sel_ranges
                .iter()
                .any(|(s, e)| byte_pos >= *s && byte_pos < *e);

            let abs = line_abs_start + byte_pos;
            while view.highlights.get(span_idx).is_some_and(|h| h.end <= abs) {
                span_idx += 1;
            }
            let fg = view
                .highlights
                .get(span_idx)
                .filter(|h| h.start <= abs)
                .map(|h| Color::Rgb(h.rgb.0, h.rgb.1, h.rgb.2));

            let style = if in_sel {
                Style::new().bg(Color::Rgb(60, 90, 120))
            } else {
                line_style
            };
            let style = match fg {
                Some(fg) => style.fg(fg),
                None => style,
            };

            buf.set_string(area.left() + visual_col, y, &ch.to_string(), style);
            visual_col += ch_w.max(1);
            byte_pos += ch.len_utf8();
        }
    }

    // Draw cursor glyph on top.
    let cursor_col_byte =
        cursor_byte.saturating_sub(cursor_line_start);
    let cursor_visual_col = byte_to_visual_col(
        view.buffer
            .line(cursor_line)
            .map(|s| s.to_string())
            .unwrap_or_default()
            .trim_end_matches(['\n', '\r']),
        cursor_col_byte,
    );
    let cursor_screen_row = cursor_line.saturating_sub(view.scroll_offset) as u16;
    if cursor_line >= view.scroll_offset
        && cursor_screen_row < area.height
        && cursor_visual_col < area.width
    {
        let cell_x = area.left() + cursor_visual_col;
        let cell_y = area.top() + cursor_screen_row;
        let cursor_style = Style::new()
            .fg(Color::Black)
            .bg(Color::White)
            .add_modifier(Modifier::BOLD);
        // Get the char currently at cursor position to show it inverted.
        let ch_str: String = view
            .buffer
            .line(cursor_line)
            .and_then(|s| {
                let raw = s.to_string();
                let text = raw.trim_end_matches(['\n', '\r']);
                text.get(cursor_col_byte..)
                    .and_then(|s| s.chars().next())
                    .map(|c| c.to_string())
            })
            .unwrap_or_else(|| " ".to_string());
        buf.set_string(cell_x, cell_y, &ch_str, cursor_style);
    }
}

// ─── Status line ─────────────────────────────────────────────────────────────

fn render_statusline(status: &StatusLine, area: Rect, buf: &mut RatBuf) {
    if area.height == 0 {
        return;
    }
    let bg = Style::new().bg(Color::Rgb(50, 60, 80)).fg(Color::White);

    // Fill background
    let filler = " ".repeat(area.width as usize);
    buf.set_string(area.left(), area.top(), &filler, bg);

    if let Some(prompt) = &status.prompt {
        // Command or search prompt: show raw prompt string.
        buf.set_string(area.left(), area.top(), prompt, bg);
    } else {
        let left = status.left_text();
        let right = status.right_text();
        let right_x = area
            .right()
            .saturating_sub(right.width() as u16);
        buf.set_string(area.left(), area.top(), &left, bg);
        buf.set_string(right_x, area.top(), &right, bg);
    }
}

fn render_hints(status: &StatusLine, area: Rect, buf: &mut RatBuf) {
    if area.height == 0 {
        return;
    }
    let style = Style::new().bg(Color::Rgb(30, 36, 48)).fg(Color::Rgb(150, 160, 180));
    let filler = " ".repeat(area.width as usize);
    buf.set_string(area.left(), area.top(), &filler, style);
    buf.set_string(area.left(), area.top(), status.hint_text(), style);
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Width of the gutter: number of digits in the last line number + one space.
fn gutter_width(line_count: usize) -> u16 {
    let digits = if line_count == 0 {
        1u16
    } else {
        line_count.ilog10() as u16 + 1
    };
    digits + 1 // trailing space
}

/// Convert a UTF-8 byte column to a visual (terminal cell) column.
fn byte_to_visual_col(line: &str, byte_col: usize) -> u16 {
    let prefix = line.get(..byte_col).unwrap_or(line);
    UnicodeWidthStr::width(prefix) as u16
}

/// Calculate where the terminal cursor should appear on screen.
fn cursor_screen_pos(view: &View, area: Rect) -> Option<ratatui::layout::Position> {
    let cursor_byte = view.selection.cursor();
    let cursor_line = view.buffer.byte_to_line(cursor_byte)?;

    if cursor_line < view.scroll_offset {
        return None;
    }
    let screen_row = cursor_line - view.scroll_offset;
    let content_height = area.height as usize; // `area` is the text area only
    if screen_row >= content_height {
        return None;
    }

    let line_start = view.buffer.line_to_byte(cursor_line).unwrap_or(0);
    let col_byte = cursor_byte.saturating_sub(line_start);
    let line_str = view
        .buffer
        .line(cursor_line)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let line_text = line_str.trim_end_matches(['\n', '\r']);
    let gutter_w = gutter_width(view.buffer.len_lines());
    let visual_col = byte_to_visual_col(line_text, col_byte);

    Some(ratatui::layout::Position {
        x: area.left().saturating_add(gutter_w).saturating_add(visual_col),
        y: area.top() + screen_row as u16,
    })
}

// ─── Line (unused helper kept for future highlight spans) ────────────────────

#[allow(dead_code)]
fn styled_line<'a>(text: &'a str, style: Style) -> Line<'a> {
    Line::from(Span::styled(text, style))
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use lb_core::{Buffer, Selection};
    use ratatui::{backend::TestBackend, Terminal};

    fn test_view<'a>(
        buf: &'a Buffer,
        sel: &'a Selection,
        status: StatusLine,
    ) -> View<'a> {
        View {
            buffer: buf,
            selection: sel,
            highlights: &[],
            diagnostics: &[],
            status,
            scroll_offset: 0,
            overlay: None,
            sidebar: None,
            tabs: None,
            hide_cursor: false,
        }
    }

    #[test]
    fn render_smoke_does_not_panic() {
        let buf = Buffer::from_str("hello\nworld\n");
        let sel = Selection::point(0);
        let status = StatusLine { filename: Some("test.rs".into()), ..StatusLine::new() };
        let view = test_view(&buf, &sel, status);

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_frame(f, &view))
            .unwrap();
    }

    #[test]
    fn highlighted_text_gets_its_colour() {
        let buf = Buffer::from_str("def f():\n    return 1\n");
        let sel = Selection::point(8);
        let spans = [
            Highlight { start: 0, end: 3, rgb: (198, 120, 221) },
            Highlight { start: 13, end: 19, rgb: (198, 120, 221) },
        ];
        let mut view = test_view(&buf, &sel, StatusLine::new());
        view.highlights = &spans;

        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal.draw(|f| render_frame(f, &view)).unwrap();
        let out = terminal.backend().buffer().clone();

        // Gutter is 2 columns wide for a 3-line buffer: text starts at x = 2.
        let fg = |x: u16, y: u16| out[(x, y)].fg;
        let purple = Color::Rgb(198, 120, 221);
        assert_eq!(fg(2, 0), purple, "'d' of def");
        assert_eq!(fg(4, 0), purple, "'f' of def");
        assert_ne!(fg(6, 0), purple, "'f' after the keyword");
        assert_eq!(fg(2 + 4, 1), purple, "'r' of return");
    }

    #[test]
    fn sidebar_and_tabs_shift_the_text_area() {
        let buf = Buffer::from_str("hello\nworld\n");
        let sel = Selection::point(0);
        let panel = OverlayModel {
            title: "Explorer".into(),
            rows: vec![crate::overlay::OverlayRow { text: "+ src/".into(), selectable: true }],
            selected: Some(0),
            input: None,
            footer: "footer".into(),
        };
        let tabs = [
            TabItem { label: "one.rs".into(), active: true, selected: false },
            TabItem { label: "two.py".into(), active: false, selected: false },
        ];
        let mut view = test_view(&buf, &sel, StatusLine::new());
        view.sidebar = Some(&panel);
        view.tabs = Some(&tabs);

        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        terminal.draw(|f| render_frame(f, &view)).unwrap();
        let out = terminal.backend().buffer().clone();
        let line = |y: u16| (0..60).map(|x| out[(x, y)].symbol().to_owned()).collect::<String>();

        assert!(line(0).contains(" one.rs ") && line(0).contains(" two.py "));
        // Sidebar is a third of the screen: 20 columns, text starts after it.
        assert!(line(1).starts_with("> + src/"), "{}", line(1));
        let column = line(1).find("hello").map(|byte| line(1)[..byte].chars().count());
        assert_eq!(column, Some(22), "{}", line(1));
        assert!(line(8).contains("[No Name]"), "status row: {}", line(8));
        let cursor = terminal.get_cursor_position().unwrap();
        assert_eq!((cursor.x, cursor.y), (22, 1));
    }

    #[test]
    fn tiny_screen_with_panels_does_not_panic() {
        let buf = Buffer::from_str("x\n");
        let sel = Selection::point(0);
        let panel = OverlayModel {
            title: "E".into(),
            rows: Vec::new(),
            selected: None,
            input: Some("q".into()),
            footer: "f".into(),
        };
        let tabs = [TabItem { label: "a-very-long-file-name.rs".into(), active: true, selected: true }];
        for (w, h) in [(1, 1), (10, 2), (31, 4), (40, 5)] {
            let mut view = test_view(&buf, &sel, StatusLine::new());
            view.sidebar = Some(&panel);
            view.tabs = Some(&tabs);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| render_frame(f, &view)).unwrap();
        }
    }

    #[test]
    fn render_empty_buffer() {
        let buf = Buffer::new();
        let sel = Selection::point(0);
        let view = test_view(&buf, &sel, StatusLine::new());

        let backend = TestBackend::new(40, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_frame(f, &view))
            .unwrap();
    }

    #[test]
    fn gutter_width_scales_with_line_count() {
        assert_eq!(gutter_width(9), 2);   // 1 digit + space
        assert_eq!(gutter_width(10), 3);  // 2 digits + space
        assert_eq!(gutter_width(100), 4); // 3 digits + space
    }

    #[test]
    fn byte_to_visual_col_ascii() {
        assert_eq!(byte_to_visual_col("hello", 3), 3);
    }

    #[test]
    fn byte_to_visual_col_multibyte() {
        // "A😀B": A(1) + 😀(4 bytes, 2 cells) + B(1)
        let s = "A\u{1F600}B";
        assert_eq!(byte_to_visual_col(s, 1), 1); // before 😀
        assert_eq!(byte_to_visual_col(s, 5), 3); // before B (2 cells for emoji)
    }
}
