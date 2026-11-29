//! The editor side of language support: keeping servers in step with the
//! buffers and showing what they answer.

use lb_lsp::uri::path_key;
use lsp_types::DiagnosticSeverity as LspSeverity;
use lsp_types::Position;

use super::*;
use crate::lsp::{self, Query, byte_at, position_at};
use crate::overlay::ListKind;

/// The question awaiting an answer, and the state it was asked in.
pub(super) struct Asked {
    /// Asked by typing rather than by a key, so failures stay quiet.
    auto: bool,
    tag: u64,
    key: String,
    version: i32,
    cursor: usize,
}

/// Wrap `text` to lines of at most `width` characters.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(String::new());
        }
        out.extend(chars.chunks(width.max(1)).map(|c| c.iter().collect::<String>()));
    }
    out
}

/// Start of the identifier that ends at `cursor`.
pub(super) fn word_start(text: &str, cursor: usize) -> usize {
    text.get(..cursor)
        .unwrap_or_default()
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(cursor, |(i, _)| i)
}

fn is_error(d: &lsp_types::Diagnostic) -> bool {
    d.severity.is_none_or(|s| s == LspSeverity::ERROR)
}

/// `crate/src/file.rs:12: message`, with the path shortened to its tail.
fn describe(path: &std::path::Path, d: &lsp_types::Diagnostic) -> String {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let tail = parts.get(parts.len().saturating_sub(3)..).unwrap_or_default().join("/");
    let message = d.message.lines().next().unwrap_or_default();
    format!("{tail}:{}: {message}", d.range.start.line + 1)
}

fn hint_request(path: &std::path::Path, buf: &OpenBuffer) -> lsp::Request {
    lsp::Request::Hints {
        path: path.to_path_buf(),
        version: buf.lsp_version,
        end: position_at(&buf.buffer, buf.buffer.len_bytes()),
    }
}

impl App {
    /// Tell the servers about new and changed buffers.
    pub fn sync_lsp(&mut self) {
        for buf in &mut self.buffers {
            let (Some(path), Some(language)) = (&buf.path, &buf.language) else {
                continue;
            };
            let request = match buf.lsp_synced {
                Some(version) if version == buf.lsp_version => continue,
                Some(_) => lsp::Request::Change {
                    path: path.clone(),
                    version: buf.lsp_version,
                    text: buf.buffer.to_string(),
                },
                None => lsp::Request::Open {
                    path: path.clone(),
                    language: language.clone(),
                    version: buf.lsp_version,
                    text: buf.buffer.to_string(),
                },
            };
            buf.lsp_synced = Some(buf.lsp_version);
            let _ = self.lsp.send(request);
            let _ = self.lsp.send(hint_request(path, buf));
        }
    }

    pub(super) fn lsp_saved(&mut self) {
        self.sync_lsp();
        if let Some(path) = self.buffers[self.active].path.clone() {
            let _ = self.lsp.send(lsp::Request::Save { path });
        }
    }

    /// Close buffer `index` on its server; the next sync opens it again.
    pub(super) fn lsp_close(&mut self, index: usize) {
        let Some(buf) = self.buffers.get_mut(index) else {
            return;
        };
        if buf.lsp_synced.take().is_some() {
            if let Some(path) = buf.path.clone() {
                let _ = self.lsp.send(lsp::Request::Close { path });
            }
        }
    }

    pub(super) fn ask(&mut self, query: Query) {
        self.send_question(query, false);
    }

    /// Ask for completions because of what was just typed.
    pub(super) fn ask_for_suggestions(&mut self) {
        self.send_question(Query::Completion, true);
    }

    fn send_question(&mut self, query: Query, auto: bool) {
        self.sync_lsp();
        let buf = &self.buffers[self.active];
        let (Some(path), Some(_)) = (buf.path.clone(), &buf.language) else {
            if !auto {
                self.status_msg = Some("Language features need a saved source file".to_string());
            }
            return;
        };
        let cursor = buf.selection.cursor();
        let position = position_at(&buf.buffer, cursor);
        self.next_tag += 1;
        self.asked = Some(Asked {
            auto,
            tag: self.next_tag,
            key: path_key(&path),
            version: buf.lsp_version,
            cursor,
        });
        let _ = self.lsp.send(lsp::Request::Ask { query, path, position, tag: self.next_tag });
    }

