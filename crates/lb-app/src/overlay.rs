//! The actions overlay: a searchable menu (`Ctrl-Space` or `F1`), language
//! pickers and one-line prompts. In lists, typing filters the entries.

use lb_config::{CursorCfg, CursorShape};
use lb_plugin::PluginCommand;

use lb_tui::{KeyCode, KeyEvent2, OverlayModel, OverlayRow};

use crate::shortcuts::{Change, PanelOutcome, ShortcutPanel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Save,
    SaveAs,
    NewFile,
    Open,
    Reload,
    Hover,
    Definition,
    Completion,
    Problems,
    Format,
    FormatOnSave,
    ToggleHints,
    InstallGrammar,
    InstallServer,
    Quit,
    ForceQuit,
    /// A command offered by a plugin.
    Plugin(&'static str),
    InstallPlugin,
    Shortcuts,
    CursorStyle,
}

#[derive(Clone, Copy)]
struct MenuEntry {
    section: &'static str,
    label: &'static str,
    action: MenuAction,
}

const MENU: &[MenuEntry] = &[
    MenuEntry { section: "File", label: "Save", action: MenuAction::Save },
    MenuEntry { section: "File", label: "Save as...", action: MenuAction::SaveAs },
    MenuEntry { section: "File", label: "New file...", action: MenuAction::NewFile },
    MenuEntry { section: "File", label: "Open...", action: MenuAction::Open },
    MenuEntry { section: "File", label: "Reload file (F5)", action: MenuAction::Reload },
    MenuEntry { section: "Code", label: "Show type and docs", action: MenuAction::Hover },
    MenuEntry { section: "Code", label: "Go to definition", action: MenuAction::Definition },
    MenuEntry { section: "Code", label: "Complete", action: MenuAction::Completion },
    MenuEntry { section: "Code", label: "Problems...", action: MenuAction::Problems },
    MenuEntry { section: "Code", label: "Show / hide type hints", action: MenuAction::ToggleHints },
    MenuEntry { section: "Code", label: "Format document", action: MenuAction::Format },
    MenuEntry { section: "Code", label: "Format when saving: on / off", action: MenuAction::FormatOnSave },
    MenuEntry { section: "Language", label: "Install syntax highlighting...", action: MenuAction::InstallGrammar },
    MenuEntry { section: "Language", label: "Install language server...", action: MenuAction::InstallServer },
    MenuEntry { section: "Plugins", label: "Install plugin...", action: MenuAction::InstallPlugin },
    MenuEntry { section: "Settings", label: "Keyboard shortcuts...", action: MenuAction::Shortcuts },
    MenuEntry { section: "Settings", label: "Cursor style...", action: MenuAction::CursorStyle },
    MenuEntry { section: "Session", label: "Quit", action: MenuAction::Quit },
    MenuEntry { section: "Session", label: "Quit without saving", action: MenuAction::ForceQuit },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Grammar,
    Server,
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    SaveAs,
    Open,
    NewFile,
}

#[derive(Debug)]
pub enum Overlay {
    /// `selected` indexes the entries that match `query`.
    Menu { extra: Vec<PluginCommand>, query: String, selected: usize },
    Pick { kind: PickKind, items: Vec<String>, query: String, selected: usize },
    Input { kind: InputKind, text: String },
    Shortcuts(ShortcutPanel),
    /// Pick the cursor shape of each mode.
    Cursor { cursor: CursorCfg, selected: usize },
    /// Read-only text, such as hover documentation.
    Info { title: String, lines: Vec<String>, scroll: usize },
    /// `(label, detail)` entries filtered by `query`.
    List { kind: ListKind, items: Vec<(String, String)>, query: String, selected: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Problems,
}

/// Indices of the entries whose label matches `query`.
fn visible_list(items: &[(String, String)], query: &str) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, (label, _))| matches(query, label))
        .map(|(i, _)| i)
        .collect()
}

/// What the app should do after a key press.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Close,
    Action(MenuAction),
    Picked(PickKind, String),
    Submitted(InputKind, String),
    Shortcut(Change),
    /// The user changed a cursor shape.
    Cursor(CursorCfg),
    /// Index into the list's original items.
    Chosen(ListKind, usize),
}

/// Case-insensitive: every whitespace-separated word of `query` appears in `text`.
fn matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
}

fn visible_menu(query: &str, extra: &[PluginCommand]) -> Vec<MenuEntry> {
    let plugins = extra.iter().map(|c| MenuEntry {
        section: "Views",
        label: c.title,
        action: MenuAction::Plugin(c.name),
    });
    MENU.iter().copied().chain(plugins).filter(|e| matches(query, e.label)).collect()
}

