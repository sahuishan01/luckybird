//! The background task that talks to language servers, so a slow or starting
//! server never blocks the editor. The editor sends [`Request`]s and receives
//! [`Event`]s.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lb_core::Buffer;
use lb_lsp::uri::{path_key, path_to_uri, uri_to_path};
use lb_lsp::{LspClient, ServerEvent};
use lb_lspmgr::{LspManager, StartError};
use lsp_types::{
    CompletionResponse, CompletionTextEdit, Diagnostic, GotoDefinitionResponse, HoverContents,
    InlayHint, InlayHintLabel, MarkedString, Position, Range, Uri,
};
use tokio::sync::{mpsc, oneshot};

const MAX_COMPLETIONS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Hover,
    Definition,
    Completion,
}

#[derive(Debug)]
pub enum Request {
    Open { path: PathBuf, language: String, version: i32, text: String },
    Change { path: PathBuf, version: i32, text: String },
    Save { path: PathBuf },
    /// Inline hints for the whole document, which ends at `end`.
    Hints { path: PathBuf, version: i32, end: Position },
    Close { path: PathBuf },
    /// `tag` is echoed in the answer so stale answers can be dropped.
    Ask { query: Query, path: PathBuf, position: Position, tag: u64 },
    Shutdown(oneshot::Sender<()>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub detail: String,
    pub insert: String,
    /// Where the server wants the replacement to start, if it says.
    pub start: Option<Position>,
}

#[derive(Debug)]
pub enum Event {
    Status(String),
    /// All current problems of the file at `path`; `key` is its `path_key`.
    Diagnostics { key: String, path: PathBuf, items: Vec<Diagnostic> },
    Hover { tag: u64, text: Option<String> },
    Definition { tag: u64, target: Option<(PathBuf, Position)> },
    Completion { tag: u64, items: Vec<Completion> },
    /// Inline hints for the version of the file they were asked for.
    Hints { key: String, version: i32, hints: Vec<(Position, String)> },
    HintsStale,
}

/// Start the task. Dropping every sender ends it and kills the servers.
pub fn start(cache_dir: PathBuf) -> (mpsc::UnboundedSender<Request>, mpsc::UnboundedReceiver<Event>) {
    let (request_tx, request_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (server_tx, server_rx) = mpsc::unbounded_channel();
    let worker = Worker {
        manager: LspManager::new(cache_dir),
        documents: HashMap::new(),
        reported: HashSet::new(),
        events: event_tx,
        server_tx,
    };
    tokio::spawn(worker.run(request_rx, server_rx));
    (request_tx, event_rx)
}

struct Document {
    uri: Uri,
    server: String,
    client: Arc<LspClient>,
}

struct Worker {
    manager: LspManager,
    /// Open documents by [`path_key`].
    documents: HashMap<String, Document>,
    /// Problems already shown, so each is reported once.
    reported: HashSet<String>,
    events: mpsc::UnboundedSender<Event>,
    server_tx: mpsc::UnboundedSender<(String, ServerEvent)>,
}

impl Worker {
    async fn run(
        mut self,
        mut requests: mpsc::UnboundedReceiver<Request>,
        mut servers: mpsc::UnboundedReceiver<(String, ServerEvent)>,
    ) {
        loop {
            tokio::select! {
                request = requests.recv() => match request {
                    Some(Request::Shutdown(done)) => {
                        self.documents.clear();
                        self.manager.shutdown_all().await;
                        let _ = done.send(());
                        break;
                    }
                    Some(request) => self.handle(request).await,
                    None => break,
                },
                Some((server, event)) = servers.recv() => self.server_event(server, event),
            }
        }
    }

    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn report_once(&mut self, message: String) {
        if self.reported.insert(message.clone()) {
            self.send(Event::Status(message));
        }
    }

    async fn handle(&mut self, request: Request) {
        match request {
            Request::Open { path, language, version, text } => {
                self.open(&path, &language, version, text).await;
            }
            Request::Change { path, version, text } => {
                if let Some(doc) = self.documents.get(&path_key(&path)) {
                    let _ = doc.client.did_change(doc.uri.clone(), version, text);
                }
            }
            Request::Save { path } => {
                if let Some(doc) = self.documents.get(&path_key(&path)) {
                    let _ = doc.client.did_save(doc.uri.clone());
                }
            }
            Request::Close { path } => {
                let key = path_key(&path);
                if let Some(doc) = self.documents.remove(&key) {
                    let _ = doc.client.did_close(doc.uri);
                    self.send(Event::Diagnostics { key, path: PathBuf::new(), items: Vec::new() });
                }
            }
            Request::Ask { query, path, position, tag } => self.ask(query, &path, position, tag),
            Request::Hints { path, version, end } => self.hints(&path, version, end),
            Request::Shutdown(_) => {}
        }
    }

    async fn open(&mut self, path: &Path, language: &str, version: i32, text: String) {
        let Some(server) = self.manager.server_name_for(language).map(str::to_owned) else {
            return;
        };
        let root = project_root(path, language);
        let (client, events) = match self.manager.get_or_spawn(language, &root).await {
            Ok(started) => started,
            Err(StartError::Unsupported) => return,
            Err(StartError::NotInstalled(name)) => {
                self.report_once(format!(
                    "{name} is not installed - menu: Install language server..."
                ));
                return;
            }
            Err(StartError::Failed(name, why)) => {
                self.report_once(format!("{name} did not start: {why}"));
                return;
            }
        };
        if let Some(mut events) = events {
            let forward = self.server_tx.clone();
            let name = server.clone();
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    if forward.send((name.clone(), event)).is_err() {
                        break;
                    }
                }
            });
            self.send(Event::Status(format!("{server} started")));
        }
        let Some(uri) = path_to_uri(path) else {
            return;
        };
        if client.did_open(uri.clone(), language_id(language).to_owned(), version, text).is_ok() {
            self.documents.insert(path_key(path), Document { uri, server, client });
        }
    }

    fn server_event(&mut self, server: String, event: ServerEvent) {
        match event {
            ServerEvent::RefreshHints => self.send(Event::HintsStale),
            ServerEvent::Diagnostics(params) => {
                if let Some(path) = uri_to_path(&params.uri) {
                    let key = path_key(&path);
                    self.send(Event::Diagnostics { key, path, items: params.diagnostics });
                }
            }
            ServerEvent::Exited => {
                self.manager.remove(&server);
                let gone: Vec<String> = self
                    .documents
                    .iter()
                    .filter(|(_, d)| d.server == server)
                    .map(|(k, _)| k.clone())
                    .collect();
                for key in gone {
                    self.documents.remove(&key);
                    self.send(Event::Diagnostics { key, path: PathBuf::new(), items: Vec::new() });
                }
                self.send(Event::Status(format!("{server} stopped - press F5 to restart it")));
            }
        }
    }

    fn hints(&self, path: &Path, version: i32, end: Position) {
        let key = path_key(path);
        let Some(doc) = self.documents.get(&key) else {
            return;
        };
        let (client, uri, events) = (Arc::clone(&doc.client), doc.uri.clone(), self.events.clone());
        tokio::spawn(async move {
            let range = Range { start: Position { line: 0, character: 0 }, end };
            // Failures are expected (no support, or the text changed meanwhile)
            // and only mean there are no new hints to show.
            if let Ok(hints) = client.inlay_hints(uri, range).await {
                let hints = hints.into_iter().map(|h| (h.position, hint_label(&h))).collect();
                let _ = events.send(Event::Hints { key, version, hints });
            }
        });
    }

    fn ask(&mut self, query: Query, path: &Path, position: Position, tag: u64) {
        let Some(doc) = self.documents.get(&path_key(path)) else {
            self.send(Event::Status("No language server is running for this file".to_owned()));
            return;
        };
        let (client, uri, events) = (Arc::clone(&doc.client), doc.uri.clone(), self.events.clone());
        // Answered on its own task: typing must keep flowing to the server.
        tokio::spawn(async move {
            let answer = match query {
                Query::Hover => client.hover(uri, position).await.map(|h| Event::Hover {
                    tag,
                    text: h.map(|h| hover_text(h.contents)).filter(|t| !t.is_empty()),
                }),
                Query::Definition => {
                    client.goto_definition(uri, position).await.map(|d| Event::Definition {
                        tag,
                        target: d.and_then(first_location),
                    })
                }
                Query::Completion => client
                    .completion(uri, position)
                    .await
                    .map(|c| Event::Completion { tag, items: completions(c) }),
            };
            let event = match answer {
                Ok(event) => event,
                // Typing makes the server cancel older requests; that is not news.
                Err(_) if matches!(query, Query::Completion) => return,
                Err(e) => Event::Status(e.to_string()),
            };
            let _ = events.send(event);
        });
    }
}

