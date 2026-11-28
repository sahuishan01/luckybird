//! Types exchanged between the editor (host) and plugins that draw panels.

use std::path::{Path, PathBuf};

/// A key press forwarded to a focused plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAction {
    Open(PathBuf),
    SwitchBuffer(usize),
    CloseBuffer(usize),
    Status(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelRow {
    pub text: String,
    /// Section headers are not selectable.
    pub header: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Panel {
    pub title: String,
    pub rows: Vec<PanelRow>,
    /// Index into `rows` of the highlighted row.
    pub selected: Option<usize>,
    /// Search text, shown as an input line when set.
    pub input: Option<String>,
    pub footer: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub label: String,
    pub active: bool,
    /// Highlighted by keyboard focus in the tab bar.
    pub selected: bool,
}

/// What a plugin wants on screen this frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub sidebar: Option<Panel>,
    pub overlay: Option<Panel>,
    pub tabs: Option<Vec<Tab>>,
}
