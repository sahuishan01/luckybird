//! File explorer and buffer switcher, as a compile-time plugin.
//!
//! The tree can be shown as a left sidebar or a searchable overlay; the open
//! buffers as an overlay, a top bar or a sidebar section. `Ctrl-T` switches the
//! style of whichever has focus.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

mod tree;

use std::path::Path;

use lb_plugin::{Context, HostAction, Key, Layout, Panel, PanelRow, Plugin, PluginApi, Tab};

use tree::{Node, Tree};

pub const TOGGLE_EXPLORER: &str = "explorer.toggle";
pub const EXPLORER_STYLE: &str = "explorer.style";
pub const SHOW_BUFFERS: &str = "buffers.show";
pub const BUFFER_STYLE: &str = "buffers.style";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TreeStyle {
    #[default]
    Sidebar,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BufferStyle {
    #[default]
    Overlay,
    Tabs,
    Sidebar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Focus {
    #[default]
    Editor,
    Tree,
    Buffers,
}

#[derive(Default)]
pub struct Explorer {
    tree_style: TreeStyle,
    buffer_style: BufferStyle,
    focus: Focus,
    /// The tree / buffer list is kept visible in the sidebar.
    tree_open: bool,
    buffers_open: bool,
    tree: Tree,
    tree_selected: usize,
    buffer_selected: usize,
    query: String,
    /// `/` search in the sidebar tree (the overlay is always searchable).
    searching: bool,
}

/// Movement shared by every list: arrows and `Ctrl-J/K/N/P` always, plain
/// `j`/`k` only when letters are not search text.
fn step(key: Key, letters_move: bool) -> Option<isize> {
    match key {
        Key::Down | Key::Tab | Key::Ctrl('j' | 'n') => Some(1),
        Key::Up | Key::BackTab | Key::Ctrl('k' | 'p') => Some(-1),
        Key::Char('j') if letters_move => Some(1),
        Key::Char('k') if letters_move => Some(-1),
        _ => None,
    }
}

fn moved(current: usize, len: usize, step: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (current as isize + step).rem_euclid(len as isize) as usize
}

/// Case-insensitive: every word of `query` appears in `text`.
fn matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|w| text.contains(&w.to_lowercase()))
}

impl Explorer {
    pub fn new() -> Self {
        Self::default()
    }

    fn text_mode(&self) -> bool {
        self.tree_style == TreeStyle::Overlay || self.searching
    }

    /// The rows the tree view currently lists: the tree, or search matches.
    fn tree_nodes(&mut self, root: &Path) -> Vec<Node> {
        if self.query.is_empty() {
            self.tree.visible(root)
        } else {
            let query = self.query.clone();
            self.tree.search(root, |rel| matches(&query, rel))
        }
    }

    /// Indices of the buffers the buffer list currently shows.
    fn buffer_matches(&self, context: &Context) -> Vec<usize> {
        let filtering = self.buffer_style == BufferStyle::Overlay;
        context
            .buffers
            .iter()
            .enumerate()
            .filter(|(_, b)| !filtering || matches(&self.query, &b.name))
            .map(|(i, _)| i)
            .collect()
    }

    fn leave(&mut self) {
        self.focus = Focus::Editor;
        self.query.clear();
        self.searching = false;
    }

    fn focus_tree(&mut self) {
        self.leave();
        self.focus = Focus::Tree;
        self.tree.refresh();
        self.tree_open = self.tree_style == TreeStyle::Sidebar;
    }

    fn focus_buffers(&mut self, context: &Context) {
        self.leave();
        self.focus = Focus::Buffers;
        self.buffer_selected = context.active;
        self.buffers_open = self.buffer_style == BufferStyle::Sidebar;
    }

    fn toggle_tree(&mut self) {
        match (self.tree_style, self.focus) {
            (_, Focus::Tree) => {
                self.tree_open = false;
                self.leave();
            }
            _ => self.focus_tree(),
        }
    }

    fn toggle_buffers(&mut self, context: &Context) {
        if self.focus == Focus::Buffers {
            self.buffers_open = false;
            self.leave();
        } else {
            self.focus_buffers(context);
        }
    }

    fn switch_tree_style(&mut self) {
        self.tree_style = match self.tree_style {
            TreeStyle::Sidebar => TreeStyle::Overlay,
            TreeStyle::Overlay => TreeStyle::Sidebar,
        };
        self.focus_tree();
    }

