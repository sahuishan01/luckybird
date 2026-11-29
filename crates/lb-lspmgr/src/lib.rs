//! Language-server manager: registry, PATH detection, managed cache,
//! download + verify, and server spawning.
//!
//! # Lazy-load contract
//!
//! `ServerRegistry::load()` only parses the embedded TOML — no disk I/O.
//! `LspManager::get_or_spawn` is the first function that touches the OS.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod download;
pub mod registry;
pub mod resolve;
pub mod spawn;

pub use download::{download_and_install, DownloadError};
pub use registry::{server_for_language, ServerMeta, ServerRegistry};
pub use resolve::{ResolveResult, Resolver};
pub use spawn::{spawn_from_path, SpawnError};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lb_lsp::{LspClient, ServerEvent};
use tracing::{debug, warn};

/// Notifications from one running server.
pub type ServerEvents = tokio::sync::mpsc::UnboundedReceiver<ServerEvent>;

/// Why no server could be provided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// No server is registered for the language.
    Unsupported,
    /// The named server is not on PATH or in the cache.
    NotInstalled(String),
    /// The named server could not be started.
    Failed(String, String),
}

// ─── LspManager ──────────────────────────────────────────────────────────────

/// Owns all active language server clients.
///
/// One `LspManager` lives for the lifetime of the editor.  It lazily spawns
/// servers when a buffer of a new language is first opened.
pub struct LspManager {
    registry: ServerRegistry,
    resolver: Resolver,
    /// Active servers keyed by server name (not language).
    active: HashMap<String, Arc<LspClient>>,
}

impl LspManager {
    /// Create a new manager.
    ///
    /// * `cache_root`      — `~/.local/share/luckybird/lsp/`
    pub fn new(cache_root: PathBuf) -> Self {
        Self {
            registry: registry::load(),
            resolver: Resolver::new(cache_root),
            active: HashMap::new(),
        }
    }

    /// Return the client for `language`, starting its server in `root` if needed.
    ///
    /// The second value carries the server's events when it was just started.
    pub async fn get_or_spawn(
        &mut self,
        language: &str,
        root: &Path,
    ) -> Result<(Arc<LspClient>, Option<ServerEvents>), StartError> {
        let (server_name, meta) = registry::server_for_language(&self.registry, language)
            .ok_or(StartError::Unsupported)?;
        let server_name = server_name.to_string();

        if let Some(client) = self.active.get(&server_name) {
            return Ok((Arc::clone(client), None));
        }

        let meta = meta.clone();
        let binary = self
            .resolver
            .resolve(&server_name, &meta)
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| StartError::NotInstalled(server_name.clone()))?;

        let mut client = spawn::spawn_server(&binary, &meta, root).await.map_err(|e| {
            warn!(language, error = %e, "failed to start language server");
            StartError::Failed(server_name.clone(), e.to_string())
        })?;
        debug!(language, server = %server_name, "language server ready");
        let events = client.take_events();
        let client = Arc::new(client);
        self.active.insert(server_name, Arc::clone(&client));
        Ok((client, events))
    }

    /// Forget a server that has exited so it can be started again.
    pub fn remove(&mut self, server_name: &str) {
        self.active.remove(server_name);
    }

    /// Return `true` if a server is registered for `language` but not yet found
    /// on the system (installation needed).
    pub fn needs_install(&self, language: &str) -> bool {
        match registry::server_for_language(&self.registry, language) {
            None => false,
            Some((server_name, meta)) => {
                let result = self.resolver.resolve(server_name, meta);
                !result.is_found()
            }
        }
    }

    /// Return the server name registered for `language`, if any.
    pub fn server_name_for(&self, language: &str) -> Option<&str> {
        registry::server_for_language(&self.registry, language)
            .map(|(name, _)| name)
    }

    /// Shut down all active clients gracefully.
    pub async fn shutdown_all(&mut self) {
        for (name, client) in self.active.iter() {
            debug!(server = %name, "shutting down LSP server");
            let _ = client.shutdown().await;
        }
        self.active.clear();
    }

    /// Return the resolver (for install prompts / path queries).
    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }
}
