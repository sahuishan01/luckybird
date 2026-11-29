//! Indentation and code formatting.
//!
//! Formatting runs the language's usual command-line formatter over the whole
//! buffer, passing the text on standard input, so nothing on disk changes until
//! the user saves.

use std::io::Write;
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// A formatter that has not answered by now is abandoned.
const TIMEOUT: Duration = Duration::from_secs(10);

/// One indentation step according to the editor settings.
fn indent_unit(tab_size: u8, expand_tabs: bool) -> String {
    if expand_tabs { " ".repeat(usize::from(tab_size.max(1))) } else { "\t".to_owned() }
}

/// Add `unit` to the start of every non-blank line.
fn indent_block(block: &str, unit: &str) -> String {
    block
        .split_inclusive('\n')
        .map(|line| {
            if line.trim().is_empty() { line.to_owned() } else { format!("{unit}{line}") }
        })
        .collect()
}

/// Remove one step of indentation (a tab, or up to `width` spaces) per line.
fn outdent_block(block: &str, width: usize) -> String {
    block
        .split_inclusive('\n')
        .map(|line| {
            if let Some(rest) = line.strip_prefix('\t') {
                return rest;
            }
            let spaces = line.bytes().take(width).take_while(|b| *b == b' ').count();
            line.get(spaces..).unwrap_or(line)
        })
        .collect()
}

/// The indentation for a line started after `before`, the text of the current
/// line up to the cursor: the same as it has, one step more after an opening
/// bracket (or a `:` in Python).
fn newline_indent(before: &str, unit: &str, language: Option<&str>) -> String {
    let mut indent: String = before.chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
    let opens = match before.trim_end().chars().last() {
        Some('{' | '(' | '[') => true,
        Some(':') => language == Some("python"),
        _ => false,
    };
    if opens {
        indent.push_str(unit);
    }
    indent
}

/// Where the cursor belongs in `new`: after the same number of non-blank
/// characters as in `old`, since formatters mostly move whitespace.
fn carry_cursor(old: &str, new: &str, cursor: usize) -> usize {
    let before = old.get(..cursor).unwrap_or(old);
    let solid = before.chars().filter(|c| !c.is_whitespace()).count();
    // Keep the cursor's position within the whitespace that follows.
    let trailing = before.len() - before.trim_end().len();
    let mut seen = 0;
    let mut at = 0;
    for (i, c) in new.char_indices() {
        if seen == solid {
            break;
        }
        if !c.is_whitespace() {
            seen += 1;
            at = i + c.len_utf8();
        }
    }
    let gap: usize = new
        .get(at..)
        .unwrap_or_default()
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    at + trailing.min(gap)
}

/// The edition of the nearest `Cargo.toml` that states one.
fn rust_edition(file: &Path) -> String {
    file.ancestors()
        .skip(1)
        .filter_map(|dir| std::fs::read_to_string(dir.join("Cargo.toml")).ok())
        .find_map(|manifest| {
            manifest.lines().find_map(|line| {
                let value = line.trim().strip_prefix("edition")?.trim_start().strip_prefix('=')?;
                let value = value.trim().trim_matches('"');
                value.chars().all(|c| c.is_ascii_digit()).then(|| value.to_owned())
            })
        })
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "2021".to_owned())
}

/// Formatters to try, in order, as `(program, arguments)`.
fn formatters(language: &str, file: &Path) -> Vec<(&'static str, Vec<String>)> {
    let path = file.to_string_lossy().into_owned();
    let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    match language {
        "rust" => {
            let edition = rust_edition(file);
            vec![("rustfmt", args(&["--emit", "stdout", "--quiet", "--edition", &edition]))]
        }
        "python" => vec![
            ("ruff", args(&["format", "--stdin-filename", &path, "-"])),
            ("black", args(&["--quiet", "--stdin-filename", &path, "-"])),
        ],
        "go" => vec![("gofmt", Vec::new())],
        "c" | "cpp" => vec![("clang-format", vec![format!("--assume-filename={path}")])],
        "javascript" | "typescript" | "tsx" | "jsx" | "json" | "html" | "css" | "yaml"
        | "markdown" => vec![("prettier", args(&["--stdin-filepath", &path]))],
        "toml" => vec![("taplo", args(&["format", "-"]))],
        _ => Vec::new(),
    }
}