    fn switch_buffer_style(&mut self, context: &Context) {
        self.buffer_style = match self.buffer_style {
            BufferStyle::Overlay => BufferStyle::Tabs,
            BufferStyle::Tabs => BufferStyle::Sidebar,
            BufferStyle::Sidebar => BufferStyle::Overlay,
        };
        self.focus_buffers(context);
    }

    fn open_node(&mut self, node: &Node) -> Vec<HostAction> {
        if node.is_dir {
            self.tree.toggle(&node.path);
            return Vec::new();
        }
        if self.tree_style == TreeStyle::Overlay {
            self.tree_open = false;
        }
        self.leave();
        vec![HostAction::Open(node.path.clone())]
    }

    fn tree_key(&mut self, key: Key, context: &Context) -> Vec<HostAction> {
        let text_mode = self.text_mode();
        let nodes = self.tree_nodes(context.root);
        self.tree_selected = self.tree_selected.min(nodes.len().saturating_sub(1));

        if let Some(step) = step(key, !text_mode) {
            self.tree_selected = moved(self.tree_selected, nodes.len(), step);
            return Vec::new();
        }
        let current = nodes.get(self.tree_selected);
        match key {
            Key::Enter => {
                if let Some(node) = current.cloned() {
                    return self.open_node(&node);
                }
            }
            Key::Right => {
                if let Some(node) = current.filter(|n| n.is_dir) {
                    self.tree.expand(&node.path);
                }
            }
            Key::Char('l') if !text_mode => {
                if let Some(node) = current.filter(|n| n.is_dir) {
                    self.tree.expand(&node.path);
                }
            }
            Key::Left => self.collapse(&nodes),
            Key::Char('h') if !text_mode => self.collapse(&nodes),
            Key::Char('/') if !text_mode => {
                self.searching = true;
                self.tree_selected = 0;
            }
            Key::Char('r') if !text_mode => self.tree.refresh(),
            Key::Char('q') if !text_mode => self.leave(),
            Key::Char(c) if text_mode => {
                self.query.push(c);
                self.tree_selected = 0;
            }
            Key::Backspace if text_mode => {
                self.query.pop();
                self.tree_selected = 0;
            }
            Key::Escape if !self.query.is_empty() => {
                self.query.clear();
                self.tree_selected = 0;
            }
            Key::Escape if self.searching => self.searching = false,
            Key::Escape => {
                if self.tree_style == TreeStyle::Overlay {
                    self.tree_open = false;
                }
                self.leave();
            }
            _ => {}
        }
        Vec::new()
    }

    /// Close the selected directory, or jump to the parent of the selection.
    fn collapse(&mut self, nodes: &[Node]) {
        let Some(node) = nodes.get(self.tree_selected) else {
            return;
        };
        if node.is_dir && node.expanded {
            self.tree.toggle(&node.path);
        } else if let Some(parent) = node.path.parent() {
            if let Some(index) = nodes.iter().position(|n| n.path == parent) {
                self.tree_selected = index;
            }
        }
    }

    fn buffer_key(&mut self, key: Key, context: &Context) -> Vec<HostAction> {
        let text_mode = self.buffer_style == BufferStyle::Overlay;
        let shown = self.buffer_matches(context);
        self.buffer_selected = self.buffer_selected.min(shown.len().saturating_sub(1));

        let tabs = self.buffer_style == BufferStyle::Tabs;
        let step = match key {
            Key::Right if tabs => Some(1),
            Key::Left if tabs => Some(-1),
            Key::Char('l') if tabs => Some(1),
            Key::Char('h') if tabs => Some(-1),
            other => step(other, !text_mode),
        };
        if let Some(step) = step {
            self.buffer_selected = moved(self.buffer_selected, shown.len(), step);
            return Vec::new();
        }

        let current = shown.get(self.buffer_selected).copied();
        match key {
            Key::Enter => {
                if let Some(index) = current {
                    self.buffers_open = false;
                    self.leave();
                    return vec![HostAction::SwitchBuffer(index)];
                }
            }
            Key::Ctrl('x') => return current.map(HostAction::CloseBuffer).into_iter().collect(),
            Key::Char('x') if !text_mode => {
                return current.map(HostAction::CloseBuffer).into_iter().collect();
            }
            Key::Char('q') if !text_mode => self.leave(),
            Key::Char(c) if text_mode => {
                self.query.push(c);
                self.buffer_selected = 0;
            }
            Key::Backspace if text_mode => {
                self.query.pop();
                self.buffer_selected = 0;
            }
            Key::Escape if !self.query.is_empty() => {
                self.query.clear();
                self.buffer_selected = 0;
            }
            Key::Escape => self.leave(),
            _ => {}
        }
        Vec::new()
    }