    /// `true` if the answer `tag` is still wanted: nothing moved since asking.
    /// Returns whether the question was automatic.
    fn claim(&mut self, tag: u64) -> Option<bool> {
        let buf = &self.buffers[self.active];
        let wanted = self.overlay.is_none()
            && self.asked.as_ref().is_some_and(|a| {
                a.tag == tag
                    && a.version == buf.lsp_version
                    && a.cursor == buf.selection.cursor()
                    && buf.path.as_deref().is_some_and(|p| path_key(p) == a.key)
            });
        if !wanted {
            return None;
        }
        self.asked.take().map(|a| a.auto)
    }

    pub fn handle_lsp(&mut self, event: lsp::Event) {
        match event {
            lsp::Event::Status(message) => self.status_msg = Some(message),
            lsp::Event::Hints { key, version, hints } => {
                // Answers can arrive out of order.
                if self.hints.get(&key).is_none_or(|(newest, _)| *newest <= version) {
                    self.hints.insert(key, (version, hints));
                }
            }
            lsp::Event::HintsStale => self.request_hints(),
            lsp::Event::Diagnostics { key, path, items } => {
                self.store_diagnostics(key, path, items);
            }
            lsp::Event::Hover { tag, text } => {
                if self.claim(tag).is_some() {
                    match text {
                        Some(text) => {
                            self.overlay = Some(Overlay::info("Hover", wrap(&text, 68)));
                        }
                        None => self.status_msg = Some("No information here".to_string()),
                    }
                }
            }
            lsp::Event::Definition { tag, target } => {
                if self.claim(tag).is_some() {
                    match target {
                        Some((path, position)) => self.jump_to(path, position),
                        None => self.status_msg = Some("No definition found".to_string()),
                    }
                }
            }
            lsp::Event::Completion { tag, items } => {
                if let Some(auto) = self.claim(tag) {
                    // An automatic answer is only useful while still typing.
                    if !auto || matches!(self.mode, Mode::Insert) {
                        self.offer_suggestions(items, !auto);
                    }
                }
            }
        }
    }

    /// Ask again for the hints of every file the servers have open.
    fn request_hints(&mut self) {
        for buf in self.buffers.iter().filter(|b| b.lsp_synced.is_some()) {
            if let Some(path) = &buf.path {
                let _ = self.lsp.send(hint_request(path, buf));
            }
        }
    }

    /// The active buffer's hints at their byte offsets, in order.
    pub(super) fn inline_hints(&self) -> Vec<InlineHint> {
        let buf = &self.buffers[self.active];
        let hints = buf.path.as_deref().and_then(|p| self.hints.get(&path_key(p)));
        let Some((_, hints)) = hints.filter(|_| self.show_hints) else {
            return Vec::new();
        };
        let mut marks: Vec<InlineHint> = hints
            .iter()
            // Positions on lines that no longer exist are from older text.
            .filter(|(at, _)| (at.line as usize) < buf.buffer.len_lines())
            .map(|(at, text)| InlineHint { byte: byte_at(&buf.buffer, *at), text: text.clone() })
            .collect();
        marks.sort_by_key(|m| m.byte);
        marks
    }

    pub(super) fn toggle_hints(&mut self) {
        self.show_hints = !self.show_hints;
        let state = if self.show_hints { "shown" } else { "hidden" };
        self.status_msg = Some(format!("Type hints {state}"));
    }

    fn jump_to(&mut self, path: PathBuf, position: Position) {
        if let Err(e) = self.open_file(path) {
            self.status_msg = Some(format!("Error: {e}"));
            return;
        }
        let buf = &mut self.buffers[self.active];
        buf.selection = Selection::point(byte_at(&buf.buffer, position));
        self.ensure_cursor_visible();
    }