fn visible_items<'a>(items: &'a [String], query: &str) -> Vec<&'a String> {
    items.iter().filter(|i| matches(query, i)).collect()
}

impl Overlay {
    /// The actions menu, with `plugins` commands listed under "Views".
    pub fn menu(plugins: &[PluginCommand]) -> Self {
        Overlay::Menu { extra: plugins.to_vec(), query: String::new(), selected: 0 }
    }

    pub fn pick(kind: PickKind, mut items: Vec<String>) -> Self {
        items.sort();
        Overlay::Pick { kind, items, query: String::new(), selected: 0 }
    }

    pub fn info(title: &str, lines: Vec<String>) -> Self {
        Overlay::Info { title: title.to_owned(), lines, scroll: 0 }
    }

    pub fn list(kind: ListKind, items: Vec<(String, String)>, query: String) -> Self {
        Overlay::List { kind, items, query, selected: 0 }
    }

    pub fn input(kind: InputKind, initial: String) -> Self {
        Overlay::Input { kind, text: initial }
    }

    /// `chord` is the editor's name for `key`, used when capturing shortcuts.
    pub fn handle_key(&mut self, key: &KeyEvent2, chord: &str) -> Outcome {
        // The panel handles every key itself, so any key can be captured.
        if let Overlay::Shortcuts(panel) = self {
            return match panel.handle_key(key, chord) {
                PanelOutcome::Stay => Outcome::Stay,
                PanelOutcome::Close => Outcome::Close,
                PanelOutcome::Change(change) => Outcome::Shortcut(change),
            };
        }
        let plain = !key.modifiers.ctrl && !key.modifiers.alt;
        if matches!(key.code, KeyCode::F(1)) && plain {
            return Outcome::Close;
        }
        if is_ctrl_space(key) {
            return Outcome::Close;
        }

        match self {
            Overlay::Info { lines, scroll, .. } => match key.code {
                KeyCode::Escape | KeyCode::Enter | KeyCode::Char('q') => Outcome::Close,
                KeyCode::Down | KeyCode::Char('j') => {
                    *scroll = (*scroll + 1).min(lines.len().saturating_sub(1));
                    Outcome::Stay
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    *scroll = scroll.saturating_sub(1);
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            },
            Overlay::List { kind, items, query, selected } => {
                let count = visible_list(items, query).len();
                match edit_list(key, query, selected, count) {
                    ListKey::Handled => Outcome::Stay,
                    ListKey::Close => Outcome::Close,
                    ListKey::Enter => visible_list(items, query)
                        .get(*selected)
                        .map_or(Outcome::Stay, |i| Outcome::Chosen(*kind, *i)),
                }
            }
            Overlay::Cursor { cursor, selected } => {
                if let Some(step) = list_step(key) {
                    *selected = moved(*selected, MODES.len(), step);
                    return Outcome::Stay;
                }
                let forward = match key.code {
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char('l' | ' ') => true,
                    KeyCode::Left | KeyCode::Char('h') => false,
                    KeyCode::Escape | KeyCode::Char('q') => return Outcome::Close,
                    _ => return Outcome::Stay,
                };
                let shape = shape_of(cursor, *selected);
                *shape = shape.cycle(forward);
                Outcome::Cursor(*cursor)
            }
            Overlay::Shortcuts(_) => Outcome::Stay,
            Overlay::Input { kind, text } => match key.code {
                KeyCode::Escape => Outcome::Close,
                KeyCode::Enter if !text.trim().is_empty() => {
                    Outcome::Submitted(*kind, text.trim().to_owned())
                }
                KeyCode::Backspace => {
                    text.pop();
                    Outcome::Stay
                }
                KeyCode::Char(c) if plain => {
                    text.push(c);
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            },
            Overlay::Menu { extra, query, selected } => {
                let count = visible_menu(query, extra).len();
                match edit_list(key, query, selected, count) {
                    ListKey::Handled => Outcome::Stay,
                    ListKey::Close => Outcome::Close,
                    ListKey::Enter => visible_menu(query, extra)
                        .get(*selected)
                        .map_or(Outcome::Stay, |e| Outcome::Action(e.action)),
                }
            }
            Overlay::Pick { kind, items, query, selected } => {
                let count = visible_items(items, query).len();
                match edit_list(key, query, selected, count) {
                    ListKey::Handled => Outcome::Stay,
                    ListKey::Close => Outcome::Close,
                    ListKey::Enter => visible_items(items, query)
                        .get(*selected)
                        .map_or(Outcome::Stay, |item| Outcome::Picked(*kind, (*item).clone())),
                }
            }
        }
    }

    pub fn model(&self) -> OverlayModel {
        const FOOTER: &str = "type to filter  Up/Down move  Enter select  Esc back";
        match self {
            Overlay::Menu { extra, query, selected } => {
                let mut rows = Vec::new();
                let mut selected_row = None;
                let mut section = "";
                for (i, entry) in visible_menu(query, extra).into_iter().enumerate() {
                    if entry.section != section {
                        section = entry.section;
                        rows.push(OverlayRow { text: section.to_owned(), selectable: false });
                    }
                    if i == *selected {
                        selected_row = Some(rows.len());
                    }
                    rows.push(OverlayRow { text: entry.label.to_owned(), selectable: true });
                }
                if rows.is_empty() {
                    rows.push(OverlayRow { text: "no matches".to_owned(), selectable: false });
                }
                OverlayModel {
                    title: "Actions".to_owned(),
                    rows,
                    selected: selected_row,
                    input: Some(query.clone()),
                    footer: FOOTER.to_owned(),
                }
            }
            Overlay::Pick { kind, items, query, selected } => {
                let mut rows: Vec<OverlayRow> = visible_items(items, query)
                    .into_iter()
                    .map(|i| OverlayRow { text: i.clone(), selectable: true })
                    .collect();
                let has_matches = !rows.is_empty();
                if !has_matches {
                    rows.push(OverlayRow { text: "no matches".to_owned(), selectable: false });
                }
                OverlayModel {
                    title: match kind {
                        PickKind::Grammar => "Install syntax highlighting".to_owned(),
                        PickKind::Server => "Install language server".to_owned(),
                        PickKind::Plugin => "Install plugin".to_owned(),
                    },
                    rows,
                    selected: has_matches.then_some(*selected),
                    input: Some(query.clone()),
                    footer: FOOTER.to_owned(),
                }
            }
            Overlay::Info { title, lines, scroll } => OverlayModel {
                title: title.clone(),
                rows: lines
                    .iter()
                    .skip(*scroll)
                    .map(|l| OverlayRow { text: l.clone(), selectable: false })
                    .collect(),
                selected: None,
                input: None,
                footer: "j/k scroll  Esc close".to_owned(),
            },
            Overlay::List { kind, items, query, selected } => {
                let mut rows: Vec<OverlayRow> = visible_list(items, query)
                    .into_iter()
                    .filter_map(|i| items.get(i))
                    .map(|(label, detail)| OverlayRow {
                        text: format!("{label}  {detail}").trim_end().to_owned(),
                        selectable: true,
                    })
                    .collect();
                let has_matches = !rows.is_empty();
                if !has_matches {
                    rows.push(OverlayRow { text: "no matches".to_owned(), selectable: false });
                }
                OverlayModel {
                    title: match kind {
                        ListKind::Problems => "Problems".to_owned(),
                    },
                    rows,
                    selected: has_matches.then_some(*selected),
                    input: Some(query.clone()),
                    footer: FOOTER.to_owned(),
                }
            }
            Overlay::Cursor { cursor, selected } => {
                let mut shown = *cursor;
                OverlayModel {
                    title: "Cursor style".to_owned(),
                    rows: MODES
                        .iter()
                        .enumerate()
                        .map(|(i, mode)| OverlayRow {
                            text: format!("{mode:<14} < {} >", shape_of(&mut shown, i).name()),
                            selectable: true,
                        })
                        .collect(),
                    selected: Some(*selected),
                    input: None,
                    footer: "j/k mode  h/l change  Esc close".to_owned(),
                }
            }
            Overlay::Shortcuts(panel) => panel.model(),
            Overlay::Input { kind, text } => OverlayModel {
                title: match kind {
                    InputKind::SaveAs => "Save as".to_owned(),
                    InputKind::Open => "Open file".to_owned(),
                    InputKind::NewFile => "New file".to_owned(),
                },
                rows: Vec::new(),
                selected: None,
                input: Some(text.clone()),
                footer: "type a path  Enter confirm  Esc cancel".to_owned(),
            },
        }
    }
}

/// `Ctrl-Space` arrives as a space with Ctrl on most terminals and as NUL on others.
pub fn is_ctrl_space(key: &KeyEvent2) -> bool {
    matches!(key.code, KeyCode::Null)
        || (matches!(key.code, KeyCode::Char(' ')) && key.modifiers.ctrl && !key.modifiers.alt)
}

enum ListKey {
    Handled,
    Close,
    Enter,
}

/// Shared key handling for searchable lists: typing edits `query`, arrows /
/// Tab / Ctrl-N / Ctrl-P / Ctrl-J / Ctrl-K move, `Esc` clears the query and
/// then closes.
fn edit_list(key: &KeyEvent2, query: &mut String, selected: &mut usize, count: usize) -> ListKey {
    let ctrl = key.modifiers.ctrl && !key.modifiers.alt;
    let step: Option<isize> = match key.code {
        KeyCode::Down | KeyCode::Tab => Some(1),
        KeyCode::Up | KeyCode::BackTab => Some(-1),
        KeyCode::Char('n' | 'j') if ctrl => Some(1),
        KeyCode::Char('p' | 'k') if ctrl => Some(-1),
        _ => None,
    };
    if let Some(step) = step {
        *selected = moved(*selected, count, step);
        return ListKey::Handled;
    }
    match key.code {
        KeyCode::Enter => ListKey::Enter,
        KeyCode::Escape if query.is_empty() => ListKey::Close,
        KeyCode::Escape => {
            query.clear();
            *selected = 0;
            ListKey::Handled
        }
        KeyCode::Backspace => {
            query.pop();
            *selected = 0;
            ListKey::Handled
        }
        KeyCode::Char(c) if !key.modifiers.ctrl && !key.modifiers.alt => {
            query.push(c);
            *selected = 0;
            ListKey::Handled
        }
        _ => ListKey::Handled,
    }
}

const MODES: [&str; 3] = ["Normal mode", "Insert mode", "Visual mode"];

/// The setting shown in row `index` of the cursor panel.
fn shape_of(cursor: &mut CursorCfg, index: usize) -> &mut CursorShape {
    match index {
        0 => &mut cursor.normal,
        1 => &mut cursor.insert,
        _ => &mut cursor.visual,
    }
}

/// Movement in a list that has no search field.
fn list_step(key: &KeyEvent2) -> Option<isize> {
    match key.code {
        KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => Some(1),
        KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => Some(-1),
        _ => None,
    }
}

fn moved(current: usize, len: usize, step: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (current as isize + step).rem_euclid(len as isize) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use lb_tui::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent2 {
        KeyEvent2 { code, modifiers: KeyModifiers::none() }
    }

    fn ch(c: char) -> KeyEvent2 {
        key(KeyCode::Char(c))
    }

    fn ctrl(c: char) -> KeyEvent2 {
        let mut k = ch(c);
        k.modifiers.ctrl = true;
        k
    }

    fn type_text(o: &mut Overlay, text: &str) {
        for c in text.chars() {
            o.handle_key(&ch(c), "");
        }
    }

    #[test]
    fn typing_filters_the_menu() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "save");
        let labels: Vec<_> = o.model().rows.into_iter().filter(|r| r.selectable).map(|r| r.text).collect();
        assert_eq!(labels, vec!["Save", "Save as..."]);
    }

