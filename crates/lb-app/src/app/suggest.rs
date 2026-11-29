//! Suggestions that appear while typing. The popup sits by the cursor and does
//! not capture the keyboard: typing carries on and narrows the list.

use super::language::word_start;
use super::*;
use crate::lsp::{Completion, byte_at};

/// Rows shown at once.
const VISIBLE: usize = 8;

pub(super) struct Suggestions {
    /// Everything the server offered.
    all: Vec<Completion>,
    /// Indices into `all` matching what has been typed, best first.
    shown: Vec<usize>,
    selected: usize,
    /// The user moved the selection, so `Enter` accepts it.
    chosen: bool,
    /// Byte where the word being completed starts.
    start: usize,
}

/// Indices of the items for `prefix`: those starting with it, then those merely
/// containing it, each group in the server's order.
fn matching(items: &[Completion], prefix: &str) -> Vec<usize> {
    let wanted = prefix.to_lowercase();
    let rank = |item: &Completion| {
        let label = item.label.to_lowercase();
        if label.starts_with(&wanted) {
            Some(0)
        } else if label.contains(&wanted) {
            Some(1)
        } else {
            None
        }
    };
    let mut found: Vec<(u8, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| rank(item).map(|r| (r, i)))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, i)| i).collect()
}

/// Whether typing `ch` after `before` should ask for suggestions.
pub(super) fn triggers(ch: char, before: &str) -> bool {
    match ch {
        '.' => true,
        ':' => before.ends_with("::"),
        c if c.is_alphanumeric() || c == '_' => {
            // Not inside a number.
            let word = before.get(word_start(before, before.len())..).unwrap_or_default();
            word.chars().next().is_some_and(|first| !first.is_numeric())
        }
        _ => false,
    }
}

impl App {
    /// The text of the active buffer up to the cursor.
    fn text_before_cursor(&self) -> String {
        let buf = &self.buffers[self.active];
        let mut text = buf.buffer.to_string();
        text.truncate(buf.selection.cursor());
        text
    }

    /// A character was typed in Insert mode.
    pub(super) fn suggest_after_typing(&mut self, ch: char) {
        if triggers(ch, &self.text_before_cursor()) {
            // Narrow what is on screen now; the server's answer replaces it.
            self.refilter();
            self.ask_for_suggestions();
        } else {
            self.suggestions = None;
        }
    }

    /// A character was deleted: narrow again, or close once the word is gone.
    pub(super) fn suggest_after_delete(&mut self) {
        if self.suggestions.is_some() {
            self.refilter();
        }
    }

    fn refilter(&mut self) {
        let before = self.text_before_cursor();
        let start = word_start(&before, before.len());
        let Some(suggestions) = self.suggestions.as_mut() else {
            return;
        };
        let prefix = before.get(start..).unwrap_or_default();
        if start != suggestions.start || prefix.is_empty() {
            self.suggestions = None;
            return;
        }
        suggestions.shown = matching(&suggestions.all, prefix);
        suggestions.selected = 0;
        suggestions.chosen = false;
        if suggestions.shown.is_empty() {
            self.suggestions = None;
        }
    }

    /// Show the server's items. `explicit` when the user asked with a key.
    pub(super) fn offer_suggestions(&mut self, items: Vec<Completion>, explicit: bool) {
        let before = self.text_before_cursor();
        let start = word_start(&before, before.len());
        let prefix = before.get(start..).unwrap_or_default();
        let shown = matching(&items, prefix);
        // A single suggestion equal to what is typed adds nothing.
        let nothing_new = shown.len() == 1
            && shown.first().and_then(|&i| items.get(i)).is_some_and(|c| c.insert == prefix);
        if shown.is_empty() || (nothing_new && !explicit) {
            self.suggestions = None;
            if explicit {
                self.status_msg = Some("No completions".to_string());
            }
            return;
        }
        self.suggestions =
            Some(Suggestions { all: items, shown, selected: 0, chosen: false, start });
    }

