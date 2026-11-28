//! A lazily-read directory tree with a cache, so drawing a frame does no IO.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Directories that are never listed: version control and build output.
const SKIPPED: [&str; 3] = [".git", "target", "node_modules"];
const MAX_SEARCH_FILES: usize = 5000;
const MAX_SEARCH_DEPTH: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

#[derive(Debug, Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

#[derive(Default)]
pub struct Tree {
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<Entry>>,
    /// Every file below the root, collected on the first search.
    files: Option<Vec<PathBuf>>,
}

/// Sorted directory listing: directories first, then by name ignoring case.
fn read_dir(dir: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // `file_type` does not follow symlinks, so link loops are not walked.
            let is_dir = e.file_type().ok()?.is_dir();
            (!(is_dir && SKIPPED.contains(&name.as_str()))).then(|| Entry {
                path: e.path(),
                name,
                is_dir,
            })
        })
        .collect();
    out.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
    out
}

impl Tree {
    /// Forget cached listings so the next read sees changes on disk.
    pub fn refresh(&mut self) {
        self.children.clear();
        self.files = None;
    }

    pub fn expand(&mut self, dir: &Path) {
        self.expanded.insert(dir.to_path_buf());
    }

    pub fn toggle(&mut self, dir: &Path) {
        if !self.expanded.remove(dir) {
            self.expand(dir);
        }
    }

    /// The rows of the tree as currently expanded.
    pub fn visible(&mut self, root: &Path) -> Vec<Node> {
        let mut out = Vec::new();
        self.walk(root, 0, &mut out);
        out
    }

    fn walk(&mut self, dir: &Path, depth: usize, out: &mut Vec<Node>) {
        let entries = self
            .children
            .entry(dir.to_path_buf())
            .or_insert_with(|| read_dir(dir))
            .clone();
        for entry in entries {
            let expanded = entry.is_dir && self.expanded.contains(&entry.path);
            out.push(Node {
                path: entry.path.clone(),
                name: entry.name,
                depth,
                is_dir: entry.is_dir,
                expanded,
            });
            if expanded {
                self.walk(&entry.path, depth + 1, out);
            }
        }
    }

    /// Files anywhere below `root` whose relative path passes `keep`.
    pub fn search(&mut self, root: &Path, keep: impl Fn(&str) -> bool) -> Vec<Node> {
        let files = self.files.get_or_insert_with(|| {
            let mut files = Vec::new();
            let mut pending = vec![(root.to_path_buf(), 0)];
            while let Some((dir, depth)) = pending.pop() {
                for entry in read_dir(&dir) {
                    if !entry.is_dir {
                        files.push(entry.path);
                    } else if depth < MAX_SEARCH_DEPTH {
                        pending.push((entry.path, depth + 1));
                    }
                }
                if files.len() >= MAX_SEARCH_FILES {
                    break;
                }
            }
            files.sort();
            files
        });
        files
            .iter()
            .filter_map(|path| {
                let relative = path.strip_prefix(root).unwrap_or(path);
                let name = relative.to_string_lossy().replace('\\', "/");
                keep(&name).then(|| Node {
                    path: path.clone(),
                    name,
                    depth: 0,
                    is_dir: false,
                    expanded: false,
                })
            })
            .collect()
    }
}