    #[test]
    fn filter_is_case_insensitive_and_matches_each_word() {
        assert!(matches("HIGHLIGHT", "Install syntax highlighting..."));
        assert!(matches("file reload", "Reload file (F5)"));
        assert!(matches("", "anything"));
        assert!(!matches("rld", "Reload file (F5)"));
        assert!(!matches("zz", "Save"));
    }

    #[test]
    fn enter_picks_from_the_filtered_list() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "open");
        assert_eq!(o.handle_key(&key(KeyCode::Enter), ""), Outcome::Action(MenuAction::Open));
    }

    #[test]
    fn arrows_tab_and_ctrl_keys_move_and_wrap() {
        let mut o = Overlay::menu(&[]);
        o.handle_key(&key(KeyCode::Down), "");
        assert!(matches!(o, Overlay::Menu { selected: 1, .. }));
        o.handle_key(&ctrl('n'), "");
        o.handle_key(&key(KeyCode::Tab), "");
        assert!(matches!(o, Overlay::Menu { selected: 3, .. }));
        o.handle_key(&ctrl('p'), "");
        o.handle_key(&ctrl('k'), "");
        o.handle_key(&key(KeyCode::Up), "");
        o.handle_key(&key(KeyCode::BackTab), "");
        assert!(matches!(o, Overlay::Menu { selected: 18, .. }));
    }

    #[test]
    fn letters_j_and_k_are_search_text_not_navigation() {
        let mut o = Overlay::menu(&[]);
        o.handle_key(&ch('j'), "");
        assert!(matches!(&o, Overlay::Menu { query, selected: 0, .. } if query == "j"));
    }

    #[test]
    fn escape_clears_the_query_then_closes() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "qu");
        assert_eq!(o.handle_key(&key(KeyCode::Escape), ""), Outcome::Stay);
        assert!(matches!(&o, Overlay::Menu { query, .. } if query.is_empty()));
        assert_eq!(o.handle_key(&key(KeyCode::Escape), ""), Outcome::Close);
    }

    #[test]
    fn backspace_edits_the_query() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "sx");
        o.handle_key(&key(KeyCode::Backspace), "");
        assert!(matches!(&o, Overlay::Menu { query, .. } if query == "s"));
    }

    #[test]
    fn f1_and_ctrl_space_close() {
        assert_eq!(Overlay::menu(&[]).handle_key(&key(KeyCode::F(1)), ""), Outcome::Close);
        assert_eq!(Overlay::menu(&[]).handle_key(&ctrl(' '), ""), Outcome::Close);
        assert_eq!(Overlay::menu(&[]).handle_key(&key(KeyCode::Null), ""), Outcome::Close);
    }

    #[test]
    fn space_is_typed_into_the_search() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "save as");
        assert_eq!(o.handle_key(&key(KeyCode::Enter), ""), Outcome::Action(MenuAction::SaveAs));
    }

    #[test]
    fn no_matches_shows_a_notice_and_enter_does_nothing() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "zzz");
        let model = o.model();
        assert_eq!(model.rows.len(), 1);
        assert_eq!(model.selected, None);
        assert_eq!(o.handle_key(&key(KeyCode::Enter), ""), Outcome::Stay);
    }

    #[test]
    fn menu_hides_sections_without_matches() {
        let mut o = Overlay::menu(&[]);
        type_text(&mut o, "quit");
        let headers: Vec<_> = o.model().rows.into_iter().filter(|r| !r.selectable).map(|r| r.text).collect();
        assert_eq!(headers, vec!["Session"]);
    }

    #[test]
    fn plugin_commands_are_listed_and_searchable() {
        let commands = [PluginCommand { name: "explorer.toggle", title: "File explorer" }];
        let mut o = Overlay::menu(&commands);
        assert!(o.model().rows.iter().any(|r| !r.selectable && r.text == "Views"));
        type_text(&mut o, "explorer");
        assert_eq!(
            o.handle_key(&key(KeyCode::Enter), ""),
            Outcome::Action(MenuAction::Plugin("explorer.toggle"))
        );
    }

    #[test]
    fn cursor_panel_changes_one_mode_at_a_time() {
        let mut o = Overlay::Cursor { cursor: CursorCfg::default(), selected: 0 };
        o.handle_key(&ch('j'), "j");
        let Outcome::Cursor(cursor) = o.handle_key(&ch('l'), "l") else {
            panic!("expected a change");
        };
        assert_eq!(cursor.insert, CursorShape::BlinkingBlock);
        assert_eq!(cursor.normal, CursorShape::Block);
        assert!(o.model().rows[1].text.contains("blinking block"));
        assert_eq!(o.handle_key(&key(KeyCode::Escape), "escape"), Outcome::Close);
    }

    #[test]
    fn picker_filters_languages() {
        let mut o = Overlay::pick(PickKind::Grammar, vec!["rust".into(), "python".into(), "json".into()]);
        type_text(&mut o, "py");
        assert_eq!(
            o.handle_key(&key(KeyCode::Enter), ""),
            Outcome::Picked(PickKind::Grammar, "python".into())
        );
    }

    #[test]
    fn input_collects_text_and_submits_trimmed() {
        let mut o = Overlay::input(InputKind::SaveAs, String::new());
        type_text(&mut o, " a.py");
        o.handle_key(&key(KeyCode::Backspace), "");
        o.handle_key(&ch('y'), "");
        assert_eq!(
            o.handle_key(&key(KeyCode::Enter), ""),
            Outcome::Submitted(InputKind::SaveAs, "a.py".into())
        );
    }

    #[test]
    fn empty_input_does_not_submit_and_escape_closes() {
        let mut o = Overlay::input(InputKind::Open, String::new());
        assert_eq!(o.handle_key(&key(KeyCode::Enter), ""), Outcome::Stay);
        assert_eq!(o.handle_key(&key(KeyCode::Escape), ""), Outcome::Close);
    }
}