/// The language identifier the protocol uses.
fn language_id(language: &str) -> &str {
    match language {
        "tsx" => "typescriptreact",
        "jsx" => "javascriptreact",
        "bash" => "shellscript",
        other => other,
    }
}

/// The directory to hand a server as its workspace: for Rust the outermost
/// `Cargo.toml` (the workspace), otherwise the nearest project marker.
pub fn project_root(file: &Path, language: &str) -> PathBuf {
    let file = lb_lsp::uri::absolute(file);
    let directory = file.parent().unwrap_or(&file).to_path_buf();
    if language == "rust" {
        if let Some(root) = directory.ancestors().filter(|d| d.join("Cargo.toml").exists()).last() {
            return root.to_path_buf();
        }
    }
    const MARKERS: [&str; 7] =
        ["Cargo.toml", "pyproject.toml", "setup.py", "package.json", "tsconfig.json", "go.mod", ".git"];
    directory
        .ancestors()
        .find(|d| MARKERS.iter().any(|m| d.join(m).exists()))
        .map_or_else(|| directory.clone(), Path::to_path_buf)
}

/// Protocol position (line, UTF-16 column) of a byte offset.
pub fn position_at(buffer: &Buffer, byte: usize) -> Position {
    let line = buffer.byte_to_line(byte).unwrap_or(0);
    let start = buffer.line_to_byte(line).unwrap_or(0);
    let text = buffer.line(line).map(|l| l.to_string()).unwrap_or_default();
    let prefix = text.get(..byte.saturating_sub(start)).unwrap_or(&text);
    Position { line: line as u32, character: prefix.encode_utf16().count() as u32 }
}