/// Run the first installed formatter for `language` over `text`.
fn run_formatter(language: &str, file: &Path, text: &str) -> Result<String, String> {
    let candidates = formatters(language, file);
    if candidates.is_empty() {
        return Err(format!("No formatter known for {language}"));
    }
    let found = candidates
        .iter()
        .find_map(|(name, args)| which::which(name).ok().map(|path| (*name, path, args)));
    let Some((name, program, args)) = found else {
        let names: Vec<&str> = candidates.iter().map(|(n, _)| *n).collect();
        return Err(format!("Formatter not installed: {}", names.join(" or ")));
    };

    let mut command = Process::new(program);
    command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Formatters look for their settings from the working directory upwards.
    if let Some(dir) = file.parent().filter(|d| d.is_dir()) {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|e| format!("{name}: {e}"))?;
    let mut stdin = child.stdin.take().ok_or_else(|| format!("{name}: no input pipe"))?;
    let input = text.to_owned();
    // Write on a thread so a large file cannot deadlock against the output.
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(child.wait_with_output());
    });
    let output = result
        .recv_timeout(TIMEOUT)
        .map_err(|_| format!("{name} took too long"))?
        .map_err(|e| format!("{name}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("failed");
        return Err(format!("{name}: {first}"));
    }
    let formatted = String::from_utf8(output.stdout).map_err(|_| format!("{name}: not UTF-8"))?;
    // An empty answer to a non-empty file would erase it.
    if formatted.trim().is_empty() && !text.trim().is_empty() {
        return Err(format!("{name} returned nothing"));
    }
    // Keep the file's line endings.
    let unix = formatted.replace("\r\n", "\n");
    Ok(if text.contains("\r\n") { unix.replace('\n', "\r\n") } else { unix })
}

impl App {
    fn unit(&self) -> String {
        indent_unit(self.config.editor.tab_size, self.config.editor.expand_tabs)
    }

    /// Indent (or outdent) the selected lines, or the current line.
    pub(super) fn shift_lines(&mut self, outdent: bool) -> anyhow::Result<()> {
        let selected = self.visual_range();
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let cursor = buf.selection.cursor();
        let (from, to) = match selected {
            Some((start, end)) if end > start => {
                let before_end = text.get(..end).unwrap_or(&text);
                let last = before_end.char_indices().next_back().map_or(start, |(i, _)| i);
                (start, last)
            }
            _ => (cursor, cursor),
        };
        let (start, end) = selection_range(&text, from, to, true);
        let Some(block) = text.get(start..end).filter(|b| !b.is_empty()) else {
            return Ok(());
        };
        let width = usize::from(self.config.editor.tab_size.max(1));
        let shifted =
            if outdent { outdent_block(block, width) } else { indent_block(block, &self.unit()) };
        if shifted == block {
            return Ok(());
        }
        let new_end = start + shifted.len();
        // Without a selection the cursor stays on the same character.
        let line_start = selection_range(&text, cursor, cursor, true).0;
        let column = cursor.saturating_sub(line_start);
        let moved = (column + shifted.len()).saturating_sub(block.len());
        self.replace_range(start, end, &shifted)?;
        if selected.is_some() {
            // Keep the lines selected so the shift can be repeated.
            let text = self.buffers[self.active].buffer.to_string();
            let before_end = text.get(..new_end).unwrap_or(&text);
            let last = before_end.char_indices().next_back().map_or(start, |(i, _)| i);
            self.visual_anchor = start;
            self.mode = Mode::VisualLine;
            self.buffers[self.active].selection = Selection::point(selection_range(&text, last, last, true).0);
        } else {
            let first_line = shifted.split('\n').next().unwrap_or_default().len();
            self.buffers[self.active].selection = Selection::point(start + moved.min(first_line));
        }
        self.ensure_cursor_visible();
        Ok(())
    }

