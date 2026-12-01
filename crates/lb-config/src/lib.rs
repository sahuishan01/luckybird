#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod diff;
pub mod keymap;
pub mod load;
pub mod cursor;
pub mod overrides;
pub mod schema;

pub use cursor::{default_cursor_path, load_cursor, save_cursor, CursorCfg, CursorShape};
pub use diff::ConfigDelta;
pub use keymap::{parse_chord, Key, KeyChord, KeyParseError, Modifiers};
pub use load::{default_config_path, ConfigError};
pub use overrides::{default_keys_path, load_keys, save_keys};
pub use schema::{
    AutoInstall, Config, EditorCfg, KeyMap, LangOverride, LineNumbers, LspCfg, PluginCfg,
    ThemeCfg,
};