/// Byte offset of a protocol position, clamped to the buffer.
pub fn byte_at(buffer: &Buffer, position: Position) -> usize {
    let line = position.line as usize;
    let Some(start) = buffer.line_to_byte(line).filter(|_| line < buffer.len_lines()) else {
        return buffer.len_bytes();
    };
    let text = buffer.line(line).map(|l| l.to_string()).unwrap_or_default();
    let mut units = 0;
    let mut bytes = 0;
    for ch in text.trim_end_matches(['\n', '\r']).chars() {
        if units >= position.character as usize {
            break;
        }
        units += ch.len_utf16();
        bytes += ch.len_utf8();
    }
    start + bytes
}

/// Longest hint drawn; longer ones (deeply generic types) are cut.
const MAX_HINT_CHARS: usize = 40;

fn hint_label(hint: &InlayHint) -> String {
    let mut label = match &hint.label {
        InlayHintLabel::String(s) => s.clone(),
        InlayHintLabel::LabelParts(parts) => parts.iter().map(|p| p.value.as_str()).collect(),
    };
    if label.chars().count() > MAX_HINT_CHARS {
        label = label.chars().take(MAX_HINT_CHARS - 1).collect::<String>() + "\u{2026}";
    }
    if hint.padding_left == Some(true) {
        label.insert(0, ' ');
    }
    if hint.padding_right == Some(true) {
        label.push(' ');
    }
    label
}