    /// Break the line at the cursor, indenting the new one.
    pub(super) fn insert_newline(&mut self) -> anyhow::Result<()> {
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let cursor = self.visual_range().map_or_else(|| buf.selection.cursor(), |(s, _)| s);
        let line_start = text.get(..cursor).and_then(|t| t.rfind('\n')).map_or(0, |i| i + 1);
        let before = text.get(line_start..cursor).unwrap_or_default();
        let indent = newline_indent(before, &self.unit(), buf.language.as_deref());
        self.insert_text(&format!("\n{indent}"))
    }

    /// Open an empty line above the current one, indented like it.
    pub(super) fn open_line_above(&mut self) -> anyhow::Result<()> {
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let cursor = buf.selection.cursor();
        let start = selection_range(&text, cursor, cursor, true).0;
        let indent: String = text
            .get(start..)
            .unwrap_or_default()
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect();
        self.replace_range(start, start, &format!("{indent}\n"))?;
        self.buffers[self.active].selection = Selection::point(start + indent.len());
        self.ensure_cursor_visible();
        Ok(())
    }

    /// Format the whole buffer as one undoable edit. Returns a message
    /// describing a failure.
    pub(super) fn format_active(&mut self) -> Result<bool, String> {
        let buf = &self.buffers[self.active];
        let (Some(path), Some(language)) = (&buf.path, &buf.language) else {
            return Err("Formatting needs a file with a known type".to_owned());
        };
        let text = buf.buffer.to_string();
        let formatted = run_formatter(language, &lb_lsp::uri::absolute(path), &text)?;
        if formatted == text {
            return Ok(false);
        }
        let cursor = carry_cursor(&text, &formatted, buf.selection.cursor());
        self.mode = match self.mode {
            Mode::Insert => Mode::Insert,
            _ => Mode::Normal,
        };
        self.replace_range(0, text.len(), &formatted).map_err(|e| e.to_string())?;
        self.buffers[self.active].selection = Selection::point(cursor);
        self.ensure_cursor_visible();
        Ok(true)
    }

    pub(super) fn format_document(&mut self) {
        self.status_msg = Some(match self.format_active() {
            Ok(true) => "Formatted".to_owned(),
            Ok(false) => "Already formatted".to_owned(),
            Err(why) => why,
        });
    }

    pub(super) fn toggle_format_on_save(&mut self) {
        let on = !self.config.editor.format_on_save;
        self.config.editor.format_on_save = on;
        let state = if on { "on" } else { "off" };
        self.status_msg = Some(format!("Format on save {state} (this session)"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_and_outdent_are_inverse_and_skip_blank_lines() {
        let block = "a\n\n    b\n";
        let indented = indent_block(block, "    ");
        assert_eq!(indented, "    a\n\n        b\n");
        assert_eq!(outdent_block(&indented, 4), block);
    }

    #[test]
    fn outdent_handles_tabs_and_partial_indents() {
        assert_eq!(outdent_block("\tx\n  y\nz", 4), "x\ny\nz");
    }

    #[test]
    fn new_lines_follow_and_deepen_indentation() {
        assert_eq!(newline_indent("    let x = 1;", "    ", Some("rust")), "    ");
        assert_eq!(newline_indent("fn f() {", "    ", Some("rust")), "    ");
        assert_eq!(newline_indent("  if x:", "    ", Some("python")), "      ");
        assert_eq!(newline_indent("  case x:", "    ", Some("rust")), "  ");
    }

    #[test]
    fn cursor_follows_its_character_through_reformatting() {
        let old = "fn  main(){let x=1;}";
        let new = "fn main() {\n    let x = 1;\n}\n";
        // Before the "x".
        let at = carry_cursor(old, new, old.find('x').unwrap());
        assert!(new[at..].trim_start().starts_with('x'), "{at}");
        assert_eq!(carry_cursor(old, new, 0), 0);
    }

    #[test]
    fn rustfmt_formats_through_standard_input() {
        let file = std::env::temp_dir().join("lb-format-test.rs");
        let out = run_formatter("rust", &file, "fn  main(){let x=1;}").unwrap();
        assert_eq!(out, "fn main() {\n    let x = 1;\n}\n");
        assert!(run_formatter("rust", &file, "fn (").unwrap_err().starts_with("rustfmt:"));
        assert!(run_formatter("cobol", &file, "x").is_err());
    }
}