    fn tree_rows(&mut self, root: &Path) -> (Vec<PanelRow>, Option<usize>) {
        let nodes = self.tree_nodes(root);
        self.tree_selected = self.tree_selected.min(nodes.len().saturating_sub(1));
        let selected = (self.focus == Focus::Tree && !nodes.is_empty()).then_some(self.tree_selected);
        let mut rows: Vec<PanelRow> = nodes
            .iter()
            .map(|n| {
                let marker = match (n.is_dir, n.expanded) {
                    (true, true) => "- ",
                    (true, false) => "+ ",
                    (false, _) => "  ",
                };
                let slash = if n.is_dir { "/" } else { "" };
                PanelRow {
                    text: format!("{}{marker}{}{slash}", "  ".repeat(n.depth), n.name),
                    header: false,
                }
            })
            .collect();
        if rows.is_empty() {
            rows.push(PanelRow { text: "no matches".to_owned(), header: true });
        }
        (rows, selected)
    }

    fn buffer_rows(&self, context: &Context) -> (Vec<PanelRow>, Option<usize>) {
        let shown = self.buffer_matches(context);
        let mut rows: Vec<PanelRow> = shown
            .iter()
            .filter_map(|&i| context.buffers.get(i).map(|b| (i, b)))
            .map(|(i, b)| {
                let active = if i == context.active { "* " } else { "  " };
                let dirty = if b.dirty { " [+]" } else { "" };
                PanelRow { text: format!("{active}{}{dirty}", b.name), header: false }
            })
            .collect();
        let selected = (self.focus == Focus::Buffers && !rows.is_empty())
            .then(|| self.buffer_selected.min(rows.len() - 1));
        if rows.is_empty() {
            rows.push(PanelRow { text: "no matches".to_owned(), header: true });
        }
        (rows, selected)
    }

    fn sidebar(&mut self, context: &Context) -> Option<Panel> {
        let show_buffers = self.buffer_style == BufferStyle::Sidebar && self.buffers_open;
        let show_tree = self.tree_style == TreeStyle::Sidebar && self.tree_open;
        if !show_buffers && !show_tree {
            return None;
        }
        let header = |text: &str| PanelRow { text: text.to_owned(), header: true };
        let mut rows = Vec::new();
        let mut selected = None;
        if show_buffers {
            rows.push(header("Buffers"));
            let (list, sel) = self.buffer_rows(context);
            selected = selected.or(sel.map(|s| s + rows.len()));
            rows.extend(list);
        }
        if show_tree {
            rows.push(header("Files"));
            let (list, sel) = self.tree_rows(context.root);
            selected = selected.or(sel.map(|s| s + rows.len()));
            rows.extend(list);
        }
        let footer = match self.focus {
            Focus::Tree if self.searching => "Enter open  Esc back",
            Focus::Tree => "/ find  ^T style  Esc",
            Focus::Buffers => "x close  ^T style  Esc",
            Focus::Editor => "^E files  ^B buffers",
        };
        Some(Panel {
            title: "Explorer".to_owned(),
            rows,
            selected,
            input: self.searching.then(|| self.query.clone()),
            footer,
        })
    }

    fn overlay(&mut self, context: &Context) -> Option<Panel> {
        match self.focus {
            Focus::Tree if self.tree_style == TreeStyle::Overlay => {
                let (rows, selected) = self.tree_rows(context.root);
                Some(Panel {
                    title: "Files".to_owned(),
                    rows,
                    selected,
                    input: Some(self.query.clone()),
                    footer: "type to find  Enter open  ^T sidebar  Esc",
                })
            }
            Focus::Buffers if self.buffer_style == BufferStyle::Overlay => {
                let (rows, selected) = self.buffer_rows(context);
                Some(Panel {
                    title: "Buffers".to_owned(),
                    rows,
                    selected,
                    input: Some(self.query.clone()),
                    footer: "Enter switch  ^X close  ^T style  Esc",
                })
            }
            _ => None,
        }
    }

    fn tabs(&self, context: &Context) -> Option<Vec<Tab>> {
        (self.buffer_style == BufferStyle::Tabs).then(|| {
            context
                .buffers
                .iter()
                .enumerate()
                .map(|(i, b)| Tab {
                    label: format!("{}{}", b.name, if b.dirty { " [+]" } else { "" }),
                    active: i == context.active,
                    selected: self.focus == Focus::Buffers && i == self.buffer_selected,
                })
                .collect()
        })
    }
}

