//! Types exchanged between the editor (host) and plugins that draw panels.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A key press forwarded to a focused plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Backspace,
    Tab,
    BackTab,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BufferInfo {
    pub name: String,
    pub path: Option<PathBuf>,
    pub dirty: bool,
}

/// Read-only editor state handed to plugins.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Directory the editor was started in.
    pub root: &'a Path,
    pub buffers: &'a [BufferInfo],
    /// Index into `buffers` of the buffer being edited.
    pub active: usize,
}

/// Something a plugin asks the editor to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostAction {
    Open(PathBuf),
    SwitchBuffer(usize),
    CloseBuffer(usize),
    Status(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelRow {
    pub text: String,
    /// Section headers are not selectable.
    pub header: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    pub title: String,
    pub rows: Vec<PanelRow>,
    /// Index into `rows` of the highlighted row.
    pub selected: Option<usize>,
    /// Search text, shown as an input line when set.
    pub input: Option<String>,
    pub footer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub label: String,
    pub active: bool,
    /// Highlighted by keyboard focus in the tab bar.
    pub selected: bool,
}

/// What a plugin wants on screen this frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub sidebar: Option<Panel>,
    pub overlay: Option<Panel>,
    pub tabs: Option<Vec<Tab>>,
}

/// Owned form of [`Context`], used to carry it across the library boundary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextData {
    pub root: PathBuf,
    pub buffers: Vec<BufferInfo>,
    pub active: usize,
}

impl ContextData {
    pub fn borrow(&self) -> Context<'_> {
        Context { root: &self.root, buffers: &self.buffers, active: self.active }
    }
}

impl From<&Context<'_>> for ContextData {
    fn from(c: &Context<'_>) -> Self {
        Self { root: c.root.to_path_buf(), buffers: c.buffers.to_vec(), active: c.active }
    }
}
