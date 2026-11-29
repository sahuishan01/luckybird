use std::collections::HashMap;

use tracing::debug;

use crate::panel::{Context, HostAction, Key, Layout};

type Handler = Box<dyn Fn() + Send + Sync>;

/// An editor plugin. Implementors are linked into the binary at compile time.
pub trait Plugin {
    fn name(&self) -> &'static str;

    /// Called once when the plugin is registered.
    fn register(&self, api: &mut PluginApi);

    /// Run one of the commands this plugin added with [`PluginApi::add_command`].
    fn run_command(&mut self, _command: &str, _context: &Context) -> Vec<HostAction> {
        Vec::new()
    }

    /// `true` while the plugin has keyboard focus.
    fn wants_keys(&self) -> bool {
        false
    }

    /// Handle a key; only called while [`Plugin::wants_keys`] is `true`.
    fn handle_key(&mut self, _key: Key, _context: &Context) -> Vec<HostAction> {
        Vec::new()
    }

    /// Panels to draw this frame.
    fn layout(&mut self, _context: &Context) -> Layout {
        Layout::default()
    }
}

/// A command a plugin offers, listed in the actions menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommand {
    pub name: &'static str,
    pub title: &'static str,
}

/// Registration surface handed to [`Plugin::register`].
#[derive(Default)]
pub struct PluginApi {
    keymap: HashMap<String, String>,
    events: HashMap<String, Vec<Handler>>,
    commands: Vec<PluginCommand>,
}

impl PluginApi {
    /// The `(chord, command)` pairs bound so far.
    pub fn key_bindings(&self) -> Vec<(String, String)> {
        self.keymap.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub fn commands(&self) -> &[PluginCommand] {
        &self.commands
    }

    /// Bind `chord` to the command called `command`.
    pub fn bind_key(&mut self, chord: impl Into<String>, command: impl Into<String>) {
        self.keymap.insert(chord.into(), command.into());
    }

    /// Run `handler` whenever `event` is fired.
    pub fn on_event(&mut self, event: impl Into<String>, handler: impl Fn() + Send + Sync + 'static) {
        self.events.entry(event.into()).or_default().push(Box::new(handler));
    }

    /// Offer a command handled by [`Plugin::run_command`].
    pub fn add_command(&mut self, name: &'static str, title: &'static str) {
        self.commands.push(PluginCommand { name, title });
    }
}

/// Holds registered plugins and routes commands, keys and layout.
#[derive(Default)]
pub struct PluginRuntime {
    api: PluginApi,
    plugins: Vec<Box<dyn Plugin>>,
    /// Command name to index into `plugins`.
    owners: HashMap<&'static str, usize>,
}

impl PluginRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, plugin: Box<dyn Plugin>) {
        debug!(plugin = plugin.name(), "registering plugin");
        let first_new = self.api.commands.len();
        plugin.register(&mut self.api);
        let index = self.plugins.len();
        for command in self.api.commands.iter().skip(first_new) {
            self.owners.insert(command.name, index);
        }
        self.plugins.push(plugin);
    }

    /// Run all handlers registered for `event`.
    pub fn fire_event(&self, event: &str) {
        if let Some(handlers) = self.api.events.get(event) {
            for handler in handlers {
                handler();
            }
        }
    }

    /// Command name bound to `chord` by a plugin, if any.
    pub fn command_for(&self, chord: &str) -> Option<&str> {
        self.api.keymap.get(chord).map(String::as_str)
    }

    pub fn commands(&self) -> &[PluginCommand] {
        &self.api.commands
    }

    /// Run a plugin command. `None` when no plugin owns `command`.
    pub fn run_command(&mut self, command: &str, context: &Context) -> Option<Vec<HostAction>> {
        let index = *self.owners.get(command)?;
        let plugin = self.plugins.get_mut(index)?;
        Some(plugin.run_command(command, context))
    }

    /// Default `(chord, command)` bindings of all plugins.
    pub fn key_bindings(&self) -> Vec<(String, String)> {
        self.api.key_bindings()
    }

    /// Names of the registered plugins.
    pub fn names(&self) -> Vec<&'static str> {
        self.plugins.iter().map(|p| p.name()).collect()
    }

    pub fn has_focus(&self) -> bool {
        self.plugins.iter().any(|p| p.wants_keys())
    }

    /// Send `key` to the focused plugin. `None` when no plugin has focus.
    pub fn handle_key(&mut self, key: Key, context: &Context) -> Option<Vec<HostAction>> {
        let plugin = self.plugins.iter_mut().find(|p| p.wants_keys())?;
        Some(plugin.handle_key(key, context))
    }

    /// Merged layout; for each slot the first plugin providing it wins.
    pub fn layout(&mut self, context: &Context) -> Layout {
        let mut merged = Layout::default();
        for plugin in &mut self.plugins {
            let layout = plugin.layout(context);
            merged.sidebar = merged.sidebar.or(layout.sidebar);
            merged.overlay = merged.overlay.or(layout.overlay);
            merged.tabs = merged.tabs.or(layout.tabs);
        }
        merged
    }

    pub fn is_active(&self) -> bool {
        !self.plugins.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Demo(Arc<AtomicUsize>);

    impl Plugin for Demo {
        fn name(&self) -> &'static str {
            "demo"
        }

        fn register(&self, api: &mut PluginApi) {
            api.bind_key("ctrl-k", "demo.hello");
            api.add_command("demo.hello", "Say hello");
            let hits = Arc::clone(&self.0);
            api.on_event("on_load", move || {
                hits.fetch_add(1, Ordering::SeqCst);
            });
        }

        fn run_command(&mut self, _command: &str, _context: &Context) -> Vec<HostAction> {
            vec![HostAction::Status("hello".into())]
        }
    }

    fn context() -> Context<'static> {
        Context { root: Path::new("."), buffers: &[], active: 0 }
    }

    #[test]
    fn inactive_until_a_plugin_is_registered() {
        let mut rt = PluginRuntime::new();
        assert!(!rt.is_active());
        rt.register(Box::new(Demo(Arc::default())));
        assert!(rt.is_active());
        assert!(!rt.has_focus());
    }

    #[test]
    fn fire_event_with_no_handlers_is_noop() {
        PluginRuntime::new().fire_event("on_load");
    }

    #[test]
    fn plugin_keymap_and_command_are_routed() {
        let mut rt = PluginRuntime::new();
        rt.register(Box::new(Demo(Arc::default())));
        assert_eq!(rt.command_for("ctrl-k"), Some("demo.hello"));
        assert_eq!(rt.command_for("ctrl-j"), None);
        assert_eq!(
            rt.run_command("demo.hello", &context()),
            Some(vec![HostAction::Status("hello".into())])
        );
        assert_eq!(rt.run_command("nope", &context()), None);
        assert_eq!(rt.handle_key(Key::Enter, &context()), None);
    }

    #[test]
    fn event_handlers_run() {
        let hits = Arc::new(AtomicUsize::new(0));
        let mut rt = PluginRuntime::new();
        rt.register(Box::new(Demo(Arc::clone(&hits))));
        rt.fire_event("on_load");
        rt.fire_event("on_load");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }
}
