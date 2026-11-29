//! Normal and Visual mode key sequences: counts (`3j`), operators with motions
//! (`dw`, `c$`, `yy`), find (`f`, `t`) and the single-key editing commands.
//! Two-key sequences typed in Insert mode (such as `jk`) are matched here too.
//!
//! A key the user or the defaults bind keeps its binding, except while an
//! operator or a find is waiting for it.

use std::time::{Duration, Instant};

use lb_core::{move_word_backward, move_word_end, move_word_forward};

use super::*;

/// The longest pause between the two keys of an Insert mode sequence.
const SEQUENCE_TIMEOUT: Duration = Duration::from_millis(1000);
const MAX_COUNT: usize = 9999;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    Delete,
    Change,
    Yank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Motion {
    Left,
    Right,
    Down,
    Up,
    WordForward,
    WordBack,
    WordEnd,
    LineStart,
    FirstNonBlank,
    LineEnd,
    FirstLine,
    LastLine,
    ParagraphBack,
    ParagraphForward,
    Matching,
    /// `f`, `t`, `F` or `T` and the character looked for.
    Find(char, char),
}

/// How an operator treats the span between the cursor and a motion's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Up to, not including, the character at the far end.
    Exclusive,
    Inclusive,
    /// Whole lines.
    Lines,
}

/// Keys typed so far of an unfinished command.
#[derive(Default)]
pub(super) struct Pending {
    count: Option<usize>,
    /// The operator and the count typed before it.
    operator: Option<(Operator, Option<usize>)>,
    /// `g`, `i`, `r`, `f`, `t`, `F` or `T` waiting for the next key.
    prefix: Option<char>,
}

pub(super) enum Handled {
    Done,
    /// Dispatch the key through the bindings, this many times.
    Pass(usize),
}

// ─── Text positions ──────────────────────────────────────────────────────────

fn line_start(text: &str, at: usize) -> usize {
    text.get(..at).and_then(|t| t.rfind('\n')).map_or(0, |i| i + 1)
}

/// The position of the line's newline, or the end of the text.
fn line_end(text: &str, at: usize) -> usize {
    text.get(at..).and_then(|t| t.find('\n')).map_or(text.len(), |i| at + i)
}

fn first_non_blank(text: &str, at: usize) -> usize {
    let start = line_start(text, at);
    let line = text.get(start..line_end(text, at)).unwrap_or_default();
    start + (line.len() - line.trim_start().len())
}

fn next_char(text: &str, at: usize) -> usize {
    at + text.get(at..).and_then(|t| t.chars().next()).map_or(0, char::len_utf8)
}

fn previous_char(text: &str, at: usize) -> usize {
    text.get(..at)
        .and_then(|t| t.chars().next_back())
        .map_or(0, |c| at - c.len_utf8())
}

/// Start of the line `count` lines below (or above) the one holding `at`.
fn line_offset(text: &str, at: usize, count: usize, down: bool) -> usize {
    let mut start = line_start(text, at);
    for _ in 0..count {
        if down {
            let end = line_end(text, start);
            if end >= text.len() {
                break;
            }
            start = end + 1;
        } else if start == 0 {
            break;
        } else {
            start = line_start(text, start - 1);
        }
    }
    start
}

/// Start of the next (or previous) blank line outside the current run of them.
fn paragraph(text: &str, at: usize, forward: bool) -> usize {
    let blank = |start: usize| text.get(start..line_end(text, start)).is_some_and(|l| l.trim().is_empty());
    let mut start = line_start(text, at);
    let mut left_blank_run = !blank(start);
    loop {
        let next = line_offset(text, start, 1, forward);
        if next == start || next >= text.len() {
            return if forward { text.len() } else { 0 };
        }
        start = next;
        if !blank(start) {
            left_blank_run = true;
        } else if left_blank_run {
            return start;
        }
    }
}

