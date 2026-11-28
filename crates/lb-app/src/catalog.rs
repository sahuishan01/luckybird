//! The plugins the editor knows how to install, each pinned to a version and a
//! SHA-256. Only a file matching its checksum is ever loaded.

use std::path::{Path, PathBuf};

use lb_plugin::host::LoadedPlugin;
use sha2::{Digest, Sha256};

pub struct Artifact {
    /// `std::env::consts::OS` and `ARCH` of the platform it was built for.
    pub os: &'static str,
    pub arch: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

pub struct CatalogEntry {
    pub name: &'static str,
    pub version: &'static str,
    pub artifacts: &'static [Artifact],
}

pub const CATALOG: &[CatalogEntry] = &[CatalogEntry {
    name: "explorer",
    version: "0.1.0",
    artifacts: &[],
}];

impl CatalogEntry {
    /// The download for the platform the editor is running on.
    pub fn artifact(&self) -> Option<&'static Artifact> {
        self.artifacts
            .iter()
            .find(|a| a.os == std::env::consts::OS && a.arch == std::env::consts::ARCH)
    }

    /// Where this version is installed below `plugin_dir`.
    pub fn library_path(&self, plugin_dir: &Path) -> PathBuf {
        let file = format!("{}-{}{}", self.name, self.version, std::env::consts::DLL_SUFFIX);
        plugin_dir.join(self.name).join(file)
    }

    /// Verify and load the installed library. `Ok(None)` when not installed.
    pub fn load(&self, plugin_dir: &Path) -> Result<Option<LoadedPlugin>, String> {
        let path = self.library_path(plugin_dir);
        let Some(artifact) = self.artifact().filter(|_| path.exists()) else {
            return Ok(None);
        };
        verify(&path, artifact.sha256)?;
        LoadedPlugin::load(self.name, &path).map(Some)
    }
}

pub fn find(name: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.name == name)
}

/// Check that the file at `path` has the expected SHA-256.
pub fn verify(path: &Path, expected: &str) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err("checksum mismatch: the plugin file is not the published one".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_pinned_https_downloads() {
        for entry in CATALOG {
            for a in entry.artifacts {
                assert!(a.url.starts_with("https://"), "{}", a.url);
                assert!(a.url.contains(entry.version), "{}", a.url);
                assert_eq!(a.sha256.len(), 64, "{}", a.url);
                assert!(a.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            }
        }
    }

    #[test]
    fn verify_rejects_a_modified_file() {
        let path = std::env::temp_dir().join(format!("lb-verify-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify(&path, abc).is_ok());
        std::fs::write(&path, b"abd").unwrap();
        assert!(verify(&path, abc).is_err());
        let _ = std::fs::remove_file(&path);
    }

    /// Needs network and `curl`: downloads every published plugin for this
    /// platform, verifies it, loads it and opens its panel.
    #[test]
    #[ignore]
    fn published_plugins_install_and_load() {
        use lb_plugin::{BufferInfo, Context, Key, PluginRuntime};

        let root = std::env::temp_dir().join("lb-plugin-install-test");
        let _ = std::fs::remove_dir_all(&root);
        for entry in CATALOG {
            assert!(entry.artifact().is_some(), "no build of {} for this platform", entry.name);
            crate::installer::download_plugin(entry, &root).unwrap();
            let plugin = entry.load(&root).unwrap().expect("installed");

            let mut runtime = PluginRuntime::new();
            runtime.register(Box::new(plugin));
            assert!(!runtime.commands().is_empty());
            let command = runtime.command_for("ctrl-b").expect("ctrl-b is bound").to_owned();
            let buffers = [BufferInfo { name: "a.rs".into(), path: None, dirty: false }];
            let context = Context { root: &root, buffers: &buffers, active: 0 };
            runtime.run_command(&command, &context).expect("command runs");
            assert!(runtime.has_focus());
            assert!(runtime.layout(&context).overlay.is_some());
            runtime.handle_key(Key::Escape, &context);
            assert!(!runtime.has_focus());
        }
    }
}
