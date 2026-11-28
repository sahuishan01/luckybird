//! Editor plugins: in-process ([`PluginRuntime`]) or loaded from a library.
//!
//! A plugin implements [`Plugin`] and registers keys and commands through
//! [`PluginApi`]. Installable plugins are shared libraries: they export the
//! type with [`export_plugin!`] and the editor loads it through [`abi`], a
//! small C interface carrying JSON.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod abi;
pub mod export;
#[cfg(feature = "host")]
pub mod host;
pub mod panel;
pub mod runtime;

pub use panel::{ContextData, BufferInfo, Context, HostAction, Key, Layout, Panel, PanelRow, Tab};
pub use runtime::{Plugin, PluginApi, PluginCommand, PluginRuntime};