/// The bracket matching the first one at or after `at` on its line.
fn matching_bracket(text: &str, at: usize) -> Option<usize> {
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
    let line = text.get(at..line_end(text, at))?;
    let (offset, bracket) = line
        .char_indices()
        .find(|(_, c)| PAIRS.iter().any(|(o, e)| c == o || c == e))?;
    let from = at + offset;
    let &(open, close) = PAIRS.iter().find(|(o, c)| *o == bracket || *c == bracket)?;
    let mut depth = 0usize;
    let mut scan = |(i, c): (usize, char), deeper: char, shallower: char| {
        if c == deeper {
            depth += 1;
        } else if c == shallower {
            depth = depth.saturating_sub(1);
        }
        (depth == 0).then_some(i)
    };
    if bracket == open {
        text.get(from..)?
            .char_indices()
            .find_map(|(i, c)| scan((from + i, c), open, close))
    } else {
        text.get(..from + bracket.len_utf8())?
            .char_indices()
            .rev()
            .find_map(|item| scan(item, close, open))
    }
}

/// Where the `count`-th `wanted` is on the cursor's line, as `f t F T` see it.
fn find_on_line(text: &str, at: usize, how: char, wanted: char, count: usize) -> Option<usize> {
    if how.is_lowercase() {
        let from = next_char(text, at);
        let line = text.get(from..line_end(text, at))?;
        let (i, _) = line.char_indices().filter(|(_, c)| *c == wanted).nth(count - 1)?;
        let found = from + i;
        Some(if how == 't' { previous_char(text, found) } else { found })
    } else {
        let start = line_start(text, at);
        let line = text.get(start..at)?;
        let (i, _) = line.char_indices().rev().filter(|(_, c)| *c == wanted).nth(count - 1)?;
        let found = start + i;
        Some(if how == 'T' { next_char(text, found) } else { found })
    }
}

/// Where `motion` leads from `at`, repeated `count` times.
fn target(
    buffer: &Buffer,
    text: &str,
    at: usize,
    motion: Motion,
    count: Option<usize>,
) -> Option<(usize, Kind)> {
    let times = count.unwrap_or(1);
    let repeat = |step: &dyn Fn(usize) -> usize| (0..times).fold(at, |pos, _| step(pos));
    let word = |motion: fn(&Selection, &Buffer) -> Selection| {
        repeat(&|pos| motion(&Selection::point(pos), buffer).cursor())
    };
    Some(match motion {
        Motion::Left => (
            repeat(&|p| previous_char(text, p).max(line_start(text, at))),
            Kind::Exclusive,
        ),
        Motion::Right => (repeat(&|p| next_char(text, p).min(line_end(text, at))), Kind::Exclusive),
        Motion::Down => (line_offset(text, at, times, true), Kind::Lines),
        Motion::Up => (line_offset(text, at, times, false), Kind::Lines),
        Motion::WordForward => (word(move_word_forward), Kind::Exclusive),
        Motion::WordBack => (word(move_word_backward), Kind::Exclusive),
        Motion::WordEnd => (word(move_word_end), Kind::Inclusive),
        Motion::LineStart => (line_start(text, at), Kind::Exclusive),
        Motion::FirstNonBlank => (first_non_blank(text, at), Kind::Exclusive),
        Motion::LineEnd => {
            let last = line_offset(text, at, times - 1, true);
            (line_end(text, last), Kind::Exclusive)
        }
        Motion::FirstLine | Motion::LastLine => {
            let line = match (count, motion) {
                (Some(n), _) => line_offset(text, 0, n.saturating_sub(1), true),
                (None, Motion::FirstLine) => 0,
                // A final newline does not start another line to go to.
                (None, _) => line_start(text, text.strip_suffix('\n').unwrap_or(text).len()),
            };
            (first_non_blank(text, line), Kind::Lines)
        }
        Motion::ParagraphBack => (repeat(&|p| paragraph(text, p, false)), Kind::Exclusive),
        Motion::ParagraphForward => (repeat(&|p| paragraph(text, p, true)), Kind::Exclusive),
        Motion::Matching => (matching_bracket(text, at)?, Kind::Inclusive),
        Motion::Find(how, wanted) => {
            let found = find_on_line(text, at, how, wanted, times)?;
            let kind = if how.is_lowercase() { Kind::Inclusive } else { Kind::Exclusive };
            (found, kind)
        }
    })
}