    /// Keys that act on the popup. Returns `true` if the key was used up.
    pub(super) fn suggestion_key(&mut self, key: &KeyEvent2) -> anyhow::Result<bool> {
        let Some(suggestions) = self.suggestions.as_mut() else {
            return Ok(false);
        };
        let ctrl = key.modifiers.ctrl && !key.modifiers.alt;
        let step: isize = match key.code {
            KeyCode::Down => 1,
            KeyCode::Up => -1,
            KeyCode::Char('n') if ctrl => 1,
            KeyCode::Char('p') if ctrl => -1,
            KeyCode::Escape => {
                self.suggestions = None;
                return Ok(true);
            }
            KeyCode::Tab => {
                self.accept_suggestion()?;
                return Ok(true);
            }
            // Plain Enter stays a newline unless the user picked an entry.
            KeyCode::Enter if suggestions.chosen => {
                self.accept_suggestion()?;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        let count = suggestions.shown.len() as isize;
        suggestions.selected = (suggestions.selected as isize + step).rem_euclid(count.max(1)) as usize;
        suggestions.chosen = true;
        Ok(true)
    }

    fn accept_suggestion(&mut self) -> anyhow::Result<()> {
        // The word changed without typing, so no key sequence is in progress.
        self.last_typed = None;
        let Some(suggestions) = self.suggestions.take() else {
            return Ok(());
        };
        let item = suggestions
            .shown
            .get(suggestions.selected)
            .and_then(|&i| suggestions.all.get(i));
        let Some(item) = item else {
            return Ok(());
        };
        let buf = &mut self.buffers[self.active];
        let cursor = buf.selection.cursor();
        // The server may want to replace more than the word, on the same line.
        let line_of = |byte| buf.buffer.byte_to_line(byte);
        let from = item
            .start
            .map(|p| byte_at(&buf.buffer, p))
            .filter(|&from| from <= suggestions.start && line_of(from) == line_of(cursor))
            .unwrap_or(suggestions.start)
            .min(cursor);
        if from < cursor {
            let change = buf
                .buffer
                .apply(&Edit::delete(from, cursor))
                .map_err(|e| anyhow::anyhow!("completion error: {e:?}"))?;
            buf.undo.record(change);
            buf.selection = Selection::point(from);
        }
        self.insert_text(&item.insert)?;
        self.ensure_cursor_visible();
        Ok(())
    }

    /// What to draw: the rows in view, the highlighted one, and how many cells
    /// left of the cursor the word starts.
    pub(super) fn suggestion_box(&self) -> Option<SuggestionBox> {
        let s = self.suggestions.as_ref()?;
        let first = s.selected.saturating_sub(VISIBLE - 1);
        let rows = s
            .shown
            .iter()
            .skip(first)
            .take(VISIBLE)
            .filter_map(|&i| s.all.get(i))
            .map(|c| (c.label.clone(), c.detail.clone()))
            .collect();
        let typed = self.text_before_cursor();
        let back = typed.get(s.start..).map_or(0, |w| w.chars().count());
        Some(SuggestionBox { rows, selected: s.selected - first, back: back as u16 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str) -> Completion {
        Completion { label: label.into(), detail: String::new(), insert: label.into(), start: None }
    }

    #[test]
    fn prefix_matches_come_before_substring_matches() {
        let items = [item("unwrap_or"), item("wrapping"), item("map"), item("Wrap")];
        assert_eq!(matching(&items, "wr"), vec![1, 3, 0]);
        assert_eq!(matching(&items, ""), vec![0, 1, 2, 3]);
        assert!(matching(&items, "zz").is_empty());
    }

    #[test]
    fn typing_words_dots_and_paths_triggers() {
        assert!(triggers('a', "let a"));
        assert!(triggers('.', "foo."));
        assert!(triggers(':', "std::"));
        assert!(!triggers(':', "x:"));
        assert!(!triggers('2', "x = 12"));
        assert!(triggers('2', "vec2"));
        assert!(!triggers(' ', "let "));
        assert!(!triggers('(', "f("));
    }
}