    /// Lists this file's problems, then errors in other files: a broken
    /// dependency or module stops the compiler before it reaches this file.
    pub(super) fn show_problems(&mut self) {
        let here = self.buffers[self.active].path.as_deref().map(path_key);
        let mut rows = Vec::new();
        let mut targets = Vec::new();
        if let Some(path) = &self.buffers[self.active].path {
            for d in self.problems() {
                let message = d.message.lines().next().unwrap_or_default();
                rows.push((format!("{}: {message}", d.range.start.line + 1), String::new()));
                targets.push((path.clone(), d.range.start));
            }
        }
        let mut others: Vec<_> = self
            .diagnostics
            .iter()
            .filter(|(key, _)| Some(*key) != here.as_ref())
            .collect();
        others.sort_by_key(|(key, _)| (*key).clone());
        for (_, (path, items)) in others {
            for d in items.iter().filter(|d| is_error(d)) {
                rows.push((describe(path, d), String::new()));
                targets.push((path.clone(), d.range.start));
            }
        }
        if rows.is_empty() {
            self.status_msg = Some("No problems reported".to_string());
            return;
        }
        self.problem_targets = targets;
        self.overlay = Some(Overlay::list(ListKind::Problems, rows, String::new()));
    }

    /// The active file's diagnostics in document order.
    fn problems(&self) -> Vec<lsp_types::Diagnostic> {
        let Some(path) = &self.buffers[self.active].path else {
            return Vec::new();
        };
        let mut list = self
            .diagnostics
            .get(&path_key(path))
            .map(|(_, items)| items.clone())
            .unwrap_or_default();
        list.sort_by_key(|d| (d.range.start.line, d.range.start.character));
        list
    }

    /// Remember a file's problems, announcing new errors in files that are not
    /// open, which would otherwise go unnoticed.
    fn store_diagnostics(&mut self, key: String, path: PathBuf, items: Vec<lsp_types::Diagnostic>) {
        if items.is_empty() {
            self.diagnostics.remove(&key);
            return;
        }
        let open = self
            .buffers
            .iter()
            .any(|b| b.path.as_deref().is_some_and(|p| path_key(p) == key));
        let announce = items
            .iter()
            .find(|d| is_error(d))
            .filter(|_| !open)
            .map(|d| format!("Error in {} - press E for problems", describe(&path, d)));
        if self.diagnostics.insert(key, (path, items)).is_none() {
            if let Some(message) = announce {
                self.status_msg = Some(message);
            }
        }
    }

    /// An entry was picked in a completion or problem list.
    pub(super) fn choose(&mut self, kind: ListKind, index: usize) -> anyhow::Result<()> {
        match kind {
            ListKind::Problems => {
                if let Some((path, position)) = self.problem_targets.get(index).cloned() {
                    self.jump_to(path, position);
                }
            }
        }
        Ok(())
    }

    /// Diagnostics of the active buffer as byte ranges for drawing.
    pub(super) fn diagnostic_marks(&self) -> Vec<TuiDiagnostic> {
        let buf = &self.buffers[self.active];
        self.problems()
            .into_iter()
            .map(|d| {
                let start = byte_at(&buf.buffer, d.range.start);
                // An empty range still needs one visible cell.
                let end = byte_at(&buf.buffer, d.range.end).max(start + 1);
                let severity = match d.severity {
                    Some(LspSeverity::ERROR) | None => TuiSev::Error,
                    Some(LspSeverity::WARNING) => TuiSev::Warning,
                    Some(LspSeverity::INFORMATION) => TuiSev::Information,
                    _ => TuiSev::Hint,
                };
                TuiDiagnostic { start, end, severity, message: d.message }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_start_stops_at_punctuation() {
        assert_eq!(word_start("foo.bar_1", 9), 4);
        assert_eq!(word_start("foo.", 4), 4);
        assert_eq!(word_start("né", 3), 0);
    }

    #[test]
    fn problem_lines_name_the_file_and_line() {
        let mut d = lsp_types::Diagnostic::default();
        d.message = "mismatched types
expected x".into();
        d.range.start.line = 344;
        let path = std::path::Path::new("registry/turso_core-0.8.4/index_method/fts/directory.rs");
        assert_eq!(describe(path, &d), "index_method/fts/directory.rs:345: mismatched types");
        assert!(is_error(&d));
    }

    #[test]
    fn wrapping_keeps_blank_lines() {
        assert_eq!(wrap("abcdef\n\ng", 4), vec!["abcd", "ef", "", "g"]);
    }
}
