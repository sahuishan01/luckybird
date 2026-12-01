use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use anyhow::Context;
use lb_config::{Config, CursorCfg, CursorShape, KeyMap};
use lb_core::{
    move_char_left, move_char_right, move_doc_end, move_doc_start, move_line_down,
    move_line_end, move_line_start, move_line_up, move_word_backward, move_word_end, move_word_forward,
    Buffer, Edit, Selection, UndoTree,
};
use lb_plugin::{BufferInfo, Context as PluginContext, HostAction, Key, PluginRuntime};
use lb_syntax::{SyntaxLayer, SyntaxManager};
use lb_tui::{
    render::{
        Diagnostic as TuiDiagnostic, DiagnosticSeverity as TuiSev, Highlight as TuiHighlight,
        InlineHint, SuggestionBox, TabItem, View,
    },
    byte_at_screen, horizontal_scroll, CursorShape as TuiCursor, text_area, EditorEvent, KeyCode, KeyEvent2, MouseButton, MouseEvent, MouseEventKind,
    OverlayModel, OverlayRow, StatusLine, Tui,
};
use tracing::{debug, warn};

use crate::catalog;
use crate::commands::{from_name, Command};
use crate::installer::{Installer, JobEvent};
use crate::overlay::{InputKind, MenuAction, Outcome, Overlay, PickKind};
use crate::paths::expand_path;
use crate::lsp::{self, Query};
use crate::shortcuts::{self, Change, ShortcutPanel, OPEN_MENU, RESERVED_MENU_KEY};
use crate::theme;

mod format;
mod language;
mod normal;
mod suggest;

// ─── Open buffer ─────────────────────────────────────────────────────────────

pub struct OpenBuffer {
    pub buffer: Buffer,
    pub selection: Selection,
    pub undo: UndoTree,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub language: Option<String>,
    pub syntax_spans: Vec<TuiHighlight>,
    /// Highlighter for this buffer's language, if its grammar is installed.
    pub layer: Option<SyntaxLayer>,
    /// `lsp_version` the spans were computed for.
    pub highlighted_version: i32,
    pub lsp_version: i32,
    /// Version the language server last received.
    pub lsp_synced: Option<i32>,
    pub scroll_offset: usize,
    /// Columns scrolled off to the left.
    pub hscroll: u16,
}

impl OpenBuffer {
    pub fn empty() -> Self {
        Self {
            buffer: Buffer::new(),
            selection: Selection::point(0),
            undo: UndoTree::new(),
            path: None,
            dirty: false,
            language: None,
            syntax_spans: vec![],
            layer: None,
            highlighted_version: -1,
            lsp_version: 0,
            lsp_synced: None,
            scroll_offset: 0,
            hscroll: 0,
        }
    }

    pub fn from_file(path: PathBuf, text: String, language: Option<String>) -> Self {
        Self {
            buffer: Buffer::from_str(&text),
            selection: Selection::point(0),
            undo: UndoTree::new(),
            path: Some(path),
            dirty: false,
            language,
            syntax_spans: vec![],
            layer: None,
            highlighted_version: -1,
            lsp_version: 1,
            lsp_synced: None,
            scroll_offset: 0,
            hscroll: 0,
        }
    }

    pub fn display_name(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "[unnamed]".to_string()),
            None => "[scratch]".to_string(),
        }
    }
}

// ─── Editor mode ─────────────────────────────────────────────────────────────

/// Modal editing state. `Normal` for command keys, `Insert` for typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    /// Character-wise selection.
    Visual,
    /// Whole-line selection.
    VisualLine,
}

impl Mode {
    pub fn label(&self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
        }
    }

    pub fn prefix(&self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Insert => "insert",
            Mode::Visual | Mode::VisualLine => "visual",
        }
    }
}

// ─── App ─────────────────────────────────────────────────────────────────────

pub struct App {
    pub config: Config,
    pub buffers: Vec<OpenBuffer>,
    pub active: usize,
    pub tui: Tui,
    pub syntax: SyntaxManager,
    lsp: tokio::sync::mpsc::UnboundedSender<lsp::Request>,
    next_tag: u64,
    asked: Option<language::Asked>,
    suggestions: Option<suggest::Suggestions>,
    /// Inline hints per file with the version they describe.
    hints: HashMap<String, (i32, Vec<(lsp_types::Position, String)>)>,
    show_hints: bool,
    /// Where each entry of the open problem list points.
    problem_targets: Vec<(PathBuf, lsp_types::Position)>,
    pub plugins: PluginRuntime,
    pub quit: bool,
    /// Transient status-bar message (overrides normal status line).
    pub status_msg: Option<String>,
    /// Diagnostics per file, keyed by `path_key`.
    diagnostics: HashMap<String, (PathBuf, Vec<lsp_types::Diagnostic>)>,
    /// Set when the user pressed Quit on a dirty buffer; a second Quit
    /// in a row will force-quit.
    pub quit_armed: bool,
    /// Current modal editing state.
    pub mode: Mode,
    /// Bindings in force: defaults, plugin keys and the user's changes.
    keys: KeyMap,
    /// Only the user's changes, saved to `keys_path`.
    user_keys: BTreeMap<String, String>,
    keys_path: Option<PathBuf>,
    /// Byte offset where the visual selection started.
    visual_anchor: usize,
    /// Keys of an unfinished Normal mode command.
    pending: normal::Pending,
    /// Last key typed in Insert mode, for two-key bindings.
    last_typed: Option<(char, std::time::Instant)>,
    /// Text typed so far at the `/` search prompt, while it is open.
    search_prompt: Option<String>,
    last_search: String,
    /// Left column, top row and height of the text view in the last frame.
    text_origin: (u16, u16, u16),
    /// Byte where the left mouse button went down, while it is held.
    mouse_anchor: Option<usize>,
    /// Open actions overlay, if any.
    pub overlay: Option<Overlay>,
    /// Directory the editor was started in; the file explorer lists it.
    root: PathBuf,
    /// Whether the last frame had a buffer bar, which costs one text row.
    tabs_shown: bool,
    /// Buffer awaiting a second close request because it has unsaved changes.
    close_armed: Option<usize>,
    installer: Installer,
}

impl App {
    // ── Construction ──────────────────────────────────────────────────────

    pub fn new(
        config: Config,
        tui: Tui,
        syntax: SyntaxManager,
        lsp: tokio::sync::mpsc::UnboundedSender<lsp::Request>,
        plugins: PluginRuntime,
        installer: Installer,
    ) -> Self {
        let buffers = vec![OpenBuffer::empty()];
        let mut app = Self {
            config,
            buffers,
            active: 0,
            tui,
            syntax,
            lsp,
            next_tag: 0,
            asked: None,
            suggestions: None,
            problem_targets: Vec::new(),
            hints: HashMap::new(),
            show_hints: true,
            plugins,
            quit: false,
            status_msg: None,
            diagnostics: HashMap::new(),
            quit_armed: false,
            mode: Mode::Normal,
            visual_anchor: 0,
            pending: normal::Pending::default(),
            last_typed: None,
            search_prompt: None,
            last_search: String::new(),
            mouse_anchor: None,
            text_origin: (0, 0, 0),
            overlay: None,
            keys: KeyMap::default(),
            user_keys: BTreeMap::new(),
            keys_path: lb_config::default_keys_path(),
            root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            tabs_shown: false,
            close_armed: None,
            installer,
        };
        if let Some(path) = &app.keys_path {
            match lb_config::load_keys(path) {
                Ok(keys) => app.user_keys = keys,
                Err(e) => {
                    // Keep the broken file; saving would overwrite it.
                    app.status_msg = Some(format!("keys.toml ignored: {e}"));
                    app.keys_path = None;
                }
            }
        }
        app.rebuild_keys();
        app
    }

    // ── File I/O ──────────────────────────────────────────────────────────