/// The bytes an operator covers between `at` and a motion's target.
fn span(text: &str, at: usize, to: usize, kind: Kind) -> (usize, usize) {
    let (low, high) = (at.min(to), at.max(to));
    match kind {
        Kind::Exclusive => (low, high),
        Kind::Inclusive => (low, next_char(text, high)),
        Kind::Lines => {
            let end = line_end(text, high);
            (line_start(text, low), (end + 1).min(text.len()))
        }
    }
}

/// The run of word characters, punctuation or blanks under the cursor.
fn inner_word(text: &str, at: usize) -> (usize, usize) {
    let class = |c: char| {
        if c.is_whitespace() {
            0
        } else if c.is_alphanumeric() || c == '_' {
            1
        } else {
            2
        }
    };
    let (start, end) = (line_start(text, at), line_end(text, at));
    let Some(here) = text.get(at..end).and_then(|t| t.chars().next()).map(class) else {
        return (at, at);
    };
    let before = text.get(start..at).unwrap_or_default();
    let low = at - before.chars().rev().take_while(|c| class(*c) == here).map(char::len_utf8).sum::<usize>();
    let after = text.get(at..end).unwrap_or_default();
    let high = at + after.chars().take_while(|c| class(*c) == here).map(char::len_utf8).sum::<usize>();
    (low, high)
}

/// Join the line at `at` with the next one. Returns the replaced span, the text
/// to put there and where the cursor goes.
fn join(text: &str, at: usize) -> Option<(usize, usize, &'static str)> {
    let end = line_end(text, at);
    if end + 1 >= text.len() {
        return None;
    }
    let rest = text.get(end + 1..line_end(text, end + 1))?;
    let skipped = rest.len() - rest.trim_start().len();
    let spaced = !rest.trim().is_empty()
        && !text.get(..end).is_some_and(|t| t.ends_with([' ', '\t', '\n']));
    Some((end, end + 1 + skipped, if spaced { " " } else { "" }))
}

fn swap_case(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_lowercase() {
                c.to_uppercase().collect::<Vec<_>>()
            } else {
                c.to_lowercase().collect()
            }
        })
        .collect()
}

fn motion_for(c: char) -> Option<Motion> {
    Some(match c {
        'h' => Motion::Left,
        'l' => Motion::Right,
        'j' => Motion::Down,
        'k' => Motion::Up,
        'w' => Motion::WordForward,
        'b' => Motion::WordBack,
        'e' => Motion::WordEnd,
        '0' => Motion::LineStart,
        '^' => Motion::FirstNonBlank,
        '$' => Motion::LineEnd,
        'G' => Motion::LastLine,
        '{' => Motion::ParagraphBack,
        '}' => Motion::ParagraphForward,
        '%' => Motion::Matching,
        _ => return None,
    })
}

// ─── Key handling ────────────────────────────────────────────────────────────