fn hover_text(contents: HoverContents) -> String {
    let marked = |m: MarkedString| match m {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(l) => l.value,
    };
    let text = match contents {
        HoverContents::Scalar(m) => marked(m),
        HoverContents::Array(list) => list.into_iter().map(marked).collect::<Vec<_>>().join("\n\n"),
        HoverContents::Markup(m) => m.value,
    };
    text.lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn first_location(response: GotoDefinitionResponse) -> Option<(PathBuf, Position)> {
    let (uri, range) = match response {
        GotoDefinitionResponse::Scalar(l) => (l.uri, l.range),
        GotoDefinitionResponse::Array(list) => list.into_iter().next().map(|l| (l.uri, l.range))?,
        GotoDefinitionResponse::Link(list) => list
            .into_iter()
            .next()
            .map(|l| (l.target_uri, l.target_selection_range))?,
    };
    Some((uri_to_path(&uri)?, range.start))
}

fn completions(response: Option<CompletionResponse>) -> Vec<Completion> {
    let mut items = match response {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };
    items.sort_by(|a, b| {
        let key = |i: &lsp_types::CompletionItem| i.sort_text.clone().unwrap_or_else(|| i.label.clone());
        key(a).cmp(&key(b))
    });
    items
        .into_iter()
        .take(MAX_COMPLETIONS)
        .map(|item| {
            let (insert, start) = match item.text_edit {
                Some(CompletionTextEdit::Edit(e)) => (e.new_text, Some(e.range.start)),
                Some(CompletionTextEdit::InsertAndReplace(e)) => (e.new_text, Some(e.insert.start)),
                None => (item.insert_text.unwrap_or_else(|| item.label.clone()), None),
            };
            Completion { detail: item.detail.unwrap_or_default(), label: item.label, insert, start }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16_units() {
        // `é` is 2 bytes / 1 unit, the emoji 4 bytes / 2 units.
        let buffer = Buffer::from_str("ab\né😀x\n");
        let x = 3 + 2 + 4;
        assert_eq!(position_at(&buffer, x), Position { line: 1, character: 3 });
        assert_eq!(byte_at(&buffer, Position { line: 1, character: 3 }), x);
    }

    #[test]
    fn end_of_buffer_has_a_valid_position() {
        for (text, line, character) in [("ab\ncd\n", 2, 0), ("ab\ncd", 1, 2), ("", 0, 0)] {
            let buffer = Buffer::from_str(text);
            assert_eq!(position_at(&buffer, buffer.len_bytes()), Position { line, character }, "{text:?}");
        }
    }

    #[test]
    fn positions_past_the_end_are_clamped() {
        let buffer = Buffer::from_str("ab\ncd");
        assert_eq!(byte_at(&buffer, Position { line: 0, character: 99 }), 2);
        assert_eq!(byte_at(&buffer, Position { line: 9, character: 0 }), 5);
    }

    #[test]
    fn rust_root_is_the_outermost_manifest() {
        let root = std::env::temp_dir().join(format!("lb-root-{}", std::process::id()));
        let member = root.join("crates/a/src");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        std::fs::write(root.join("crates/a/Cargo.toml"), "").unwrap();
        let file = member.join("lib.rs");
        assert_eq!(project_root(&file, "rust"), lb_lsp::uri::absolute(&root));
        assert_eq!(project_root(&file, "python"), lb_lsp::uri::absolute(&root.join("crates/a")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Opens `source` in a real server and checks diagnostics, hover,
    /// definition and completion.
    async fn exercise(file: &Path, language: &str, source: &str, use_at: Position) {
        let (requests, mut events) = start(std::env::temp_dir().join("lb-lsp-cache"));
        let path = file.to_path_buf();
        requests
            .send(Request::Open { path: path.clone(), language: language.into(), version: 1, text: source.into() })
            .unwrap();
        requests.send(Request::Save { path: path.clone() }).unwrap();

        let deadline = std::time::Duration::from_secs(120);
        tokio::time::timeout(deadline, async {
            loop {
                match events.recv().await.expect("worker alive") {
                    Event::Diagnostics { key, items, .. } if !items.is_empty() => {
                        assert_eq!(key, path_key(&path));
                        println!("diagnostic: {}", items[0].message);
                        break;
                    }
                    Event::Status(s) => println!("status: {s}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("diagnostics arrive");

        if language == "rust" {
            tokio::time::timeout(deadline, async {
                // A server that is still indexing answers empty, so ask again.
                loop {
                    let buffer = Buffer::from_str(source);
                    let end = position_at(&buffer, buffer.len_bytes());
                    requests.send(Request::Hints { path: path.clone(), version: 1, end }).unwrap();
                    while let Some(event) = events.recv().await {
                        if let Event::Hints { hints, .. } = event {
                            println!("hints: {hints:?}");
                            if hints.iter().any(|(at, label)| at.line == 3 && label.contains("u32")) {
                                return;
                            }
                            break;
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
            })
            .await
            .expect("type hint arrives");
        }

        let mut wanted = vec![Query::Hover, Query::Definition, Query::Completion];
        let mut tag = 0;
        tokio::time::timeout(deadline, async {
            // A server that is still indexing answers empty, so ask again.
            while let Some(&query) = wanted.first() {
                tag += 1;
                requests.send(Request::Ask { query, path: path.clone(), position: use_at, tag }).unwrap();
                loop {
                    let done = match events.recv().await.expect("worker alive") {
                        Event::Hover { tag: t, text } if t == tag => {
                            println!("hover: {text:?}");
                            text.is_some_and(|t| t.contains("greet"))
                        }
                        Event::Definition { tag: t, target } if t == tag => {
                            println!("definition: {target:?}");
                            target.is_some_and(|(p, at)| path_key(&p) == path_key(&path) && at.line == 0)
                        }
                        Event::Completion { tag: t, items } if t == tag => {
                            println!("completions: {}", items.len());
                            items.iter().any(|i| i.label.starts_with("greet"))
                        }
                        Event::Status(s) => {
                            println!("status: {s}");
                            false
                        }
                        _ => continue,
                    };
                    if done {
                        wanted.remove(0);
                    } else {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                    break;
                }
            }
        })
        .await
        .expect("all queries answered");

        let (done_tx, done_rx) = oneshot::channel();
        requests.send(Request::Shutdown(done_tx)).unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), done_rx).await;
    }

    /// Needs `rust-analyzer`: `cargo test -p lb-app -- --ignored real_server`.
    #[tokio::test(flavor = "current_thread")]
    #[ignore]
    async fn real_server_rust() {
        let root = std::env::temp_dir().join("lb lsp rust test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        let source = "fn greet() -> u32 { 1 }\nfn main() {\n    let x: String = greet();\n    let y = greet();\n}\n";
        let file = root.join("src/main.rs");
        std::fs::write(&file, source).unwrap();
        // Inside `greet` on line 2.
        exercise(&file, "rust", source, Position { line: 2, character: 22 }).await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Needs `pyright-langserver`.
    #[tokio::test(flavor = "current_thread")]
    #[ignore]
    async fn real_server_python() {
        let root = std::env::temp_dir().join("lb lsp python test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = "def greet() -> int:\n    return 1\n\nx: str = greet()\n";
        let file = root.join("main.py");
        std::fs::write(&file, source).unwrap();
        exercise(&file, "python", source, Position { line: 3, character: 12 }).await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
