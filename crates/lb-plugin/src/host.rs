//! The editor side of the C interface: a loaded library acting as a [`Plugin`].

use std::ffi::c_void;
use std::path::Path;

use libloading::Library;
use tracing::warn;

use crate::abi::{ABI_VERSION, Buf, Registration, Reply, Request};
use crate::panel::{Context, ContextData, HostAction, Key, Layout};
use crate::runtime::{Plugin, PluginApi};

type CreateFn = unsafe extern "C" fn() -> *mut c_void;
type CallFn = unsafe extern "C" fn(*mut c_void, *const u8, usize) -> Buf;
type FreeFn = unsafe extern "C" fn(Buf);
type DestroyFn = unsafe extern "C" fn(*mut c_void);

pub struct LoadedPlugin {
    name: &'static str,
    instance: *mut c_void,
    call: CallFn,
    free: FreeFn,
    destroy: DestroyFn,
    registration: Registration,
    wants_keys: bool,
    /// Keeps the code behind the function pointers mapped; dropped last.
    _library: Library,
}

impl LoadedPlugin {
    /// Load the plugin library at `path`.
    ///
    /// Loading runs the library's code with the editor's privileges, so the
    /// caller must only pass files it trusts (the editor verifies a checksum).
    pub fn load(name: &'static str, path: &Path) -> Result<Self, String> {
        // SAFETY: the caller only passes verified plugin libraries.
        let library = unsafe { Library::new(path) }.map_err(|e| e.to_string())?;
        // SAFETY: each symbol is looked up with the signature `abi` documents,
        // and the version is checked before any other function is called.
        let (create, call, free, destroy) = unsafe {
            let version = library
                .get::<unsafe extern "C" fn() -> u32>(b"lb_plugin_abi_version\0")
                .map_err(|e| format!("not a luckybird plugin: {e}"))?;
            let version = version();
            if version != ABI_VERSION {
                return Err(format!(
                    "plugin uses interface version {version}, this editor needs {ABI_VERSION}"
                ));
            }
            let symbol = |e: libloading::Error| e.to_string();
            (
                *library.get::<CreateFn>(b"lb_plugin_create\0").map_err(symbol)?,
                *library.get::<CallFn>(b"lb_plugin_call\0").map_err(symbol)?,
                *library.get::<FreeFn>(b"lb_plugin_free\0").map_err(symbol)?,
                *library.get::<DestroyFn>(b"lb_plugin_destroy\0").map_err(symbol)?,
            )
        };
        // SAFETY: `create` has no preconditions.
        let instance = unsafe { create() };
        if instance.is_null() {
            return Err("plugin failed to start".to_owned());
        }
        let mut plugin = Self {
            name,
            instance,
            call,
            free,
            destroy,
            registration: Registration::default(),
            wants_keys: false,
            _library: library,
        };
        let reply = plugin.send(&Request::Register)?;
        plugin.registration = reply.registration.ok_or("plugin did not register")?;
        Ok(plugin)
    }

    fn send(&mut self, request: &Request) -> Result<Reply, String> {
        let bytes = serde_json::to_vec(request).map_err(|e| e.to_string())?;
        // SAFETY: `instance` is live, `bytes` outlives the call, and the
        // returned buffer is copied and then given back to the same library.
        let reply = unsafe {
            let buf = (self.call)(self.instance, bytes.as_ptr(), bytes.len());
            let parsed = if buf.ptr.is_null() {
                Err("plugin returned nothing".to_owned())
            } else {
                serde_json::from_slice::<Reply>(std::slice::from_raw_parts(buf.ptr, buf.len))
                    .map_err(|e| format!("bad reply: {e}"))
            };
            (self.free)(buf);
            parsed?
        };
        if let Some(error) = &reply.error {
            return Err(error.clone());
        }
        self.wants_keys = reply.wants_keys;
        Ok(reply)
    }

    /// Send a request; a failing plugin loses focus instead of trapping the user.
    fn request(&mut self, request: &Request) -> Reply {
        self.send(request).unwrap_or_else(|error| {
            warn!(plugin = self.name, %error, "plugin request failed");
            self.wants_keys = false;
            Reply::default()
        })
    }
}

impl Drop for LoadedPlugin {
    fn drop(&mut self) {
        // SAFETY: `instance` came from `create` and is destroyed exactly once,
        // while the library is still loaded.
        unsafe { (self.destroy)(self.instance) }
    }
}

/// Registration strings live as long as the editor; each plugin loads once.
fn keep(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

impl Plugin for LoadedPlugin {
    fn name(&self) -> &'static str {
        self.name
    }

    fn register(&self, api: &mut PluginApi) {
        for (chord, command) in &self.registration.keys {
            api.bind_key(chord.clone(), command.clone());
        }
        for (name, title) in &self.registration.commands {
            api.add_command(keep(name), keep(title));
        }
    }

    fn run_command(&mut self, command: &str, context: &Context) -> Vec<HostAction> {
        let request = Request::RunCommand {
            command: command.to_owned(),
            context: ContextData::from(context),
        };
        self.request(&request).actions
    }

    fn wants_keys(&self) -> bool {
        self.wants_keys
    }

    fn handle_key(&mut self, key: Key, context: &Context) -> Vec<HostAction> {
        let request = Request::HandleKey { key, context: ContextData::from(context) };
        self.request(&request).actions
    }

    fn layout(&mut self, context: &Context) -> Layout {
        let request = Request::Layout { context: ContextData::from(context) };
        self.request(&request).layout.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::BufferInfo;
    use crate::runtime::PluginRuntime;

    #[test]
    fn missing_library_is_an_error() {
        assert!(LoadedPlugin::load("x", Path::new("no-such-library")).is_err());
    }

    /// Point `LB_TEST_PLUGIN` at a built explorer library:
    /// `cargo test -p lb-plugin --features host -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_library_round_trips() {
        let path = std::env::var_os("LB_TEST_PLUGIN").expect("set LB_TEST_PLUGIN");
        let plugin = LoadedPlugin::load("explorer", Path::new(&path)).unwrap();
        let mut runtime = PluginRuntime::new();
        runtime.register(Box::new(plugin));
        assert_eq!(runtime.command_for("ctrl-b"), Some("buffers.show"));

        let buffers = [BufferInfo { name: "a.rs".into(), path: None, dirty: true }];
        let context = Context { root: Path::new("."), buffers: &buffers, active: 0 };
        assert!(runtime.run_command("buffers.show", &context).is_some());
        assert!(runtime.has_focus());
        let panel = runtime.layout(&context).overlay.unwrap();
        assert!(panel.rows[0].text.contains("a.rs"));
        let actions = runtime.handle_key(Key::Enter, &context).unwrap();
        assert_eq!(actions, vec![HostAction::SwitchBuffer(0)]);
        assert!(!runtime.has_focus());
        for _ in 0..1000 {
            runtime.layout(&context);
        }
    }
}