impl App {
    /// Interpret a key pressed in Normal or Visual mode.
    pub(super) fn normal_key(&mut self, key: &KeyEvent2) -> anyhow::Result<Handled> {
        let c = match key.code {
            KeyCode::Char(c) if !key.modifiers.ctrl && !key.modifiers.alt => c,
            _ => {
                let was_waiting = self.pending.operator.is_some() || self.pending.prefix.is_some();
                self.pending = Pending::default();
                // Escape only cancels the unfinished command.
                let cancelled = was_waiting && matches!(key.code, KeyCode::Escape);
                return Ok(if cancelled { Handled::Done } else { Handled::Pass(1) });
            }
        };
        let visual = matches!(self.mode, Mode::Visual | Mode::VisualLine);

        if let Some(prefix) = self.pending.prefix.take() {
            self.after_prefix(prefix, c)?;
            return Ok(Handled::Done);
        }
        if c.is_ascii_digit() && (c != '0' || self.pending.count.is_some()) {
            let digit = c.to_digit(10).map_or(0, |d| d as usize);
            let count = self.pending.count.unwrap_or(0) * 10 + digit;
            self.pending.count = Some(count.min(MAX_COUNT));
            return Ok(Handled::Done);
        }

        if let Some((operator, _)) = self.pending.operator {
            let doubled = matches!(
                (operator, c),
                (Operator::Delete, 'd') | (Operator::Change, 'c') | (Operator::Yank, 'y')
            );
            if doubled {
                let count = self.take_count().unwrap_or(1);
                self.operate_lines(operator, count)?;
            } else if matches!(c, 'g' | 'i' | 'f' | 't' | 'F' | 'T') {
                self.pending.prefix = Some(c);
            } else if let Some(motion) = motion_for(c) {
                self.run_motion(motion)?;
            } else {
                self.pending = Pending::default();
            }
            return Ok(Handled::Done);
        }

        // `5G` goes to line 5 even though `G` has a binding of its own.
        if c == 'G' && self.pending.count.is_some() {
            self.run_motion(Motion::LastLine)?;
            return Ok(Handled::Done);
        }
        let binding = format!("{}:{c}", self.mode.prefix());
        if self.keys.0.get(&binding).is_some_and(|b| !b.is_empty()) {
            return Ok(Handled::Pass(self.take_count().unwrap_or(1)));
        }

        match c {
            'd' | 'c' | 'y' if !visual => {
                let operator = match c {
                    'd' => Operator::Delete,
                    'c' => Operator::Change,
                    _ => Operator::Yank,
                };
                self.pending.operator = Some((operator, self.pending.count.take()));
            }
            'g' | 'f' | 't' | 'F' | 'T' => self.pending.prefix = Some(c),
            'r' if !visual => self.pending.prefix = Some(c),
            'c' | 's' if visual => {
                self.pending = Pending::default();
                self.copy_selection(true)?;
                self.mode = Mode::Insert;
            }
            _ => {
                if let Some(motion) = motion_for(c) {
                    self.run_motion(motion)?;
                } else if !visual && self.single_key(c)? {
                    self.pending = Pending::default();
                } else {
                    return Ok(Handled::Pass(self.take_count().unwrap_or(1)));
                }
            }
        }
        Ok(Handled::Done)
    }

    /// The count typed before and after the operator, multiplied.
    fn take_count(&mut self) -> Option<usize> {
        let before = self.pending.operator.and_then(|(_, n)| n);
        let after = self.pending.count.take();
        match (before, after) {
            (None, None) => None,
            (a, b) => Some((a.unwrap_or(1) * b.unwrap_or(1)).min(MAX_COUNT)),
        }
    }

    fn after_prefix(&mut self, prefix: char, c: char) -> anyhow::Result<()> {
        match (prefix, c) {
            ('g', 'g') => self.run_motion(Motion::FirstLine)?,
            ('g', 'd') if self.pending.operator.is_none() => {
                self.pending = Pending::default();
                self.execute(Command::GotoDefinition)?;
            }
            ('i', 'w') => {
                if let Some((operator, _)) = self.pending.operator {
                    let buf = &self.buffers[self.active];
                    let (start, end) = inner_word(&buf.buffer.to_string(), buf.selection.cursor());
                    self.pending = Pending::default();
                    self.operate(operator, start, end, false)?;
                }
            }
            ('r', wanted) => {
                let count = self.take_count().unwrap_or(1);
                self.replace_characters(wanted, count)?;
            }
            ('f' | 't' | 'F' | 'T', wanted) => self.run_motion(Motion::Find(prefix, wanted))?,
            _ => self.pending = Pending::default(),
        }
        Ok(())
    }

