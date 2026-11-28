//! The C interface between the editor and a plugin library.
//!
//! Rust has no stable ABI, so only C types cross the boundary: a request goes
//! in as JSON bytes and a JSON reply comes back in a [`Buf`] that the plugin
//! allocates and the editor returns to the plugin to free.
//!
//! A library exports:
//!
//! | Symbol | Signature |
//! |---|---|
//! | `lb_plugin_abi_version` | `fn() -> u32` |
//! | `lb_plugin_create` | `fn() -> *mut c_void` |
//! | `lb_plugin_call` | `fn(*mut c_void, *const u8, usize) -> Buf` |
//! | `lb_plugin_free` | `fn(Buf)` |
//! | `lb_plugin_destroy` | `fn(*mut c_void)` |
//!
//! Plugins do not write these by hand; they use [`export_plugin!`](crate::export_plugin).

use serde::{Deserialize, Serialize};

use crate::panel::{ContextData, HostAction, Key, Layout};

/// Bumped whenever the symbols or the JSON messages change incompatibly.
pub const ABI_VERSION: u32 = 1;

/// A byte buffer owned by the plugin that created it.
#[repr(C)]
pub struct Buf {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
}

impl Buf {
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        let mut bytes = std::mem::ManuallyDrop::new(bytes);
        Self { ptr: bytes.as_mut_ptr(), len: bytes.len(), cap: bytes.capacity() }
    }

    /// Take the bytes back.
    ///
    /// # Safety
    /// `self` must come from [`Buf::from_vec`] in this same library and must
    /// not be used again.
    pub unsafe fn into_vec(self) -> Vec<u8> {
        if self.ptr.is_null() {
            return Vec::new();
        }
        // SAFETY: the caller guarantees these are the parts of a `Vec<u8>`.
        unsafe { Vec::from_raw_parts(self.ptr, self.len, self.cap) }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Register,
    RunCommand { command: String, context: ContextData },
    HandleKey { key: Key, context: ContextData },
    Layout { context: ContextData },
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Registration {
    /// `(chord, command)` pairs.
    pub keys: Vec<(String, String)>,
    /// `(name, title)` pairs.
    pub commands: Vec<(String, String)>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Reply {
    pub registration: Option<Registration>,
    pub actions: Vec<HostAction>,
    pub layout: Option<Layout>,
    /// Whether the plugin has keyboard focus after this request.
    pub wants_keys: bool,
    /// Set when the plugin could not handle the request.
    pub error: Option<String>,
}
