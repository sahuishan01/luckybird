//! The user's shortcut changes, kept in `keys.toml` apart from the
//! hand-written `config.toml` so saving them never rewrites that file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::load::{ConfigError, default_config_dir};

#[derive(Default, Serialize, Deserialize)]
struct File {
    /// Binding (`ctrl-s`, `normal:u`) to command; empty means unbound.
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

pub fn default_keys_path() -> Option<PathBuf> {
    default_config_dir().map(|d| d.join("keys.toml"))
}

/// Read the saved changes; a missing file means there are none.
pub fn load_keys(path: &Path) -> Result<BTreeMap<String, String>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str::<File>(&text)
            .map(|f| f.keys)
            .map_err(|e| ConfigError::Parse(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(ConfigError::Io(e)),
    }
}

pub fn save_keys(path: &Path, keys: &BTreeMap<String, String>) -> Result<(), ConfigError> {
    let text = toml::to_string(&File { keys: keys.clone() })
        .map_err(|e| ConfigError::Parse(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(ConfigError::Io)?;
    }
    let header = "# Written by luckybird's shortcut panel.\n";
    std::fs::write(path, format!("{header}{text}")).map_err(ConfigError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_including_unbound_and_odd_chords() {
        let path = std::env::temp_dir().join(format!("lb-keys-{}.toml", std::process::id()));
        let keys: BTreeMap<String, String> = [("ctrl-s", ""), ("normal:$", "save"), ("alt-\"", "undo")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        save_keys(&path, &keys).unwrap();
        assert_eq!(load_keys(&path).unwrap(), keys);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_empty() {
        assert!(load_keys(Path::new("no-such-keys.toml")).unwrap().is_empty());
    }
}
