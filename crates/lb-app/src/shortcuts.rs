//! Keyboard shortcut customisation: which actions can be rebound, how the
//! user's changes are layered over the defaults, and the panel that edits them.
//!
//! A binding key is a chord (`ctrl-s`), optionally prefixed with the mode it
//! applies to (`normal:u`). An empty command means "explicitly unbound".

use std::collections::BTreeMap;

use lb_config::KeyMap;
use lb_plugin::PluginCommand;
use lb_tui::{KeyCode, KeyEvent2, OverlayModel, OverlayRow};

/// Always opens the menu, so a bad binding can never lock the user out.
pub const RESERVED_MENU_KEY: &str = "f1";
pub const OPEN_MENU: &str = "open_menu";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Works in every mode.
    Global,
    Normal,
    Insert,
}

impl Scope {
    fn binding(self, chord: &str) -> String {
        match self {
            Scope::Global => chord.to_owned(),
            Scope::Normal => format!("normal:{chord}"),
            Scope::Insert => format!("insert:{chord}"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Scope::Global => "Any mode",
            Scope::Normal => "Normal mode",
            Scope::Insert => "Insert mode",
        }
    }
}

/// Split a binding key into its scope and chord.
fn parse(binding: &str) -> (Scope, &str) {
    if let Some(chord) = binding.strip_prefix("normal:") {
        (Scope::Normal, chord)
    } else if let Some(chord) = binding.strip_prefix("insert:") {
        (Scope::Insert, chord)
    } else {
        (Scope::Global, binding)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub command: String,
    pub title: String,
    pub scope: Scope,
}

const BUILTIN: &[(Scope, &str, &str)] = &[
    (Scope::Global, OPEN_MENU, "Open actions menu"),
    (Scope::Global, "save", "Save"),
    (Scope::Global, "new_buffer", "New file"),
    (Scope::Global, "format", "Format document"),
    (Scope::Normal, "half_page_down", "Half page down"),
    (Scope::Normal, "half_page_up", "Half page up"),
    (Scope::Normal, "indent", "Indent lines"),
    (Scope::Normal, "outdent", "Outdent lines"),
    (Scope::Insert, "outdent", "Outdent line"),
    (Scope::Global, "toggle_format_on_save", "Format on save on / off"),
    (Scope::Global, "reload", "Reload file"),
    (Scope::Global, "undo", "Undo"),
    (Scope::Global, "redo", "Redo"),
    (Scope::Global, "next_buffer", "Next buffer"),
    (Scope::Global, "prev_buffer", "Previous buffer"),
    (Scope::Global, "close_buffer", "Close buffer"),
    (Scope::Global, "quit", "Quit"),
    (Scope::Global, "force_quit", "Quit without saving"),
    (Scope::Normal, "enter_visual_mode", "Visual selection"),
    (Scope::Normal, "enter_visual_line_mode", "Visual line selection"),
    (Scope::Normal, "paste", "Paste"),
    (Scope::Normal, "search", "Search"),
    (Scope::Normal, "search_next", "Next match"),
    (Scope::Normal, "search_prev", "Previous match"),
    (Scope::Normal, "move_doc_end", "End of file"),
    (Scope::Global, "copy", "Copy"),
    (Scope::Global, "cut", "Cut"),
    (Scope::Global, "select_all", "Select all"),
    (Scope::Global, "toggle_comment", "Comment / uncomment"),
    (Scope::Normal, "enter_insert_mode", "Insert at cursor"),
    (Scope::Normal, "enter_insert_after", "Insert after cursor"),
    (Scope::Normal, "open_line_below", "New line below"),
    (Scope::Normal, "open_line_above", "New line above"),
    (Scope::Normal, "move_left", "Move left"),
    (Scope::Normal, "move_down", "Move down"),
    (Scope::Normal, "move_up", "Move up"),
    (Scope::Normal, "move_right", "Move right"),
    (Scope::Normal, "move_word_forward", "Next word"),
    (Scope::Normal, "move_word_backward", "Previous word"),
    (Scope::Normal, "move_word_end", "End of word"),
    (Scope::Normal, "move_line_start", "Start of line"),
    (Scope::Normal, "move_line_end", "End of line"),
    (Scope::Normal, "delete_forward", "Delete character"),
    (Scope::Normal, "undo", "Undo"),
    (Scope::Normal, "redo", "Redo"),
    (Scope::Normal, "quit", "Quit"),
    (Scope::Normal, "hover", "Show type and docs"),
    (Scope::Global, "goto_definition", "Go to definition"),
    (Scope::Normal, "show_problems", "List problems"),
    (Scope::Global, "toggle_hints", "Show / hide type hints"),
    (Scope::Insert, "trigger_completion", "Complete"),
    (Scope::Insert, "enter_normal_mode", "Back to Normal mode"),
];

/// Every action that can be rebound, including plugin commands.
pub fn actions(plugins: &[PluginCommand]) -> Vec<Action> {
    let builtin = BUILTIN.iter().map(|(scope, command, title)| Action {
        command: (*command).to_owned(),
        title: (*title).to_owned(),
        scope: *scope,
    });
    let plugin = plugins.iter().map(|c| Action {
        command: c.name.to_owned(),
        // Menu titles may mention the default key, which may no longer be true.
        title: c.title.split(" (").next().unwrap_or(c.title).to_owned(),
        scope: Scope::Global,
    });
    builtin.chain(plugin).collect()
}

/// The bindings in force: `base` (defaults and `config.toml`), then plugin
/// defaults for chords nobody uses, then the user's own changes.
pub fn effective(base: &KeyMap, plugins: &[(String, String)], user: &BTreeMap<String, String>) -> KeyMap {
    let mut map = base.clone();
    map.0.entry("ctrl-space".to_owned()).or_insert_with(|| OPEN_MENU.to_owned());
    for (chord, command) in plugins {
        map.0.entry(chord.clone()).or_insert_with(|| command.clone());
    }
    for (binding, command) in user {
        map.0.insert(binding.clone(), command.clone());
    }
    map
}

/// The chords currently bound to `action`, sorted.
pub fn chords_for(map: &KeyMap, action: &Action) -> Vec<String> {
    let mut chords: Vec<String> = map
        .0
        .iter()
        .filter(|(binding, command)| **command == action.command && parse(binding).0 == action.scope)
        .map(|(binding, _)| parse(binding).1.to_owned())
        .collect();
    chords.sort();
    chords
}

/// Bindings that would compete with `chord` for `action`: the same chord in the
/// same scope, or one in a scope that overlaps it.
fn competing(map: &KeyMap, action: &Action, chord: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = map
        .0
        .iter()
        .filter(|(binding, command)| {
            let (scope, bound) = parse(binding);
            let overlaps =
                scope == action.scope || scope == Scope::Global || action.scope == Scope::Global;
            bound == chord && overlaps && !command.is_empty() && **command != action.command
        })
        .map(|(b, c)| (b.clone(), c.clone()))
        .collect();
    out.sort();
    out
}

/// Why `chord` cannot be used for `action`, if it cannot.
pub fn rejection(action: &Action, chord: &str) -> Option<&'static str> {
    if chord == RESERVED_MENU_KEY {
        return Some("F1 is reserved for the menu");
    }
    let types_text = chord.chars().count() == 1
        || matches!(chord, "space" | "enter" | "tab" | "backspace");
    if types_text && action.scope != Scope::Normal {
        return Some(if action.scope == Scope::Insert {
            "use two typing keys (like jk), or add Ctrl or Alt"
        } else {
            "that key types text here; add Ctrl or Alt"
        });
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Make `chord` the only key for the action.
    Bind { action: Action, chord: String },
    Unbind(Action),
    Reset(Action),
}

/// Apply `change` to the user's overrides. `defaults` is the effective map
/// without any user changes.
pub fn apply(change: &Change, defaults: &KeyMap, user: &mut BTreeMap<String, String>) {
    let current = |user: &BTreeMap<String, String>| effective(defaults, &[], user);
    let unbind = |action: &Action, user: &mut BTreeMap<String, String>| {
        for chord in chords_for(&current(user), action) {
            let binding = action.scope.binding(&chord);
            if defaults.0.contains_key(&binding) {
                user.insert(binding, String::new());
            } else {
                user.remove(&binding);
            }
        }
    };
    match change {
        Change::Unbind(action) => unbind(action, user),
        Change::Bind { action, chord } => {
            unbind(action, user);
            let target = action.scope.binding(chord);
            // A mode binding hides a global one, so clear competitors elsewhere.
            for (binding, _) in competing(&current(user), action, chord) {
                if binding != target {
                    user.insert(binding, String::new());
                }
            }
            if defaults.0.get(&target) == Some(&action.command) {
                user.remove(&target);
            } else {
                user.insert(target, action.command.clone());
            }
        }
        Change::Reset(action) => {
            user.retain(|binding, command| {
                let (scope, _) = parse(binding);
                let moved_here = scope == action.scope && *command == action.command;
                let default_here = scope == action.scope
                    && defaults.0.get(binding) == Some(&action.command);
                !(moved_here || default_here)
            });
            // A default key may have been cleared from another scope.
            for chord in chords_for(defaults, action) {
                for (binding, _) in competing(&current(user), action, &chord) {
                    user.remove(&binding);
                }
                user.retain(|b, c| !(c.is_empty() && parse(b).1 == chord));
            }
        }
    }
}

// ─── Panel ───────────────────────────────────────────────────────────────────

#[derive(Debug)]
enum Step {
    List,
    /// Waiting for the new key.
    /// `typed` holds the first key of a two-key Insert sequence.
    Capture { action: Action, message: String, typed: String },
    /// The captured key belongs to something else.
    Confirm { action: Action, chord: String, taken_by: String },
}

#[derive(Debug)]
pub struct ShortcutPanel {
    actions: Vec<Action>,
    /// Effective bindings, refreshed after each change.
    keys: KeyMap,
    query: String,
    selected: usize,
    step: Step,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PanelOutcome {
    Stay,
    Close,
    Change(Change),
}

impl ShortcutPanel {
    pub fn new(actions: Vec<Action>, keys: KeyMap) -> Self {
        Self { actions, keys, query: String::new(), selected: 0, step: Step::List }
    }

    pub fn refresh(&mut self, keys: KeyMap) {
        self.keys = keys;
    }

    fn visible(&self) -> Vec<&Action> {
        let words: Vec<String> = self.query.split_whitespace().map(str::to_lowercase).collect();
        self.actions
            .iter()
            .filter(|a| {
                let text = format!(
                    "{} {} {}",
                    a.title,
                    a.scope.label(),
                    chords_for(&self.keys, a).join(" ")
                )
                .to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .collect()
    }

    fn title_of(&self, command: &str) -> String {
        self.actions
            .iter()
            .find(|a| a.command == command)
            .map_or_else(|| command.to_owned(), |a| a.title.clone())
    }

    /// `chord` is the editor's name for `key`, empty if it has none.
    pub fn handle_key(&mut self, key: &KeyEvent2, chord: &str) -> PanelOutcome {
        let escape = matches!(key.code, KeyCode::Escape);
        match &self.step {
            Step::Capture { action, typed, .. } => {
                let action = action.clone();
                let mut typed = typed.clone();
                if escape {
                    self.step = Step::List;
                    return PanelOutcome::Stay;
                }
                // In Insert mode a typing key starts a two-key sequence.
                let typing = chord.chars().count() == 1;
                let chord = if action.scope == Scope::Insert && typing {
                    typed.push_str(chord);
                    if typed.chars().count() < 2 {
                        let message = format!("{typed} ... now the second key");
                        self.step = Step::Capture { action, message, typed };
                        return PanelOutcome::Stay;
                    }
                    typed
                } else {
                    chord.to_owned()
                };
                let retry = |action, message| Step::Capture { action, message, typed: String::new() };
                if chord.is_empty() {
                    self.step = retry(action, "that key is not supported".to_owned());
                } else if let Some(why) = rejection(&action, &chord) {
                    let message = format!("{chord}: {why}");
                    self.step = retry(action, message);
                } else if let Some((_, command)) = competing(&self.keys, &action, &chord).first() {
                    let taken_by = self.title_of(command);
                    self.step = Step::Confirm { action, chord, taken_by };
                } else {
                    self.step = Step::List;
                    return PanelOutcome::Change(Change::Bind { action, chord });
                }
                PanelOutcome::Stay
            }
            Step::Confirm { action, chord, .. } => {
                if matches!(key.code, KeyCode::Enter) {
                    let change = Change::Bind { action: action.clone(), chord: chord.clone() };
                    self.step = Step::List;
                    return PanelOutcome::Change(change);
                }
                if escape {
                    self.step = Step::List;
                }
                PanelOutcome::Stay
            }
            Step::List => self.list_key(key),
        }
    }

    fn list_key(&mut self, key: &KeyEvent2) -> PanelOutcome {
        let ctrl = key.modifiers.ctrl && !key.modifiers.alt;
        let count = self.visible().len();
        let selected = self.visible().get(self.selected).map(|a| (*a).clone());
        let step: Option<isize> = match key.code {
            KeyCode::Down | KeyCode::Tab => Some(1),
            KeyCode::Up | KeyCode::BackTab => Some(-1),
            KeyCode::Char('n' | 'j') if ctrl => Some(1),
            KeyCode::Char('p' | 'k') if ctrl => Some(-1),
            _ => None,
        };
        if let Some(step) = step {
            if count > 0 {
                self.selected = (self.selected as isize + step).rem_euclid(count as isize) as usize;
            }
            return PanelOutcome::Stay;
        }
        match key.code {
            KeyCode::Enter => {
                if let Some(action) = selected {
                    self.step =
                        Step::Capture { action, message: String::new(), typed: String::new() };
                }
            }
            KeyCode::Delete => {
                if let Some(action) = selected {
                    return PanelOutcome::Change(Change::Unbind(action));
                }
            }
            KeyCode::Char('r') if ctrl => {
                if let Some(action) = selected {
                    return PanelOutcome::Change(Change::Reset(action));
                }
            }
            KeyCode::Escape if self.query.is_empty() => return PanelOutcome::Close,
            KeyCode::Escape => {
                self.query.clear();
                self.selected = 0;
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.selected = 0;
            }
            KeyCode::Char(c) if !key.modifiers.ctrl && !key.modifiers.alt => {
                self.query.push(c);
                self.selected = 0;
            }
            _ => {}
        }
        PanelOutcome::Stay
    }

    pub fn model(&self) -> OverlayModel {
        let line = |text: String| OverlayRow { text, selectable: false };
        let prompt = |title: String, rows: Vec<OverlayRow>, footer: &str| OverlayModel {
            title,
            rows,
            selected: None,
            input: None,
            footer: footer.to_owned(),
        };
        match &self.step {
            Step::Capture { action, message, .. } => {
                let mut rows = vec![
                    line(format!("{} ({})", action.title, action.scope.label())),
                    line("Press the new key...".to_owned()),
                ];
                if !message.is_empty() {
                    rows.push(line(message.clone()));
                }
                prompt("Change shortcut".to_owned(), rows, "Esc cancel")
            }
            Step::Confirm { action, chord, taken_by } => prompt(
                "Key already in use".to_owned(),
                vec![
                    line(format!("{chord} runs: {taken_by}")),
                    line(format!("Give it to: {}", action.title)),
                ],
                "Enter replace  Esc cancel",
            ),
            Step::List => {
                let mut rows = Vec::new();
                let mut selected = None;
                let mut scope = None;
                for (i, action) in self.visible().into_iter().enumerate() {
                    // Plugin actions follow the built-in ones, so a scope can repeat.
                    if scope != Some(action.scope) {
                        scope = Some(action.scope);
                        rows.push(line(action.scope.label().to_owned()));
                    }
                    if i == self.selected {
                        selected = Some(rows.len());
                    }
                    let chords = chords_for(&self.keys, action);
                    let mut keys = if chords.is_empty() { "-".to_owned() } else { chords.join(", ") };
                    if action.command == OPEN_MENU {
                        keys = format!("f1, {keys}").trim_end_matches(", -").to_owned();
                    }
                    rows.push(OverlayRow {
                        text: format!("{:<22} {keys}", action.title),
                        selectable: true,
                    });
                }
                if rows.is_empty() {
                    rows.push(line("no matches".to_owned()));
                }
                OverlayModel {
                    title: "Keyboard shortcuts".to_owned(),
                    rows,
                    selected,
                    input: Some(self.query.clone()),
                    footer: "Enter change  Del clear  ^R reset  Esc".to_owned(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lb_tui::KeyModifiers;

    fn defaults() -> KeyMap {
        effective(&KeyMap::builtin_defaults(), &[("ctrl-e".into(), "explorer.toggle".into())], &BTreeMap::new())
    }

    fn action(command: &str, scope: Scope) -> Action {
        Action { command: command.into(), title: command.into(), scope }
    }

    fn after(changes: &[Change]) -> (KeyMap, BTreeMap<String, String>) {
        let base = defaults();
        let mut user = BTreeMap::new();
        for change in changes {
            apply(change, &base, &mut user);
        }
        (effective(&base, &[], &user), user)
    }

    #[test]
    fn menu_has_ctrl_space_by_default() {
        assert_eq!(chords_for(&defaults(), &action(OPEN_MENU, Scope::Global)), vec!["ctrl-space"]);
    }

    #[test]
    fn binding_replaces_the_old_key() {
        let save = action("save", Scope::Global);
        let (map, user) = after(&[Change::Bind { action: save.clone(), chord: "ctrl-g".into() }]);
        assert_eq!(chords_for(&map, &save), vec!["ctrl-g"]);
        assert_eq!(user.get("ctrl-s").map(String::as_str), Some(""));
    }

    #[test]
    fn binding_a_taken_key_takes_it_away() {
        let save = action("save", Scope::Global);
        let (map, _) = after(&[Change::Bind { action: save.clone(), chord: "ctrl-z".into() }]);
        assert_eq!(map.0.get("ctrl-z").map(String::as_str), Some("save"));
        assert!(chords_for(&map, &action("undo", Scope::Global)).is_empty());
    }

    #[test]
    fn a_global_binding_is_not_hidden_by_a_mode_binding() {
        let save = action("save", Scope::Global);
        // `normal:ctrl-r` is redo; it would otherwise win over the new global key.
        let (map, _) = after(&[Change::Bind { action: save, chord: "ctrl-r".into() }]);
        assert_eq!(map.0.get("normal:ctrl-r").map(String::as_str), Some(""));
        assert_eq!(map.0.get("ctrl-r").map(String::as_str), Some("save"));
    }

    #[test]
    fn unbind_then_reset_restores_the_default() {
        let toggle = action("explorer.toggle", Scope::Global);
        let (map, _) = after(&[Change::Unbind(toggle.clone())]);
        assert!(chords_for(&map, &toggle).is_empty());
        let (map, user) = after(&[Change::Unbind(toggle.clone()), Change::Reset(toggle.clone())]);
        assert_eq!(chords_for(&map, &toggle), vec!["ctrl-e"]);
        assert!(user.is_empty());
    }

    #[test]
    fn reset_reclaims_a_default_key_given_to_something_else() {
        let save = action("save", Scope::Global);
        let undo = action("undo", Scope::Global);
        let (map, user) = after(&[
            Change::Bind { action: save.clone(), chord: "ctrl-z".into() },
            Change::Reset(undo.clone()),
        ]);
        assert_eq!(chords_for(&map, &undo), vec!["ctrl-z"]);
        assert!(!user.values().any(|c| c == "save"));
    }

    #[test]
    fn typing_keys_and_f1_are_rejected_where_they_would_do_harm() {
        let save = action("save", Scope::Global);
        let down = action("move_down", Scope::Normal);
        assert!(rejection(&save, "s").is_some());
        assert!(rejection(&save, "space").is_some());
        assert!(rejection(&save, "f1").is_some());
        assert!(rejection(&save, "ctrl-g").is_none());
        assert!(rejection(&down, "n").is_none());
    }

    fn key(code: KeyCode) -> KeyEvent2 {
        KeyEvent2 { code, modifiers: KeyModifiers::none() }
    }

    fn panel() -> ShortcutPanel {
        ShortcutPanel::new(actions(&[]), defaults())
    }

    fn search(p: &mut ShortcutPanel, text: &str) {
        for c in text.chars() {
            p.handle_key(&key(KeyCode::Char(c)), "");
        }
    }

    #[test]
    fn panel_searches_captures_and_reports_the_change() {
        let mut p = panel();
        search(&mut p, "reload");
        assert_eq!(p.handle_key(&key(KeyCode::Enter), "enter"), PanelOutcome::Stay);
        assert_eq!(p.model().title, "Change shortcut");
        let outcome = p.handle_key(&key(KeyCode::F(6)), "f6");
        assert!(matches!(
            outcome,
            PanelOutcome::Change(Change::Bind { ref chord, .. }) if chord == "f6"
        ));
    }

    #[test]
    fn panel_asks_before_taking_a_key_in_use() {
        let mut p = panel();
        search(&mut p, "reload");
        p.handle_key(&key(KeyCode::Enter), "enter");
        assert_eq!(p.handle_key(&key(KeyCode::Null), "ctrl-s"), PanelOutcome::Stay);
        assert_eq!(p.model().title, "Key already in use");
        assert!(matches!(p.handle_key(&key(KeyCode::Enter), "enter"), PanelOutcome::Change(_)));
    }

    #[test]
    fn two_typing_keys_make_an_insert_sequence() {
        let mut p = panel();
        search(&mut p, "back to normal");
        p.handle_key(&key(KeyCode::Enter), "enter");
        assert_eq!(p.handle_key(&key(KeyCode::Char('j')), "j"), PanelOutcome::Stay);
        let outcome = p.handle_key(&key(KeyCode::Char('k')), "k");
        assert!(matches!(
            outcome,
            PanelOutcome::Change(Change::Bind { ref chord, .. }) if chord == "jk"
        ));
    }

    #[test]
    fn escape_backs_out_step_by_step() {
        let mut p = panel();
        search(&mut p, "save");
        p.handle_key(&key(KeyCode::Enter), "enter");
        assert_eq!(p.handle_key(&key(KeyCode::Escape), "escape"), PanelOutcome::Stay);
        assert_eq!(p.handle_key(&key(KeyCode::Escape), "escape"), PanelOutcome::Stay);
        assert_eq!(p.handle_key(&key(KeyCode::Escape), "escape"), PanelOutcome::Close);
    }
}

#[cfg(test)]
mod merged_defaults {
    use lb_config::KeyMap;

    use crate::commands::from_name;

    #[test]
    fn editing_keys_are_bound_to_real_commands() {
        let map = KeyMap::builtin_defaults();
        for (key, command) in [
            ("normal:v", "enter_visual_mode"),
            ("normal:V", "enter_visual_line_mode"),
            ("normal:p", "paste"),
            ("normal:/", "search"),
            ("normal:K", "hover"),
            ("visual:y", "copy"),
            ("visual:d", "cut"),
            ("ctrl-c", "copy"),
            ("f12", "goto_definition"),
        ] {
            assert_eq!(map.0.get(key).map(String::as_str), Some(command), "{key}");
            assert!(from_name(command).is_some(), "{command}");
        }
        // `g`, `y` and `d` must stay free in Normal mode to start `gg`, `gd`, `yy`, `dd`.
        for key in ["normal:g", "normal:y", "normal:d"] {
            assert!(!map.0.contains_key(key), "{key}");
        }
    }
}