    pub fn open_file(&mut self, path: PathBuf) -> anyhow::Result<()> {
        let open = self
            .buffers
            .iter()
            .position(|b| b.path.as_deref().is_some_and(|p| same_file(p, &path)));
        if let Some(index) = open {
            self.switch_buffer(index);
            return Ok(());
        }
        let (text, is_new) = match std::fs::read_to_string(&path) {
            Ok(text) => (text, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), true),
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", path.display()));
            }
        };
        if is_new {
            self.status_msg = Some(format!("New file {} — Ctrl-S to create it", path.display()));
        }
        let language = self.syntax.detect(
            path.to_str().unwrap_or(""),
            text.lines().next(),
        );
        debug!(path = %path.display(), ?language, "opened file");

        let (layer, spans) = self.start_highlighting(language.as_deref(), &text);

        // If the first buffer is the empty scratch buffer, replace it.
        if self.buffers.len() == 1
            && self.buffers[0].path.is_none()
            && self.buffers[0].buffer.len_bytes() == 0
        {
            let mut buf = OpenBuffer::from_file(path.clone(), text, language);
            buf.syntax_spans = spans;
            buf.layer = layer;
            buf.highlighted_version = buf.lsp_version;
            self.buffers[0] = buf;
        } else {
            let mut buf = OpenBuffer::from_file(path.clone(), text, language);
            buf.syntax_spans = spans;
            buf.layer = layer;
            buf.highlighted_version = buf.lsp_version;
            self.buffers.push(buf);
            self.active = self.buffers.len() - 1;
        }
        Ok(())
    }

    /// Build the highlighter for `language` and colour `text` with it.
    fn start_highlighting(
        &mut self,
        language: Option<&str>,
        text: &str,
    ) -> (Option<SyntaxLayer>, Vec<TuiHighlight>) {
        let Some(language) = language else {
            return (None, Vec::new());
        };
        let mut layer = self.syntax.layer_for(language);
        let spans = color_spans(&mut layer, text);
        (Some(layer), spans)
    }

    /// Re-run the highlighter if the active buffer changed since the last pass.
    fn refresh_highlighting(&mut self) {
        let buf = &mut self.buffers[self.active];
        if buf.highlighted_version == buf.lsp_version {
            return;
        }
        buf.highlighted_version = buf.lsp_version;
        if let Some(layer) = buf.layer.as_mut() {
            let text = buf.buffer.to_string();
            buf.syntax_spans = color_spans(layer, &text);
        }
    }

    fn prompt_new_file(&mut self) {
        self.suggestions = None;
        self.overlay = Some(Overlay::input(InputKind::NewFile, String::new()));
    }

    /// Create an empty file (and any missing folders) and open it.
    fn create_file(&mut self, path: PathBuf) -> anyhow::Result<()> {
        let existed = !create_empty(&path)?;
        self.open_file(path.clone())?;
        self.status_msg = Some(if existed {
            format!("{} already exists - opened it", path.display())
        } else {
            format!("Created {}", path.display())
        });
        Ok(())
    }

    /// Re-read the active file from disk and re-run syntax highlighting.
    ///
    /// With unsaved edits the buffer is kept and only the highlighting is
    /// refreshed, so a freshly installed grammar can be picked up safely.
    pub fn reload_active(&mut self) -> anyhow::Result<()> {
        // Reopening on the server also restarts one that stopped.
        self.lsp_close(self.active);
        let Some(path) = self.buffers[self.active].path.clone() else {
            self.status_msg = Some("Nothing to reload: this buffer has no file".to_string());
            return Ok(());
        };
        let dirty = self.buffers[self.active].dirty;
        let text = if dirty {
            self.buffers[self.active].buffer.to_string()
        } else {
            match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
            }
        };
        let language = self.syntax.detect(path.to_str().unwrap_or(""), text.lines().next());
        if let Some(lang) = &language {
            self.syntax.forget_grammar(lang);
        }
        let (layer, spans) = self.start_highlighting(language.as_deref(), &text);
        let highlighted = !spans.is_empty();

        let buf = &mut self.buffers[self.active];
        if !dirty {
            let cursor = buf.selection.cursor().min(text.len());
            let cursor = (0..=cursor).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
            buf.buffer = Buffer::from_str(&text);
            buf.selection = Selection::point(cursor);
            buf.undo = UndoTree::new();
            buf.lsp_version += 1;
        }
        buf.language = language;
        buf.syntax_spans = spans;
        buf.layer = layer;
        buf.highlighted_version = buf.lsp_version;
        self.status_msg = Some(match (dirty, highlighted) {
            (true, true) => "Refreshed highlighting (unsaved edits kept)".to_string(),
            (true, false) => "Reloaded; no highlighting available for this file".to_string(),
            (false, true) => format!("Reloaded {}", path.display()),
            (false, false) => format!("Reloaded {} (no highlighting available)", path.display()),
        });
        Ok(())
    }

    pub fn save_active(&mut self) -> anyhow::Result<()> {
        let mut problem = None;
        if self.config.editor.format_on_save && self.buffers[self.active].path.is_some() {
            problem = self.format_active().err();
        }
        let buf = &mut self.buffers[self.active];
        let path = match &buf.path {
            Some(p) => p.clone(),
            None => {
                self.status_msg = Some("No file name — open the menu (Space / F1) and choose Save as".to_string());
                return Ok(());
            }
        };
        let text = buf.buffer.to_string();
        std::fs::write(&path, text.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        buf.dirty = false;
        self.status_msg = Some(format!("Saved {}", path.display()));
        self.lsp_saved();
        if let Some(why) = problem {
            self.status_msg = Some(format!("Saved without formatting - {why}"));
        }
        Ok(())
    }

    /// Write the active buffer to `path` and make that its file name.
    fn save_as(&mut self, path: PathBuf) -> anyhow::Result<()> {
        self.lsp_close(self.active);
        let language = self.syntax.detect(path.to_str().unwrap_or(""), None);
        let buf = &mut self.buffers[self.active];
        std::fs::write(&path, buf.buffer.to_string().as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        buf.path = Some(path.clone());
        buf.language = language;
        buf.dirty = false;
        self.status_msg = Some(format!("Saved {}", path.display()));
        self.lsp_saved();
        Ok(())
    }

    // ── Actions overlay ───────────────────────────────────────────────────

    fn handle_overlay_key(&mut self, key: &KeyEvent2) -> anyhow::Result<bool> {
        let outcome = match self.overlay.as_mut() {
            Some(overlay) => overlay.handle_key(key, &key_to_chord_str(key)),
            None => return Ok(false),
        };
        match outcome {
            Outcome::Stay => {}
            Outcome::Close => self.overlay = None,
            Outcome::Shortcut(change) => self.change_shortcut(&change),
            Outcome::Cursor(cursor) => self.change_cursor(cursor),
            Outcome::Chosen(kind, index) => {
                self.overlay = None;
                self.choose(kind, index)?;
            }
            Outcome::Action(action) => {
                self.overlay = None;
                return self.run_menu_action(action);
            }
            Outcome::Picked(kind, lang) => {
                self.overlay = None;
                let langs = vec![lang];
                match kind {
                    PickKind::Grammar => {
                        self.status_msg = Some(format!("Installing syntax highlighting: {}...", langs[0]));
                        self.installer.install_grammars(langs);
                    }
                    PickKind::Plugin => {
                        if let Some(name) = langs.into_iter().next() {
                            self.installer.install_plugin(name);
                        }
                    }
                    PickKind::Server => {
                        self.status_msg = Some(format!("Installing language server: {}...", langs[0]));
                        self.installer.install_servers(langs);
                    }
                }
            }
            Outcome::Submitted(kind, text) => {
                self.overlay = None;
                let path = expand_path(&text);
                match kind {
                    InputKind::SaveAs => self.save_as(path)?,
                    InputKind::Open => self.open_file(path)?,
                    InputKind::NewFile => self.create_file(path)?,
                }
            }
        }
        Ok(false)
    }

    fn run_menu_action(&mut self, action: MenuAction) -> anyhow::Result<bool> {
        match action {
            MenuAction::Save => self.save_active()?,
            MenuAction::SaveAs => {
                let initial = self.buffers[self.active]
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.overlay = Some(Overlay::input(InputKind::SaveAs, initial));
            }
            MenuAction::Open => self.overlay = Some(Overlay::input(InputKind::Open, String::new())),
            MenuAction::NewFile => self.prompt_new_file(),
            MenuAction::Reload => self.reload_active()?,
            MenuAction::Hover => self.ask(Query::Hover),
            MenuAction::Definition => self.ask(Query::Definition),
            MenuAction::Completion => self.ask(Query::Completion),
            MenuAction::Problems => self.show_problems(),
            MenuAction::ToggleHints => self.toggle_hints(),
            MenuAction::Format => self.format_document(),
            MenuAction::FormatOnSave => self.toggle_format_on_save(),
            MenuAction::InstallGrammar => {
                let langs = lb_syntax::registry::load().into_keys().collect();
                self.overlay = Some(Overlay::pick(PickKind::Grammar, langs));
            }
            MenuAction::InstallServer => {
                let langs = lb_syntax::registry::load().into_keys().collect();
                self.overlay = Some(Overlay::pick(PickKind::Server, langs));
            }
            MenuAction::Quit => return self.execute(Command::Quit),
            MenuAction::ForceQuit => return self.execute(Command::ForceQuit),
            MenuAction::CursorStyle => {
                self.overlay = Some(Overlay::Cursor { cursor: self.config.cursor, selected: 0 });
            }
            MenuAction::Shortcuts => {
                let actions = shortcuts::actions(self.plugins.commands());
                let panel = ShortcutPanel::new(actions, self.keys.clone());
                self.overlay = Some(Overlay::Shortcuts(panel));
            }
            MenuAction::InstallPlugin => {
                let names = catalog::CATALOG.iter().map(|e| e.name.to_owned()).collect();
                self.overlay = Some(Overlay::pick(PickKind::Plugin, names));
            }
            MenuAction::Plugin(command) => {
                self.run_plugin_command(command)?;
            }
        }
        Ok(false)
    }

    // ── Cursor ────────────────────────────────────────────────────────────

    /// The shape for the current mode.
    fn cursor_shape(&self) -> TuiCursor {
        let shape = match self.mode {
            Mode::Normal => self.config.cursor.normal,
            Mode::Insert => self.config.cursor.insert,
            Mode::Visual | Mode::VisualLine => self.config.cursor.visual,
        };
        match shape {
            CursorShape::Block => TuiCursor::Block,
            CursorShape::BlinkingBlock => TuiCursor::BlinkingBlock,
            CursorShape::Bar => TuiCursor::Bar,
            CursorShape::BlinkingBar => TuiCursor::BlinkingBar,
            CursorShape::Underline => TuiCursor::Underline,
            CursorShape::BlinkingUnderline => TuiCursor::BlinkingUnderline,
        }
    }

    fn change_cursor(&mut self, cursor: CursorCfg) {
        self.config.cursor = cursor;
        if let Some(path) = lb_config::default_cursor_path() {
            if let Err(e) = lb_config::save_cursor(&path, &cursor) {
                warn!(error = %e, "saving cursor style failed");
                self.status_msg = Some(format!("Cursor changed but not saved: {e}"));
            }
        }
    }

    // ── Shortcuts ─────────────────────────────────────────────────────────

    fn open_menu(&mut self) {
        self.suggestions = None;
        self.status_msg = None;
        self.overlay = Some(Overlay::menu(self.plugins.commands()));
    }

    /// Defaults, `config.toml` and plugin keys, without the user's changes.
    fn default_keys(&self) -> KeyMap {
        shortcuts::effective(&self.config.keys, &self.plugins.key_bindings(), &BTreeMap::new())
    }

    /// Recompute the bindings in force after a plugin or shortcut change.
    pub fn rebuild_keys(&mut self) {
        self.keys = shortcuts::effective(&self.default_keys(), &[], &self.user_keys);
    }

    fn change_shortcut(&mut self, change: &Change) {
        let defaults = self.default_keys();
        shortcuts::apply(change, &defaults, &mut self.user_keys);
        self.rebuild_keys();
        if let Some(Overlay::Shortcuts(panel)) = self.overlay.as_mut() {
            panel.refresh(self.keys.clone());
        }
        if let Some(path) = &self.keys_path {
            if let Err(e) = lb_config::save_keys(path, &self.user_keys) {
                warn!(error = %e, "saving shortcuts failed");
                self.status_msg = Some(format!("Shortcut changed but not saved: {e}"));
            }
        }
    }

    // ── Plugins ───────────────────────────────────────────────────────────

    fn buffer_infos(&self) -> Vec<BufferInfo> {
        self.buffers
            .iter()
            .map(|b| BufferInfo { name: b.display_name(), path: b.path.clone(), dirty: b.dirty })
            .collect()
    }

    /// Run a command owned by a plugin. Returns `false` if no plugin has it.
    fn run_plugin_command(&mut self, command: &str) -> anyhow::Result<bool> {
        let infos = self.buffer_infos();
        let context = PluginContext { root: &self.root, buffers: &infos, active: self.active };
        match self.plugins.run_command(command, &context) {
            Some(actions) => {
                self.apply_host_actions(actions)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Give `key` to the focused plugin, unless it is an editor-wide shortcut.
    fn plugin_key(&mut self, key: &KeyEvent2, chord: &str) -> anyhow::Result<bool> {
        // These editor shortcuts, and plugin commands, work while a panel has focus.
        let editor_wide = self.keys.0.get(chord).is_some_and(|c| {
            matches!(c.as_str(), "quit" | "force_quit" | "save" | "next_buffer" | "prev_buffer")
                || self.plugins.commands().iter().any(|p| p.name == c)
        });
        if !self.plugins.has_focus() || editor_wide {
            return Ok(false);
        }
        if let Some(key) = to_plugin_key(key) {
            let infos = self.buffer_infos();
            let context = PluginContext { root: &self.root, buffers: &infos, active: self.active };
            if let Some(actions) = self.plugins.handle_key(key, &context) {
                self.apply_host_actions(actions)?;
            }
        }
        // Keys the plugin cannot represent are swallowed, not typed into the text.
        Ok(true)
    }

    fn apply_host_actions(&mut self, actions: Vec<HostAction>) -> anyhow::Result<()> {
        for action in actions {
            match action {
                HostAction::Open(path) => self.open_file(path)?,
                HostAction::SwitchBuffer(index) => self.switch_buffer(index),
                HostAction::CloseBuffer(index) => self.close_buffer(index),
                HostAction::Status(message) => self.status_msg = Some(message),
            }
        }
        Ok(())
    }

    /// Apply a report from a background job.
    pub fn handle_job(&mut self, event: JobEvent) {
        match event {
            JobEvent::Message(message) => self.status_msg = Some(message),
            JobEvent::PluginInstalled(name) => self.status_msg = Some(self.load_plugin(name)),
        }
    }

    /// Load a freshly installed plugin and describe the outcome.
    fn load_plugin(&mut self, name: &str) -> String {
        if self.plugins.names().contains(&name) {
            return format!("Plugin {name} installed; restart to use the new version");
        }
        let loaded = catalog::find(name)
            .map(|entry| entry.load(self.installer.plugin_dir()));
        match loaded {
            Some(Ok(Some(plugin))) => {
                self.plugins.register(Box::new(plugin));
                self.rebuild_keys();
                format!("Plugin {name} installed - see Views in the menu")
            }
            Some(Err(e)) => format!("Plugin {name} could not be loaded: {e}"),
            _ => format!("Plugin {name} is not installed"),
        }
    }

    // ── Buffers ───────────────────────────────────────────────────────────

    fn switch_buffer(&mut self, index: usize) {
        if matches!(self.mode, Mode::Visual | Mode::VisualLine) {
            self.mode = Mode::Normal;
        }
        self.suggestions = None;
        if index < self.buffers.len() {
            self.active = index;
            self.ensure_cursor_visible();
        }
    }

    /// Switch to the next (`step = 1`) or previous (`step = -1`) buffer.
    fn cycle_buffer(&mut self, step: isize) {
        let count = self.buffers.len() as isize;
        let next = (self.active as isize + step).rem_euclid(count.max(1));
        self.switch_buffer(next as usize);
    }

    /// Close a buffer. One with unsaved changes needs the request twice.
    fn close_buffer(&mut self, index: usize) {
        let Some(buf) = self.buffers.get(index) else {
            return;
        };
        let name = buf.display_name();
        if buf.dirty && self.close_armed != Some(index) {
            self.close_armed = Some(index);
            self.status_msg = Some(format!(
                "{name} has unsaved changes - close again to discard them"
            ));
            return;
        }
        self.close_armed = None;
        self.lsp_close(index);
        self.buffers.remove(index);
        if self.buffers.is_empty() {
            self.buffers.push(OpenBuffer::empty());
        }
        if self.active > index || self.active >= self.buffers.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.ensure_cursor_visible();
        self.status_msg = Some(format!("Closed {name}"));
    }

    /// Rows left for text after the status, hint and buffer-bar rows.
    fn text_height(&self) -> usize {
        let (_, height) = self.tui.size().unwrap_or((80, 24));
        usize::from(height.saturating_sub(2 + u16::from(self.tabs_shown)))
    }

    // ── Editing ───────────────────────────────────────────────────────────

    fn active_buf(&mut self) -> &mut OpenBuffer {
        // Safety: active is always in bounds (maintained by all mutating ops).
        let idx = self.active;
        &mut self.buffers[idx]
    }

    /// The bytes covered by the visual selection, if one is active.
    fn visual_range(&self) -> Option<(usize, usize)> {
        let linewise = match self.mode {
            Mode::Visual => false,
            Mode::VisualLine => true,
            _ => return None,
        };
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        Some(selection_range(&text, self.visual_anchor, buf.selection.cursor(), linewise))
    }

    /// Start, switch or (when already in \`mode\`) leave visual selection.
    fn toggle_visual(&mut self, mode: Mode) {
        if self.mode == mode {
            self.mode = Mode::Normal;
            return;
        }
        if self.visual_range().is_none() {
            self.visual_anchor = self.buffers[self.active].selection.cursor();
        }
        self.mode = mode;
    }

    /// Copy the selection, or the current line when nothing is selected, to the
    /// system clipboard. With \`cut\` the text is removed once it has been copied.
    fn copy_selection(&mut self, cut: bool) -> anyhow::Result<()> {
        let buf = &self.buffers[self.active];
        let text = buf.buffer.to_string();
        let cursor = buf.selection.cursor();
        let (start, end) = self
            .visual_range()
            .unwrap_or_else(|| selection_range(&text, cursor, cursor, true));
        let Some(copied) = text.get(start..end).filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let copied = copied.to_string();
        if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(copied)) {
            self.status_msg = Some(format!("Copy failed: {e}"));
            return Ok(());
        }
        if cut {
            self.replace_range(start, end, "")?;
        } else {
            if self.visual_range().is_some() {
                self.buffers[self.active].selection = Selection::point(start);
            }
            self.status_msg = Some("Copied".to_string());
        }
        self.mode = match self.mode {
            Mode::Insert => Mode::Insert,
            _ => Mode::Normal,
        };
        self.ensure_cursor_visible();
        Ok(())
    }

    /// Click to place the cursor, drag to select, wheel to scroll.
    fn handle_mouse(&mut self, mouse: &MouseEvent) {
        if self.overlay.is_some() || self.search_prompt.is_some() {
            return;
        }
        self.last_typed = None;
        let (left, top, content_height) = self.text_origin;
        // Presses outside the text (a sidebar or the buffer bar) are not for it.
        let inside = mouse.column >= left && mouse.row >= top && mouse.row - top < content_height;
        let (column, row) = (mouse.column.saturating_sub(left), mouse.row.saturating_sub(top));
        let hints = self.inline_hints();
        if !matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Up(_)) {
            self.suggestions = None;
        }
        let buf = &mut self.buffers[self.active];
        let last_line = buf.buffer.len_lines().saturating_sub(1);
        let column = column.saturating_add(buf.hscroll);
        let at = byte_at_screen(&buf.buffer, &hints, buf.scroll_offset, column, row);
        match mouse.kind {
            MouseEventKind::ScrollUp => buf.scroll_offset = buf.scroll_offset.saturating_sub(3),
            MouseEventKind::ScrollDown => buf.scroll_offset = (buf.scroll_offset + 3).min(last_line),
            MouseEventKind::Down(MouseButton::Left) if inside => {
                buf.selection = Selection::point(at);
                if matches!(self.mode, Mode::Visual | Mode::VisualLine) {
                    self.mode = Mode::Normal;
                }
                self.mouse_anchor = Some(at);
                self.pending = normal::Pending::default();
                self.status_msg = None;
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(anchor) = self.mouse_anchor else { return };
                if at != anchor || self.mode == Mode::Visual {
                    buf.selection = Selection::point(at);
                    self.visual_anchor = anchor;
                    self.mode = Mode::Visual;
                    self.ensure_cursor_visible();
                }
            }
            MouseEventKind::Up(MouseButton::Left) => self.mouse_anchor = None,
            _ => {}
        }
    }

    /// Comment or uncomment the selected lines, or the current line.
    fn toggle_comment(&mut self) -> anyhow::Result<()> {
        let buf = &self.buffers[self.active];
        let extension = buf.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str());
        let Some(prefix) = extension.and_then(comment_prefix) else {
            self.status_msg = Some("No line comment known for this file type".to_string());
            return Ok(());
        };
        let text = buf.buffer.to_string();
        let cursor = buf.selection.cursor();
        let (from, to) = match self.visual_range() {
            Some((start, end)) if end > start => {
                let last = text[..end].char_indices().next_back().map_or(start, |(i, _)| i);
                (start, last)
            }
            _ => (cursor, cursor),
        };
        let (start, end) = selection_range(&text, from, to, true);
        let Some(block) = text.get(start..end).filter(|b| !b.is_empty()) else {
            return Ok(());
        };
        let toggled = toggle_comment_block(block, prefix);
        if self.mode != Mode::Insert {
            self.mode = Mode::Normal;
        }
        self.replace_range(start, end, &toggled)?;
        self.buffers[self.active].selection = Selection::point(start);
        self.ensure_cursor_visible();
        Ok(())
    }

    fn handle_search_key(&mut self, key: &KeyEvent2) {
        let Some(mut query) = self.search_prompt.take() else { return };
        match key.code {
            KeyCode::Escape => {
                self.status_msg = None;
                return;
            }
            KeyCode::Enter => {
                self.status_msg = None;
                // An empty prompt repeats the previous search.
                if !query.is_empty() {
                    self.last_search = query;
                }
                self.search(true);
                return;
            }
            KeyCode::Backspace => {
                if query.pop().is_none() {
                    self.status_msg = None;
                    return;
                }
            }
            KeyCode::Char(c) if key.modifiers.ctrl == key.modifiers.alt => query.push(c),
            _ => {}
        }
        self.status_msg = Some(format!("/{query}"));
        self.search_prompt = Some(query);
    }

    /// Move to the next (or previous) match of the last search, wrapping.
    fn search(&mut self, forward: bool) {
        if self.last_search.is_empty() {
            self.status_msg = Some("No previous search".to_string());
            return;
        }
        let buf = &mut self.buffers[self.active];
        let text = buf.buffer.to_string();
        match find_match(&text, &self.last_search, buf.selection.cursor(), forward) {
            Some(pos) => {
                buf.selection = Selection::point(pos);
                self.status_msg = None;
                self.ensure_cursor_visible();
            }
            None => self.status_msg = Some(format!("Not found: {}", self.last_search)),
        }
    }

    /// Paste clipboard text. In normal mode, whole lines (text ending in a
    /// newline) go below the current line; anything else goes at the cursor.
    fn paste(&mut self, text: &str) -> anyhow::Result<()> {
        if self.mode != Mode::Normal || !text.ends_with('\n') {
            return self.insert_text(text);
        }
        let buf = &self.buffers[self.active];
        let content = buf.buffer.to_string();
        let cursor = buf.selection.cursor();
        let (_, line_end) = selection_range(&content, cursor, cursor, true);
        // A last line without a newline needs one before the pasted lines.
        let unterminated = line_end == content.len() && !content.is_empty() && !content.ends_with('\n');
        let (inserted, start) = if unterminated {
            (format!("\n{}", text.strip_suffix('\n').unwrap_or(text)), line_end + 1)
        } else {
            (text.to_string(), line_end)
        };
        self.replace_range(line_end, line_end, &inserted)?;
        self.buffers[self.active].selection = Selection::point(start);
        self.ensure_cursor_visible();
        Ok(())
    }

    /// Insert at the cursor, replacing the visual selection if there is one.
    fn insert_text(&mut self, text: &str) -> anyhow::Result<()> {
        if let Some((start, end)) = self.visual_range() {
            self.mode = Mode::Normal;
            return self.replace_range(start, end, text);
        }
        let pos = self.buffers[self.active].selection.cursor();
        self.replace_range(pos, pos, text)
    }

    fn replace_range(&mut self, start: usize, end: usize, text: &str) -> anyhow::Result<()> {
        let buf = self.active_buf();
        let edit = Edit::replace(start, end, text);
        let change = buf.buffer.apply(&edit)
            .map_err(|e| anyhow::anyhow!("edit error: {e:?}"))?;
        buf.undo.record(change);
        let new_pos = start + text.len();
        buf.selection = Selection::point(new_pos);
        buf.dirty = true;
        buf.lsp_version += 1;
        self.ensure_cursor_visible();
        Ok(())
    }

    fn delete_backward(&mut self) -> anyhow::Result<()> {
        if self.visual_range().is_some() {
            return self.insert_text("");
        }
        let buf = self.active_buf();
        let cursor = buf.selection.cursor();
        if cursor == 0 {
            return Ok(());
        }
        // Find previous char boundary.
        let text = buf.buffer.to_string();
        let prefix = text.get(..cursor).unwrap_or("");
        let prev_boundary = prefix
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        let edit = Edit::delete(prev_boundary, cursor);
        let change = buf.buffer.apply(&edit)
            .map_err(|e| anyhow::anyhow!("delete error: {e:?}"))?;
        buf.undo.record(change);
        buf.selection = Selection::point(prev_boundary);
        buf.dirty = true;
        buf.lsp_version += 1;
        Ok(())
    }

    fn delete_forward(&mut self) -> anyhow::Result<()> {
        if self.visual_range().is_some() {
            return self.insert_text("");
        }
        let buf = self.active_buf();
        let cursor = buf.selection.cursor();
        if cursor >= buf.buffer.len_bytes() {
            return Ok(());
        }
        let text = buf.buffer.to_string();
        let rest = text.get(cursor..).unwrap_or("");
        let next_boundary = rest
            .char_indices()
            .nth(1)
            .map(|(i, _)| cursor + i)
            .unwrap_or(buf.buffer.len_bytes());
        let edit = Edit::delete(cursor, next_boundary);
        let change = buf.buffer.apply(&edit)
            .map_err(|e| anyhow::anyhow!("delete error: {e:?}"))?;
        buf.undo.record(change);
        buf.selection = Selection::point(cursor);
        buf.dirty = true;
        buf.lsp_version += 1;
        Ok(())
    }

    fn undo(&mut self) -> anyhow::Result<()> {
        let buf = self.active_buf();
        if let Some(change) = buf.undo.undo() {
            let _ = buf.buffer.revert(change);
            buf.selection = Selection::point(change.start);
            buf.dirty = true;
            buf.lsp_version += 1;
        }
        Ok(())
    }

    fn redo(&mut self) -> anyhow::Result<()> {
        let buf = self.active_buf();
        if let Some(change) = buf.undo.redo() {
            let edit = Edit::replace(change.start, change.old_end(), change.new_text.clone());
            let _ = buf.buffer.apply(&edit);
            buf.selection = Selection::point(change.start + change.new_text.len());
            buf.dirty = true;
            buf.lsp_version += 1;
        }
        Ok(())
    }

    // ── Movement helpers ──────────────────────────────────────────────────

    fn apply_movement<F>(&mut self, f: F)
    where
        F: FnOnce(&Selection, &Buffer) -> Selection,
    {
        let idx = self.active;
        let new_sel = f(&self.buffers[idx].selection, &self.buffers[idx].buffer);
        self.buffers[idx].selection = new_sel;
        self.ensure_cursor_visible();
    }

    fn ensure_cursor_visible(&mut self) {
        let content_height = self.text_height();
        let buf = &mut self.buffers[self.active];
        let cursor_line = buf
            .buffer
            .byte_to_line(buf.selection.cursor())
            .unwrap_or(0);
        let scroll_off = self.config.editor.scroll_off as usize;

        // Scroll up if cursor is above viewport.
        if cursor_line < buf.scroll_offset + scroll_off {
            buf.scroll_offset = cursor_line.saturating_sub(scroll_off);
        }
        // Scroll down if cursor is below viewport.
        let bottom_line = buf.scroll_offset + content_height;
        if cursor_line + scroll_off >= bottom_line {
            buf.scroll_offset = (cursor_line + scroll_off + 1).saturating_sub(content_height);
        }
    }

    // ── Command execution ─────────────────────────────────────────────────

    /// Handle one event.  Returns `true` if the app should quit.
    pub fn handle_event(&mut self, ev: EditorEvent) -> anyhow::Result<bool> {
        match ev {
            EditorEvent::Key(key) => self.handle_key(key),
            EditorEvent::Resize(_, _) => {
                self.ensure_cursor_visible();
                Ok(false)
            }
            // An open overlay takes pasted text as typing.
            EditorEvent::Paste(text) if self.overlay.is_some() => {
                for ch in text.chars() {
                    let code = match ch {
                        '\n' => KeyCode::Enter,
                        c => KeyCode::Char(c),
                    };
                    let modifiers = lb_tui::KeyModifiers::none();
                    if self.handle_key(KeyEvent2 { code, modifiers })? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            EditorEvent::Paste(text) if self.search_prompt.is_some() => {
                for c in text.chars() {
                    let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
                    let modifiers = lb_tui::KeyModifiers::none();
                    self.handle_key(KeyEvent2 { code, modifiers })?;
                }
                Ok(false)
            }
            EditorEvent::Paste(text) => {
                self.suggestions = None;
                self.insert_text(&normalize_newlines(&text))?;
                Ok(false)
            }
            EditorEvent::Mouse(mouse) => {
                self.handle_mouse(&mouse);
                Ok(false)
            }
            EditorEvent::FocusGained | EditorEvent::FocusLost => Ok(false),
        }
    }

    fn handle_key(&mut self, key: KeyEvent2) -> anyhow::Result<bool> {
        if self.overlay.is_some() {
            return self.handle_overlay_key(&key);
        }
        if self.search_prompt.is_some() {
            self.handle_search_key(&key);
            return Ok(false);
        }
        let chord = key_to_chord_str(&key);
        let mode_chord = format!("{}:{}", self.mode.prefix(), chord);
        tracing::info!(?key, mode = ?self.mode, chord = %chord, "key event");
        // F1 is fixed so that no shortcut change can make the menu unreachable.
        let menu_key = chord == RESERVED_MENU_KEY
            || self.keys.0.get(&chord).is_some_and(|c| c == OPEN_MENU);
        if menu_key {
            self.open_menu();
            return Ok(false);
        }

        if self.suggestion_key(&key)? {
            return Ok(false);
        }

        if self.plugin_key(&key, &chord)? {
            return Ok(false);
        }

        let mut times = 1;
        if self.mode == Mode::Insert {
            if self.insert_sequence(&key)? {
                return Ok(false);
            }
        } else {
            match self.normal_key(&key)? {
                normal::Handled::Done => return Ok(false),
                normal::Handled::Pass(count) => times = count,
            }
        }

        // A mode-prefixed binding (`normal:h`) wins over a global one. An empty
        // command marks a key the user unbound.
        let bound = [&mode_chord, &chord]
            .into_iter()
            .find_map(|k| self.keys.0.get(k).filter(|c| !c.is_empty()))
            .cloned();
        if let Some(command) = bound {
            if self.run_plugin_command(&command)? {
                return Ok(false);
            }
            if let Some(cmd) = from_name(&command) {
                // A count repeats commands that do not change mode.
                if cmd.is_repeatable() {
                    for _ in 1..times {
                        self.execute(cmd.clone())?;
                    }
                }
                return self.execute(cmd);
            }
            self.status_msg = Some(format!("Bound to '{command}' but that command is not available"));
            return Ok(false);
        }

        // 4. Default handling. In Normal mode unbound printable keys do
        //    nothing; in Insert mode they insert.
        if !key.modifiers.ctrl && !key.modifiers.alt {
            match key.code {
                KeyCode::Char(ch) if matches!(self.mode, Mode::Insert) => {
                    return self.execute(Command::InsertChar(ch));
                }
                KeyCode::Enter if matches!(self.mode, Mode::Insert) => {
                    return self.execute(Command::InsertNewline);
                }
                KeyCode::Tab if matches!(self.mode, Mode::Insert) => {
                    return self.execute(Command::InsertTab);
                }
                KeyCode::Backspace => return self.execute(Command::DeleteBackward),
                KeyCode::Delete => return self.execute(Command::DeleteForward),
                KeyCode::Up => return self.execute(Command::MoveUp),
                KeyCode::Down => return self.execute(Command::MoveDown),
                KeyCode::Left => return self.execute(Command::MoveLeft),
                KeyCode::Right => return self.execute(Command::MoveRight),
                KeyCode::Home => return self.execute(Command::MoveLineStart),
                KeyCode::End => return self.execute(Command::MoveLineEnd),
                KeyCode::PageUp => return self.execute(Command::PageUp),
                KeyCode::PageDown => return self.execute(Command::PageDown),
                KeyCode::Escape => {
                    self.status_msg = None;
                    return Ok(false);
                }
                _ => {}
            }
        }

        Ok(false)
    }

    pub fn execute(&mut self, cmd: Command) -> anyhow::Result<bool> {
        // Any command that isn't Quit/ForceQuit clears the "press again to
        // force-quit" arming state.
        if !matches!(cmd, Command::Quit | Command::ForceQuit) {
            self.quit_armed = false;
        }
        // Anything but editing the word moves away from it.
        if !matches!(
            cmd,
            Command::InsertChar(_) | Command::DeleteBackward | Command::TriggerCompletion
        ) {
            self.suggestions = None;
        }
        if !matches!(cmd, Command::CloseBuffer) {
            self.close_armed = None;
        }
        match cmd.clone() {
            Command::MoveLeft => {
                self.apply_movement(move_char_left);
            }
            Command::MoveRight => {
                self.apply_movement(move_char_right);
            }
            Command::MoveUp => {
                self.apply_movement(move_line_up);
            }
            Command::MoveDown => {
                self.apply_movement(move_line_down);
            }
            Command::MoveWordForward => {
                self.apply_movement(move_word_forward);
            }
            Command::MoveWordBackward => {
                self.apply_movement(move_word_backward);
            }
            Command::MoveWordEnd => {
                self.apply_movement(move_word_end);
            }
            Command::MoveLineStart => {
                self.apply_movement(move_line_start);
            }
            Command::MoveLineEnd => {
                self.apply_movement(move_line_end);
            }
            Command::MoveDocStart => {
                self.apply_movement(move_doc_start);
            }
            Command::MoveDocEnd => {
                self.apply_movement(move_doc_end);
            }
            Command::PageUp => {
                let page = self.text_height();
                let buf = &mut self.buffers[self.active];
                let cursor = buf.selection.cursor();
                let cur_line = buf.buffer.byte_to_line(cursor).unwrap_or(0);
                let new_line = cur_line.saturating_sub(page);
                let new_pos = buf.buffer.line_to_byte(new_line).unwrap_or(0);
                buf.selection = Selection::point(new_pos);
                buf.scroll_offset = buf.scroll_offset.saturating_sub(page);
            }
            Command::PageDown => {
                let page = self.text_height();
                let buf = &mut self.buffers[self.active];
                let cursor = buf.selection.cursor();
                let cur_line = buf.buffer.byte_to_line(cursor).unwrap_or(0);
                let new_line = (cur_line + page).min(buf.buffer.len_lines().saturating_sub(1));
                let new_pos = buf.buffer.line_to_byte(new_line).unwrap_or(0);
                buf.selection = Selection::point(new_pos);
                buf.scroll_offset = (buf.scroll_offset + page)
                    .min(buf.buffer.len_lines().saturating_sub(1));
            }
            Command::InsertChar(ch) => {
                let mut s = [0u8; 4];
                let enc = ch.encode_utf8(&mut s);
                self.insert_text(enc)?;
                if matches!(self.mode, Mode::Insert) {
                    self.suggest_after_typing(ch);
                }
            }
            Command::InsertNewline => self.insert_newline()?,
            Command::IndentLines => self.shift_lines(false)?,
            Command::OutdentLines => self.shift_lines(true)?,
            Command::FormatDocument => self.format_document(),
            Command::ToggleFormatOnSave => self.toggle_format_on_save(),
            Command::InsertTab => {
                let spaces = self.config.editor.tab_size as usize;
                if self.config.editor.expand_tabs {
                    let indent = " ".repeat(spaces);
                    self.insert_text(&indent)?;
                } else {
                    self.insert_text("\t")?;
                }
            }
            Command::Paste => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(text) => self.paste(&normalize_newlines(&text))?,
                Err(e) => self.status_msg = Some(format!("Paste failed: {e}")),
            },
            Command::DeleteBackward => {
                self.delete_backward()?;
                self.suggest_after_delete();
            }
            Command::DeleteForward => self.delete_forward()?,
            Command::EnterVisualMode => self.toggle_visual(Mode::Visual),
            Command::EnterVisualLineMode => self.toggle_visual(Mode::VisualLine),
            Command::SelectAll => {
                let buf = &mut self.buffers[self.active];
                let text = buf.buffer.to_string();
                let last = text.char_indices().next_back().map_or(0, |(i, _)| i);
                buf.selection = Selection::point(last);
                self.visual_anchor = 0;
                self.mode = Mode::Visual;
                self.ensure_cursor_visible();
            }
            Command::Search => {
                self.search_prompt = Some(String::new());
                self.status_msg = Some("/".to_string());
            }
            Command::ToggleComment => self.toggle_comment()?,
            Command::SearchNext => self.search(true),
            Command::SearchPrev => self.search(false),
            Command::Copy => self.copy_selection(false)?,
            Command::Cut => self.copy_selection(true)?,
            Command::Undo | Command::Redo => {
                if self.visual_range().is_some() {
                    self.mode = Mode::Normal;
                }
                if cmd == Command::Undo {
                    self.undo()?;
                } else {
                    self.redo()?;
                }
            }
            Command::Save => self.save_active()?,
            Command::Reload => self.reload_active()?,
            Command::NewFile => self.prompt_new_file(),
            Command::HalfPageDown => self.half_page(true),
            Command::HalfPageUp => self.half_page(false),
            Command::NextBuffer => self.cycle_buffer(1),
            Command::PrevBuffer => self.cycle_buffer(-1),
            Command::CloseBuffer => self.close_buffer(self.active),
            Command::Quit => {
                if self.has_dirty_buffers() && !self.quit_armed {
                    self.quit_armed = true;
                    self.status_msg = Some(
                        "Unsaved changes — press Ctrl-Q again to discard, or Ctrl-S to save"
                            .to_string(),
                    );
                } else {
                    return Ok(true);
                }
            }
            Command::ForceQuit => return Ok(true),
            Command::EnterNormalMode => {
                self.mode = Mode::Normal;
            }
            Command::EnterInsertMode => {
                self.mode = Mode::Insert;
            }
            Command::EnterInsertAfter => {
                // Move one char right (if not at line end), then enter insert.
                self.apply_movement(move_char_right);
                self.mode = Mode::Insert;
            }
            Command::OpenLineBelow => {
                self.apply_movement(move_line_end);
                self.insert_newline()?;
                self.mode = Mode::Insert;
            }
            Command::OpenLineAbove => {
                self.open_line_above()?;
                self.mode = Mode::Insert;
            }
            Command::Hover => self.ask(Query::Hover),
            Command::GotoDefinition => self.ask(Query::Definition),
            Command::TriggerCompletion => self.ask(Query::Completion),
            Command::ShowProblems => self.show_problems(),
            Command::ToggleHints => self.toggle_hints(),
            other => {
                // Unimplemented commands surface a status message so the user
                // gets feedback instead of silence.
                debug!(cmd = ?other, "command not yet implemented");
                self.status_msg = Some(format!("{other:?}: not yet implemented"));
            }
        }
        Ok(false)
    }

    pub fn has_dirty_buffers(&self) -> bool {
        self.buffers.iter().any(|b| b.dirty)
    }

    // ── Rendering ─────────────────────────────────────────────────────────

    pub fn render(&mut self) -> anyhow::Result<()> {
        self.refresh_highlighting();
        let active = self.active;

        // Collect owned render data to avoid conflicting borrows.
        let (buffer, selection, syntax_spans, scroll_offset, display_name, dirty, cursor) = {
            let buf = &self.buffers[active];
            (
                buf.buffer.clone(),
                buf.selection.clone(),
                buf.syntax_spans.clone(),
                buf.scroll_offset,
                buf.display_name(),
                buf.dirty,
                buf.selection.cursor(),
            )
        };

        let cur_line = buffer.byte_to_line(cursor).unwrap_or(0);
        let line_start = buffer.line_to_byte(cur_line).unwrap_or(0);
        let col = cursor.saturating_sub(line_start);

        let hints = self.inline_hints();
        let suggestions = self.suggestion_box();
        let marks = self.diagnostic_marks();
        // With nothing else to say, show the problem on the cursor line.
        let status_msg = self.status_msg.clone().or_else(|| {
            marks
                .iter()
                .find(|d| buffer.byte_to_line(d.start) == Some(cur_line))
                .and_then(|d| d.message.lines().next().map(str::to_owned))
        });
        let status = StatusLine {
            filename: Some(display_name),
            dirty,
            line: cur_line + 1,
            col: col + 1,
            encoding: "UTF-8",
            prompt: status_msg,
            mode: self.mode.label(),
        };

        let highlights = syntax_spans;

        // Show the visual range, keeping the cursor as the primary range.
        let mut selection = selection;
        if let Some((start, end)) = self.visual_range() {
            let cursor = selection.cursor();
            selection = Selection::single(start, end);
            selection.add_range(lb_core::Range::point(cursor));
        }

        let infos = self.buffer_infos();
        let layout = self.plugins.layout(&PluginContext { root: &self.root, buffers: &infos, active });
        let tabs: Option<Vec<TabItem>> = layout.tabs.map(|tabs| {
            tabs.into_iter()
                .map(|t| TabItem { label: t.label, active: t.active, selected: t.selected })
                .collect()
        });
        self.tabs_shown = tabs.is_some();
        let sidebar = layout.sidebar.map(panel_model);
        // The actions menu sits above any plugin overlay.
        let overlay_model = self
            .overlay
            .as_ref()
            .map(Overlay::model)
            .or_else(|| layout.overlay.map(panel_model));
        let cursor_shape = self.cursor_shape();
        let mut view = View {
            buffer: &buffer,
            selection: &selection,
            highlights: &highlights,
            diagnostics: &marks,
            hints: &hints,
            suggestions: suggestions.as_ref(),
            status,
            scroll_offset,
            cursor_shape,
            hscroll: self.buffers[active].hscroll,
            overlay: overlay_model.as_ref(),
            sidebar: sidebar.as_ref(),
            tabs: tabs.as_deref(),
            hide_cursor: self.plugins.has_focus(),
        };

        let (width, height) = self.tui.size().unwrap_or((80, 24));
        // Follow the cursor sideways.
        view.hscroll = horizontal_scroll(&view, width, height);
        self.buffers[active].hscroll = view.hscroll;
        self.text_origin = text_area(&view, width, height);
        self.tui.render(&view)?;
        Ok(())
    }
}

fn panel_model(panel: lb_plugin::Panel) -> OverlayModel {
    OverlayModel {
        title: panel.title,
        rows: panel
            .rows
            .into_iter()
            .map(|r| OverlayRow { text: r.text, selectable: !r.header })
            .collect(),
        selected: panel.selected,
        input: panel.input,
        footer: panel.footer,
    }
}

fn to_plugin_key(key: &KeyEvent2) -> Option<Key> {
    if key.modifiers.alt {
        return None;
    }
    Some(match key.code {
        KeyCode::Char(c) if key.modifiers.ctrl => Key::Ctrl(c.to_ascii_lowercase()),
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Enter => Key::Enter,
        KeyCode::Escape => Key::Escape,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::BackTab => Key::BackTab,
        _ => return None,
    })
}

/// Whether two paths name the same file, whether or not it exists yet.
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Convert CRLF and lone CR line endings to LF. Everything else, including
/// tabs and leading spaces, is left as it was.
fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Byte range selected between `anchor` and `cursor`, including the character
/// under whichever comes last. Line-wise selections cover whole lines.
fn selection_range(text: &str, anchor: usize, cursor: usize, linewise: bool) -> (usize, usize) {
    let (low, high) = (anchor.min(cursor), anchor.max(cursor).min(text.len()));
    let low = low.min(high);
    let rest = text.get(high..).unwrap_or("");
    if linewise {
        let start = text.get(..low).and_then(|s| s.rfind('\n')).map_or(0, |i| i + 1);
        let end = rest.find('\n').map_or(text.len(), |i| high + i + 1);
        (start, end)
    } else {
        (low, high + rest.chars().next().map_or(0, char::len_utf8))
    }
}

/// Byte offset of the nearest match of `query` after (or before) `cursor`,
/// wrapping around the ends of the text.
fn find_match(text: &str, query: &str, cursor: usize, forward: bool) -> Option<usize> {
    if forward {
        let next = cursor + text.get(cursor..)?.chars().next().map_or(0, char::len_utf8);
        text.get(next..)
            .and_then(|rest| rest.find(query))
            .map(|i| next + i)
            .or_else(|| text.find(query))
    } else {
        text.match_indices(query)
            .map(|(i, _)| i)
            .take_while(|&i| i < cursor)
            .last()
            .or_else(|| text.rfind(query))
    }
}

/// The line-comment marker for files with this extension.
fn comment_prefix(extension: &str) -> Option<&'static str> {
    match extension.to_ascii_lowercase().as_str() {
        "rs" | "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "go" | "java" | "js" | "jsx" | "ts"
        | "tsx" | "kt" | "swift" | "scala" | "dart" | "zig" | "php" => Some("//"),
        "py" | "sh" | "bash" | "zsh" | "toml" | "yaml" | "yml" | "rb" | "pl" | "r" | "ps1"
        | "nix" | "ex" | "exs" => Some("#"),
        "lua" | "sql" | "hs" | "elm" => Some("--"),
        _ => None,
    }
}

/// Remove `prefix` from every non-blank line if they all have it; otherwise add
/// it to each of them at the shallowest indentation.
fn toggle_comment_block(block: &str, prefix: &str) -> String {
    let blank = |l: &str| l.trim().is_empty();
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let lines = || block.split_inclusive('\n').filter(|l| !blank(l));
    let uncomment = lines().all(|l| l.trim_start().starts_with(prefix));
    let column = lines().map(indent).min().unwrap_or(0);
    block
        .split_inclusive('\n')
        .map(|line| {
            if blank(line) {
                line.to_string()
            } else if uncomment {
                let (head, rest) = line.split_at(indent(line));
                let rest = rest.strip_prefix(prefix).unwrap_or(rest);
                format!("{head}{}", rest.strip_prefix(' ').unwrap_or(rest))
            } else {
                let (head, rest) = line.split_at(column);
                format!("{head}{prefix} {rest}")
            }
        })
        .collect()
}

/// Create `path` as an empty file, with its parent folders. Returns `false`,
/// leaving it untouched, if the file is already there.
fn create_empty(path: &std::path::Path) -> anyhow::Result<bool> {
    let text = path.to_string_lossy();
    if path.file_name().is_none() || text.ends_with(std::path::is_separator) {
        anyhow::bail!("enter a file name, not a folder");
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    // `create_new` cannot overwrite an existing file.
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_file() => Ok(false),
        Err(e) => Err(e).with_context(|| format!("creating {}", path.display())),
    }
}

// ─── Key→chord string helper ─────────────────────────────────────────────────

/// Convert a `KeyEvent2` into the chord string used as config keymap keys,
/// e.g. `ctrl-p`, `ctrl-shift-p`, `f5`.
pub fn key_to_chord_str(key: &KeyEvent2) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if key.modifiers.ctrl { parts.push("ctrl"); }
    if key.modifiers.alt { parts.push("alt"); }
    // For Char keys, the character itself encodes shift (case for letters,
    // distinct glyph for symbols like $ vs 4), so the `shift` modifier is
    // redundant. Without this rule, Windows' spurious shift on Ctrl+letter
    // would also produce wrong chords like `ctrl-shift-q`.
    let is_char = matches!(&key.code, KeyCode::Char(_));
    if key.modifiers.shift && !is_char { parts.push("shift"); }
    if key.modifiers.super_key { parts.push("super"); }

    let key_part;
    let key_str: &str = match &key.code {
        KeyCode::Char(' ') => "space",
        KeyCode::Char(c) => {
            // For Ctrl/Alt+letter, normalise to lowercase so `Ctrl-Q` matches
            // `ctrl-q` regardless of whether Windows tagged it as `Q`+shift.
            // For plain typing keep the char as-is so `O` ≠ `o`.
            if c.is_alphabetic() && (key.modifiers.ctrl || key.modifiers.alt) {
                key_part = c.to_lowercase().next().unwrap_or(*c).to_string();
            } else {
                key_part = c.to_string();
            }
            &key_part
        }
        KeyCode::Enter => "enter",
        KeyCode::Backspace => "backspace",
        KeyCode::Delete => "delete",
        KeyCode::Tab => "tab",
        KeyCode::BackTab => "backtab",
        KeyCode::Escape => "escape",
        KeyCode::Up => "up",
        KeyCode::Down => "down",
        KeyCode::Left => "left",
        KeyCode::Right => "right",
        KeyCode::Home => "home",
        KeyCode::End => "end",
        KeyCode::PageUp => "pageup",
        KeyCode::PageDown => "pagedown",
        KeyCode::Insert => "insert",
        KeyCode::F(n) => {
            key_part = format!("f{n}");
            &key_part
        }
        // Some terminals send Ctrl-Space as NUL.
        KeyCode::Null => return "ctrl-space".to_owned(),
    };

    parts.push(key_str);
    parts.join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lb_tui::{KeyCode as KC, KeyEvent2, KeyModifiers};

    fn mods_none() -> KeyModifiers {
        KeyModifiers { ctrl: false, alt: false, shift: false, super_key: false }
    }

    fn mods_ctrl() -> KeyModifiers {
        KeyModifiers { ctrl: true, alt: false, shift: false, super_key: false }
    }

    fn mods_ctrl_shift() -> KeyModifiers {
        KeyModifiers { ctrl: true, alt: false, shift: true, super_key: false }
    }

    #[test]
    fn paste_normalizes_newlines_and_keeps_indentation() {
        assert_eq!(normalize_newlines("a\r\n\tb\r    c\n"), "a\n\tb\n    c\n");
    }

    #[test]
    fn selection_includes_last_character_in_either_direction() {
        assert_eq!(selection_range("héllo", 0, 1, false), (0, 3));
        assert_eq!(selection_range("héllo", 1, 0, false), (0, 3));
        assert_eq!(selection_range("ab", 2, 2, false), (2, 2));
    }

    #[test]
    fn line_selection_covers_whole_lines() {
        assert_eq!(selection_range("ab\ncd\nef", 4, 4, true), (3, 6));
        assert_eq!(selection_range("ab\ncd\nef", 7, 1, true), (0, 8));
    }

    #[test]
    fn search_moves_both_ways_and_wraps() {
        let text = "ab cd ab";
        assert_eq!(find_match(text, "ab", 0, true), Some(6));
        assert_eq!(find_match(text, "ab", 6, true), Some(0));
        assert_eq!(find_match(text, "ab", 6, false), Some(0));
        assert_eq!(find_match(text, "ab", 0, false), Some(6));
        assert_eq!(find_match(text, "zz", 0, true), None);
        assert_eq!(find_match("", "a", 0, true), None);
    }

    #[test]
    fn comment_toggle_round_trips() {
        let code = "    if x:\n\n        y()\n";
        let commented = toggle_comment_block(code, "#");
        assert_eq!(commented, "    # if x:\n\n    #     y()\n");
        assert_eq!(toggle_comment_block(&commented, "#"), code);
    }

    #[test]
    fn creating_a_file_makes_folders_and_never_overwrites() {
        let root = std::env::temp_dir().join(format!("lb-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("a").join("b.txt");
        assert!(create_empty(&file).unwrap());
        std::fs::write(&file, "keep").unwrap();
        assert!(!create_empty(&file).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep");
        assert!(create_empty(&root.join("a")).is_err(), "a folder is not a file");
        assert!(create_empty(&root.join("c/")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn chord_ctrl_p() {
        let key = KeyEvent2 { code: KC::Char('p'), modifiers: mods_ctrl() };
        assert_eq!(key_to_chord_str(&key), "ctrl-p");
    }

    #[test]
    fn ctrl_shift_letter_drops_shift() {
        // Windows reports Ctrl+letter with shift=true; the chord should still
        // match `ctrl-<letter>`, never `ctrl-shift-<letter>`.
        let key = KeyEvent2 { code: KC::Char('Q'), modifiers: mods_ctrl_shift() };
        assert_eq!(key_to_chord_str(&key), "ctrl-q");
    }

    #[test]
    fn ctrl_shift_nonletter_keeps_shift() {
        // Tab is not alphabetic — shift should be preserved for Ctrl+Shift+Tab.
        let key = KeyEvent2 { code: KC::Tab, modifiers: mods_ctrl_shift() };
        assert_eq!(key_to_chord_str(&key), "ctrl-shift-tab");
    }

    #[test]
    fn chord_f5() {
        let key = KeyEvent2 { code: KC::F(5), modifiers: mods_none() };
        assert_eq!(key_to_chord_str(&key), "f5");
    }

    #[test]
    fn chord_plain_char() {
        let key = KeyEvent2 { code: KC::Char('a'), modifiers: mods_none() };
        assert_eq!(key_to_chord_str(&key), "a");
    }
}

/// Highlight `text` and keep only the spans that have a colour in the theme.
pub(crate) fn color_spans(layer: &mut SyntaxLayer, text: &str) -> Vec<TuiHighlight> {
    let spans = layer.highlight(text);
    let named = |s: &lb_syntax::HighlightSpan| {
        let kind = layer.capture_name(s.capture).and_then(theme::name_kind)?;
        Some((kind, text.get(s.start..s.end)?))
    };

    // Every distinct function / type / variable name gets its own colour.
    let name_colors = theme::assign_name_colors(spans.iter().filter_map(named));

    spans
        .iter()
        .filter_map(|s| {
            let rgb = match named(s).and_then(|key| name_colors.get(&key)) {
                Some(rgb) => *rgb,
                None => layer.capture_name(s.capture).and_then(theme::color_for)?,
            };
            Some(TuiHighlight { start: s.start, end: s.end, rgb })
        })
        .collect()
}

#[cfg(test)]
mod chord_tests {
    use super::*;
    use lb_tui::KeyModifiers;

    fn chord(code: KeyCode, ctrl: bool) -> String {
        let mut modifiers = KeyModifiers::none();
        modifiers.ctrl = ctrl;
        key_to_chord_str(&KeyEvent2 { code, modifiers })
    }

    #[test]
    fn both_forms_of_ctrl_space_have_one_name() {
        assert_eq!(chord(KeyCode::Char(' '), true), "ctrl-space");
        assert_eq!(chord(KeyCode::Null, false), "ctrl-space");
        assert_eq!(chord(KeyCode::Char(' '), false), "space");
        assert_eq!(chord(KeyCode::Char('G'), true), "ctrl-g");
    }
}