    /// Move the cursor, or hand the span to the waiting operator.
    fn run_motion(&mut self, mut motion: Motion) -> anyhow::Result<()> {
        let operator = self.pending.operator.map(|(op, _)| op);
        let count = self.take_count();
        self.pending = Pending::default();
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let at = buf.selection.cursor();
        let on_text = text.get(at..).and_then(|t| t.chars().next()).is_some_and(|c| !c.is_whitespace());
        // `cw` stops at the end of the word rather than eating the space after it.
        let change_word = operator == Some(Operator::Change) && motion == Motion::WordForward && on_text;
        if change_word {
            // From the last character of a word, `cw` changes only that one.
            let (_, end) = inner_word(&text, at);
            let mut to = end;
            for _ in 1..count.unwrap_or(1) {
                to = next_char(&text, move_word_end(&Selection::point(to - 1), &buf.buffer).cursor());
            }
            return self.operate(Operator::Change, at, to, false);
        }
        let Some((mut to, mut kind)) = target(&buf.buffer, &text, at, motion, count) else {
            return Ok(());
        };
        let Some(operator) = operator else {
            self.buffers[self.active].selection = Selection::point(to);
            self.ensure_cursor_visible();
            return Ok(());
        };
        // `dw` on the last word of a line leaves the line break alone.
        if motion == Motion::WordForward && to > line_end(&text, at) && count.unwrap_or(1) == 1 {
            to = line_end(&text, at);
            kind = Kind::Exclusive;
            motion = Motion::LineEnd;
        }
        let _ = motion;
        let (start, end) = span(&text, at, to, kind);
        self.operate(operator, start, end, kind == Kind::Lines)
    }

    fn operate_lines(&mut self, operator: Operator, count: usize) -> anyhow::Result<()> {
        self.pending = Pending::default();
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let at = buf.selection.cursor();
        let last = line_offset(&text, at, count - 1, true);
        let (start, end) = span(&text, at, last.max(at), Kind::Lines);
        self.operate(operator, start, end, true)
    }

