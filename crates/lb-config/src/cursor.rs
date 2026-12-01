//! Cursor shapes per mode. Set them in `config.toml` under `[cursor]`; choices
//! made in the editor are saved to `cursor.toml`, leaving that file untouched.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::load::{ConfigError, default_config_dir};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorShape {
    #[default]
    Block,
    BlinkingBlock,
    Bar,
    BlinkingBar,
    Underline,
    BlinkingUnderline,
}

impl CursorShape {
    pub const ALL: [CursorShape; 6] = [
        Self::Block,
        Self::BlinkingBlock,
        Self::Bar,
        Self::BlinkingBar,
        Self::Underline,
        Self::BlinkingUnderline,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::BlinkingBlock => "blinking block",
            Self::Bar => "bar",
            Self::BlinkingBar => "blinking bar",
            Self::Underline => "underline",
            Self::BlinkingUnderline => "blinking underline",
        }
    }

    /// The shape after (or before) this one, wrapping around.
    pub fn cycle(self, forward: bool) -> Self {
        let count = Self::ALL.len();
        let here = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        let next = if forward { here + 1 } else { here + count - 1 };
        Self::ALL.get(next % count).copied().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct CursorCfg {
    pub normal: CursorShape,
    pub insert: CursorShape,
    pub visual: CursorShape,
}

pub fn default_cursor_path() -> Option<PathBuf> {
    default_config_dir().map(|d| d.join("cursor.toml"))
}

/// The saved choice, or `None` if nothing was saved.
pub fn load_cursor(path: &Path) -> Result<Option<CursorCfg>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map(Some).map_err(|e| ConfigError::Parse(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ConfigError::Io(e)),
    }
}

pub fn save_cursor(path: &Path, cursor: &CursorCfg) -> Result<(), ConfigError> {
    let text = toml::to_string(cursor).map_err(|e| ConfigError::Parse(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(ConfigError::Io)?;
    }
    let header = "# Written by luckybird's cursor style panel.\n";
    std::fs::write(path, format!("{header}{text}")).map_err(ConfigError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_choice_round_trips() {
        let path = std::env::temp_dir().join(format!("lb-cursor-{}.toml", std::process::id()));
        let cursor = CursorCfg {
            normal: CursorShape::Block,
            insert: CursorShape::BlinkingBar,
            visual: CursorShape::Underline,
        };
        save_cursor(&path, &cursor).unwrap();
        assert_eq!(load_cursor(&path).unwrap(), Some(cursor));
        let _ = std::fs::remove_file(&path);
        assert_eq!(load_cursor(&path).unwrap(), None);
    }

    #[test]
    fn config_file_section_and_cycling() {
        let cfg = crate::Config::from_toml_str("[cursor]\ninsert = \"blinking-bar\"\n").unwrap();
        assert_eq!(cfg.cursor.insert, CursorShape::BlinkingBar);
        assert_eq!(cfg.cursor.normal, CursorShape::Block);
        assert_eq!(CursorShape::Block.cycle(false), CursorShape::BlinkingUnderline);
        assert_eq!(CursorShape::BlinkingUnderline.cycle(true), CursorShape::Block);
    }
}
