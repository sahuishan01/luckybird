//! The plugin side of the C interface.

use crate::abi::{Buf, Registration, Reply, Request};
use crate::runtime::{Plugin, PluginApi};

/// Handle one request. Used by the code [`export_plugin!`](crate::export_plugin)
/// generates.
pub fn dispatch(plugin: &mut dyn Plugin, request: &[u8]) -> Reply {
    let request: Request = match serde_json::from_slice(request) {
        Ok(request) => request,
        Err(e) => return Reply { error: Some(format!("bad request: {e}")), ..Reply::default() },
    };
    let mut reply = Reply::default();
    match request {
        Request::Register => {
            let mut api = PluginApi::default();
            plugin.register(&mut api);
            reply.registration = Some(Registration {
                keys: api.key_bindings(),
                commands: api
                    .commands()
                    .iter()
                    .map(|c| (c.name.to_owned(), c.title.to_owned()))
                    .collect(),
            });
        }
        Request::RunCommand { command, context } => {
            reply.actions = plugin.run_command(&command, &context.borrow());
        }
        Request::HandleKey { key, context } => {
            reply.actions = plugin.handle_key(key, &context.borrow());
        }
        Request::Layout { context } => reply.layout = Some(plugin.layout(&context.borrow())),
    }
    reply.wants_keys = plugin.wants_keys();
    reply
}

/// Serialise a reply into a buffer for the editor.
pub fn encode(reply: &Reply) -> Buf {
    Buf::from_vec(serde_json::to_vec(reply).unwrap_or_default())
}

/// Export `$plugin` (a type with a `new()` constructor that implements
/// [`Plugin`](crate::Plugin)) as a loadable plugin library.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn lb_plugin_abi_version() -> u32 {
            $crate::abi::ABI_VERSION
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn lb_plugin_create() -> *mut ::std::ffi::c_void {
            ::std::panic::catch_unwind(|| ::std::boxed::Box::into_raw(::std::boxed::Box::new(<$plugin>::new())).cast())
                .unwrap_or(::std::ptr::null_mut())
        }

        /// # Safety
        /// `instance` comes from `lb_plugin_create` and `request` points to `len` bytes.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn lb_plugin_call(
            instance: *mut ::std::ffi::c_void,
            request: *const u8,
            len: usize,
        ) -> $crate::abi::Buf {
            // A panic must not unwind into the editor.
            let reply = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {
                // SAFETY: guaranteed by this function's contract.
                let (plugin, bytes) = unsafe {
                    (&mut *instance.cast::<$plugin>(), ::std::slice::from_raw_parts(request, len))
                };
                $crate::export::dispatch(plugin, bytes)
            }))
            .unwrap_or_else(|_| $crate::abi::Reply {
                error: Some("plugin panicked".into()),
                ..::std::default::Default::default()
            });
            $crate::export::encode(&reply)
        }

        /// # Safety
        /// `buf` was returned by `lb_plugin_call` and is not used again.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn lb_plugin_free(buf: $crate::abi::Buf) {
            // SAFETY: guaranteed by this function's contract.
            drop(unsafe { buf.into_vec() });
        }

        /// # Safety
        /// `instance` comes from `lb_plugin_create` and is not used again.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn lb_plugin_destroy(instance: *mut ::std::ffi::c_void) {
            if !instance.is_null() {
                // SAFETY: guaranteed by this function's contract.
                drop(unsafe { ::std::boxed::Box::from_raw(instance.cast::<$plugin>()) });
            }
        }
    };
}