    /// Apply `operator` to `start..end`. Deleted and changed text goes to the
    /// clipboard too, so it can be pasted back.
    fn operate(
        &mut self,
        operator: Operator,
        mut start: usize,
        end: usize,
        lines: bool,
    ) -> anyhow::Result<()> {
        let text = self.buffers[self.active].buffer.to_string();
        let Some(taken) = text.get(start..end) else {
            return Ok(());
        };
        if !taken.is_empty() {
            let mut copied = taken.to_owned();
            if lines && !copied.ends_with('\n') {
                copied.push('\n');
            }
            if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(copied)) {
                // Never delete text that could not be saved.
                self.status_msg = Some(format!("Copy failed: {e}"));
                return Ok(());
            }
        }
        match operator {
            Operator::Yank => {
                if !lines {
                    self.buffers[self.active].selection = Selection::point(start);
                }
                self.status_msg = Some("Copied".to_owned());
            }
            Operator::Change if lines => {
                // Leave one empty line, indented like the first, to type on.
                let indent_end = first_non_blank(&text, start);
                let end = if taken.ends_with('\n') { end - 1 } else { end };
                self.replace_range(indent_end, end.max(indent_end), "")?;
                self.mode = Mode::Insert;
            }
            Operator::Change => {
                self.replace_range(start, end, "")?;
                self.mode = Mode::Insert;
            }
            Operator::Delete => {
                // The last line has no newline of its own; take the one before.
                if lines && !taken.ends_with('\n') {
                    start = start.saturating_sub(1);
                }
                if start < end {
                    self.replace_range(start, end, "")?;
                }
                if lines {
                    let now = self.buffers[self.active].buffer.to_string();
                    let line = line_start(&now, start.min(now.len()));
                    self.buffers[self.active].selection = Selection::point(first_non_blank(&now, line));
                }
            }
        }
        self.ensure_cursor_visible();
        Ok(())
    }

    fn replace_characters(&mut self, wanted: char, count: usize) -> anyhow::Result<()> {
        self.pending = Pending::default();
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let at = buf.selection.cursor();
        let rest = text.get(at..line_end(&text, at)).unwrap_or_default();
        if rest.chars().count() < count {
            return Ok(());
        }
        let end = at + rest.chars().take(count).map(char::len_utf8).sum::<usize>();
        let with = wanted.to_string().repeat(count);
        self.replace_range(at, end, &with)?;
        self.buffers[self.active].selection = Selection::point(at + with.len() - wanted.len_utf8());
        Ok(())
    }

    /// Single-key commands of Normal mode. Returns `false` if `c` is not one.
    fn single_key(&mut self, c: char) -> anyhow::Result<bool> {
        if !"IADCsSYXJP~*".contains(c) {
            return Ok(false);
        }
        let count = self.take_count().unwrap_or(1);
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let at = buf.selection.cursor();
        let end_of_line = line_end(&text, at);
        let right = (0..count).fold(at, |p, _| next_char(&text, p).min(end_of_line));
        match c {
            'I' | 'A' => {
                let to = if c == 'I' { first_non_blank(&text, at) } else { end_of_line };
                self.buffers[self.active].selection = Selection::point(to);
                self.mode = Mode::Insert;
            }
            'D' => self.operate(Operator::Delete, at, end_of_line, false)?,
            'C' => self.operate(Operator::Change, at, end_of_line, false)?,
            's' => self.operate(Operator::Change, at, right, false)?,
            'S' => self.operate_lines(Operator::Change, count)?,
            'Y' => self.operate_lines(Operator::Yank, count)?,
            'X' => {
                let from = (0..count)
                    .fold(at, |p, _| previous_char(&text, p).max(line_start(&text, at)));
                self.operate(Operator::Delete, from, at, false)?;
            }
            'J' => {
                for _ in 0..count.saturating_sub(1).max(1) {
                    let now = self.buffers[self.active].buffer.to_string();
                    let cursor = self.buffers[self.active].selection.cursor();
                    if let Some((start, end, with)) = join(&now, cursor) {
                        self.replace_range(start, end, with)?;
                        self.buffers[self.active].selection = Selection::point(start);
                    }
                }
            }
            'P' => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(clip) => {
                    let clip = normalize_newlines(&clip);
                    let to = if clip.ends_with('\n') { line_start(&text, at) } else { at };
                    self.replace_range(to, to, &clip.repeat(count.min(1000)))?;
                    self.buffers[self.active].selection = Selection::point(to);
                }
                Err(e) => self.status_msg = Some(format!("Paste failed: {e}")),
            },
            '~' => {
                if let Some(piece) = text.get(at..right).filter(|p| !p.is_empty()) {
                    let swapped = swap_case(piece);
                    self.replace_range(at, right, &swapped)?;
                    self.buffers[self.active].selection = Selection::point(at + swapped.len());
                }
            }
            '*' => {
                let (start, end) = inner_word(&text, at);
                if let Some(word) = text.get(start..end).filter(|w| !w.trim().is_empty()) {
                    self.last_search = word.to_owned();
                    self.search(true);
                }
            }
            _ => {}
        }
        self.ensure_cursor_visible();
        Ok(true)
    }

    /// Scroll half a screen, taking the cursor along.
    pub(super) fn half_page(&mut self, down: bool) {
        let rows = (self.text_height() / 2).max(1);
        let buf = &mut self.buffers[self.active];
        let text = buf.buffer.to_string();
        let line = line_offset(&text, buf.selection.cursor(), rows, down);
        buf.selection = Selection::point(first_non_blank(&text, line));
        buf.scroll_offset = if down {
            (buf.scroll_offset + rows).min(buf.buffer.len_lines().saturating_sub(1))
        } else {
            buf.scroll_offset.saturating_sub(rows)
        };
        self.ensure_cursor_visible();
    }

    /// Complete a two-key Insert mode binding such as `jk`. The first key has
    /// already been typed, so it is removed again. Returns `true` if the
    /// sequence ran.
    pub(super) fn insert_sequence(&mut self, key: &KeyEvent2) -> anyhow::Result<bool> {
        let previous = self.last_typed.take();
        let c = match key.code {
            KeyCode::Char(c) if !key.modifiers.ctrl && !key.modifiers.alt => c,
            _ => return Ok(false),
        };
        if let Some((first, when)) = previous {
            let sequence = format!("{first}{c}");
            // `up` and `f1`-`f9` are names of keys, not sequences.
            let key_name = sequence == "up"
                || (first == 'f' && c.is_ascii_digit());
            let command = self.keys.0.get(&format!("insert:{sequence}")).filter(|b| !b.is_empty());
            if let Some(command) = command.cloned() {
                if !key_name && when.elapsed() < SEQUENCE_TIMEOUT {
                    self.delete_backward()?;
                    if let Some(command) = from_name(&command) {
                        self.execute(command)?;
                    }
                    return Ok(true);
                }
            }
        }
        self.last_typed = Some((c, Instant::now()));
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text an operator would take with `motion` from `at`.
    fn taken(text: &str, at: usize, motion: Motion, count: Option<usize>) -> Option<String> {
        let buffer = Buffer::from_str(text);
        let (to, kind) = target(&buffer, text, at, motion, count)?;
        let (start, end) = span(text, at, to, kind);
        text.get(start..end).map(str::to_owned)
    }

    #[test]
    fn word_and_line_motions_cover_the_expected_text() {
        let text = "let x = foo(a);\nnext\n";
        assert_eq!(taken(text, 0, Motion::WordForward, None).unwrap(), "let ");
        assert_eq!(taken(text, 0, Motion::WordForward, Some(2)).unwrap(), "let x ");
        assert_eq!(taken(text, 8, Motion::WordEnd, None).unwrap(), "foo");
        assert_eq!(taken(text, 8, Motion::LineEnd, None).unwrap(), "foo(a);");
        assert_eq!(taken(text, 8, Motion::WordBack, None).unwrap(), "= ");
        assert_eq!(taken(text, 2, Motion::Down, None).unwrap(), "let x = foo(a);\nnext\n");
        assert_eq!(taken(text, 17, Motion::FirstLine, None).unwrap(), text);
    }

    #[test]
    fn character_motions_stay_on_the_line() {
        let text = "ab\ncd";
        assert_eq!(taken(text, 1, Motion::Right, Some(9)).unwrap(), "b");
        assert_eq!(taken(text, 4, Motion::Left, Some(9)).unwrap(), "c");
    }

    #[test]
    fn find_motions_include_or_stop_short_of_the_character() {
        let text = "a(b, c)";
        assert_eq!(taken(text, 0, Motion::Find('f', ','), None).unwrap(), "a(b,");
        assert_eq!(taken(text, 0, Motion::Find('t', ','), None).unwrap(), "a(b");
        assert_eq!(taken(text, 6, Motion::Find('F', '('), None).unwrap(), "(b, c");
        assert_eq!(taken(text, 6, Motion::Find('T', '('), None).unwrap(), "b, c");
        assert_eq!(taken(text, 0, Motion::Find('f', 'z'), None), None);
    }

    #[test]
    fn brackets_match_both_ways_and_nest() {
        let text = "f(a[0], (b))";
        assert_eq!(matching_bracket(text, 0), Some(11));
        assert_eq!(matching_bracket(text, 11), Some(1));
        assert_eq!(matching_bracket("(unclosed", 0), None);
    }

    #[test]
    fn paragraphs_end_at_blank_lines() {
        let text = "a\nb\n\n\nc\n\nd\n";
        assert_eq!(paragraph(text, 0, true), 4);
        assert_eq!(paragraph(text, 4, true), 8);
        assert_eq!(paragraph(text, 10, false), 8);
        assert_eq!(paragraph(text, 0, false), 0);
    }

    #[test]
    fn inner_word_takes_one_run() {
        let text = "foo.bar  baz";
        let word = |at| {
            let (s, e) = inner_word(text, at);
            &text[s..e]
        };
        assert_eq!(word(1), "foo");
        assert_eq!(word(3), ".");
        assert_eq!(word(8), "  ");
        assert_eq!(word(10), "baz");
    }

    #[test]
    fn joining_replaces_the_break_and_indent_with_one_space() {
        assert_eq!(join("a\n    b\n", 0), Some((1, 6, " ")));
        assert_eq!(join("a \nb", 0), Some((2, 3, "")));
        assert_eq!(join("a\n", 0), None);
    }

    #[test]
    fn line_targets_by_number_and_end() {
        let text = "a\n  b\nc\n";
        let buffer = Buffer::from_str(text);
        let go = |m, n| target(&buffer, text, 0, m, n).map(|(to, _)| to);
        assert_eq!(go(Motion::LastLine, None), Some(6));
        assert_eq!(go(Motion::LastLine, Some(2)), Some(4));
        assert_eq!(swap_case("aB1"), "Ab1");
    }
}