impl Plugin for Explorer {
    fn name(&self) -> &'static str {
        "explorer"
    }

    fn register(&self, api: &mut PluginApi) {
        api.add_command(TOGGLE_EXPLORER, "File explorer (Ctrl-E)");
        api.add_command(EXPLORER_STYLE, "File explorer: switch sidebar / overlay");
        api.add_command(SHOW_BUFFERS, "Open buffers (Ctrl-B)");
        api.add_command(BUFFER_STYLE, "Buffers: switch overlay / top bar / sidebar");
        api.bind_key("ctrl-e", TOGGLE_EXPLORER);
        api.bind_key("ctrl-b", SHOW_BUFFERS);
    }

    fn run_command(&mut self, command: &str, context: &Context) -> Vec<HostAction> {
        match command {
            TOGGLE_EXPLORER => self.toggle_tree(),
            EXPLORER_STYLE => self.switch_tree_style(),
            SHOW_BUFFERS => self.toggle_buffers(context),
            BUFFER_STYLE => self.switch_buffer_style(context),
            _ => {}
        }
        Vec::new()
    }

    fn wants_keys(&self) -> bool {
        self.focus != Focus::Editor
    }

    fn handle_key(&mut self, key: Key, context: &Context) -> Vec<HostAction> {
        match (key, self.focus) {
            (Key::Ctrl('e'), _) => self.toggle_tree(),
            (Key::Ctrl('b'), _) => self.toggle_buffers(context),
            (Key::Ctrl('t'), Focus::Tree) => self.switch_tree_style(),
            (Key::Ctrl('t'), Focus::Buffers) => self.switch_buffer_style(context),
            (_, Focus::Tree) => return self.tree_key(key, context),
            (_, Focus::Buffers) => return self.buffer_key(key, context),
            (_, Focus::Editor) => {}
        }
        Vec::new()
    }

    fn layout(&mut self, context: &Context) -> Layout {
        Layout {
            sidebar: self.sidebar(context),
            overlay: self.overlay(context),
            tabs: self.tabs(context),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lb_plugin::BufferInfo;
    use std::path::PathBuf;

    /// A fresh directory containing `src/main.rs`, `src/util.rs`, `readme.md`
    /// and a `target/` folder that must stay hidden.
    fn project(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("lb-explorer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        for file in ["src/main.rs", "src/util.rs", "readme.md", "target/junk"] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        root
    }

    fn buffers() -> Vec<BufferInfo> {
        ["one.rs", "two.py"]
            .iter()
            .map(|n| BufferInfo { name: (*n).to_owned(), path: None, dirty: *n == "two.py" })
            .collect()
    }

    fn context<'a>(root: &'a Path, buffers: &'a [BufferInfo]) -> Context<'a> {
        Context { root, buffers, active: 0 }
    }

    fn texts(panel: &Panel) -> Vec<&str> {
        panel.rows.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn sidebar_lists_directories_first_and_hides_build_output() {
        let root = project("list");
        let ctx = context(&root, &[]);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        let side = e.layout(&ctx).sidebar.unwrap();
        assert_eq!(texts(&side), vec!["Files", "+ src/", "  readme.md"]);
        assert!(e.wants_keys());
    }

    #[test]
    fn enter_expands_a_directory_then_opens_a_file_and_keeps_the_sidebar() {
        let root = project("open");
        let ctx = context(&root, &[]);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        assert!(e.handle_key(Key::Enter, &ctx).is_empty());
        e.handle_key(Key::Char('j'), &ctx);
        let actions = e.handle_key(Key::Enter, &ctx);
        assert_eq!(actions, vec![HostAction::Open(root.join("src").join("main.rs"))]);
        assert!(!e.wants_keys());
        assert!(e.layout(&ctx).sidebar.is_some());
    }

    #[test]
    fn h_jumps_to_the_parent_then_collapses() {
        let root = project("collapse");
        let ctx = context(&root, &[]);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        e.handle_key(Key::Char('l'), &ctx);
        e.handle_key(Key::Char('j'), &ctx);
        e.handle_key(Key::Char('h'), &ctx);
        e.handle_key(Key::Char('h'), &ctx);
        let side = e.layout(&ctx).sidebar.unwrap();
        assert_eq!(texts(&side), vec!["Files", "+ src/", "  readme.md"]);
    }

    #[test]
    fn ctrl_t_switches_to_a_searchable_overlay() {
        let root = project("overlay");
        let ctx = context(&root, &[]);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        e.handle_key(Key::Ctrl('t'), &ctx);
        let layout = e.layout(&ctx);
        assert!(layout.sidebar.is_none());
        assert!(layout.overlay.is_some());
        for c in "util".chars() {
            e.handle_key(Key::Char(c), &ctx);
        }
        let actions = e.handle_key(Key::Enter, &ctx);
        assert_eq!(actions, vec![HostAction::Open(root.join("src").join("util.rs"))]);
        assert!(e.layout(&ctx).overlay.is_none());
    }

    #[test]
    fn slash_searches_inside_the_sidebar() {
        let root = project("slash");
        let ctx = context(&root, &[]);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        for key in [Key::Char('/'), Key::Char('m'), Key::Char('a'), Key::Char('i')] {
            e.handle_key(key, &ctx);
        }
        let actions = e.handle_key(Key::Enter, &ctx);
        assert_eq!(actions, vec![HostAction::Open(root.join("src").join("main.rs"))]);
    }

    #[test]
    fn escape_returns_focus_to_the_editor() {
        let root = project("escape");
        let ctx = context(&root, &[]);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        e.handle_key(Key::Escape, &ctx);
        assert!(!e.wants_keys());
        e.run_command(TOGGLE_EXPLORER, &ctx);
        e.handle_key(Key::Ctrl('e'), &ctx);
        assert!(e.layout(&ctx).sidebar.is_none());
    }

    #[test]
    fn buffer_overlay_filters_switches_and_closes() {
        let list = buffers();
        let ctx = context(Path::new("."), &list);
        let mut e = Explorer::new();
        e.run_command(SHOW_BUFFERS, &ctx);
        for c in "two".chars() {
            e.handle_key(Key::Char(c), &ctx);
        }
        assert_eq!(e.handle_key(Key::Ctrl('x'), &ctx), vec![HostAction::CloseBuffer(1)]);
        assert_eq!(e.handle_key(Key::Enter, &ctx), vec![HostAction::SwitchBuffer(1)]);
        assert!(!e.wants_keys());
    }

    #[test]
    fn buffer_style_cycles_overlay_tabs_sidebar() {
        let list = buffers();
        let ctx = context(Path::new("."), &list);
        let mut e = Explorer::new();
        e.run_command(SHOW_BUFFERS, &ctx);
        assert!(e.layout(&ctx).overlay.is_some());

        e.handle_key(Key::Ctrl('t'), &ctx);
        let layout = e.layout(&ctx);
        assert_eq!(layout.tabs.as_ref().map(Vec::len), Some(2));
        assert!(layout.overlay.is_none() && layout.sidebar.is_none());
        e.handle_key(Key::Right, &ctx);
        assert!(e.layout(&ctx).tabs.unwrap()[1].selected);

        e.handle_key(Key::Ctrl('t'), &ctx);
        let layout = e.layout(&ctx);
        assert!(layout.tabs.is_none());
        assert_eq!(texts(&layout.sidebar.unwrap()), vec!["Buffers", "* one.rs", "  two.py [+]"]);
        assert_eq!(e.handle_key(Key::Char('x'), &ctx), vec![HostAction::CloseBuffer(0)]);
    }

    #[test]
    fn tabs_stay_visible_without_focus() {
        let list = buffers();
        let ctx = context(Path::new("."), &list);
        let mut e = Explorer::new();
        e.run_command(BUFFER_STYLE, &ctx);
        e.handle_key(Key::Escape, &ctx);
        let tabs = e.layout(&ctx).tabs.unwrap();
        assert!(tabs[0].active && !tabs[0].selected);
    }

    #[test]
    fn sidebar_can_hold_buffers_and_files_together() {
        let root = project("both");
        let list = buffers();
        let ctx = context(&root, &list);
        let mut e = Explorer::new();
        e.run_command(TOGGLE_EXPLORER, &ctx);
        e.run_command(BUFFER_STYLE, &ctx); // tabs
        e.run_command(BUFFER_STYLE, &ctx); // sidebar
        let side = e.layout(&ctx).sidebar.unwrap();
        let rows = texts(&side);
        assert_eq!(rows[0], "Buffers");
        assert!(rows.contains(&"Files"));
    }
}
