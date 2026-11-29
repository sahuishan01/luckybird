//! Conversion between file paths and `file://` URIs.

use std::path::{Component, Path, PathBuf, Prefix};

use lsp_types::Uri;

/// The absolute form of `path` without Windows' `\\?\` verbatim prefix, which
/// language servers do not understand. Works for files that do not exist yet.
pub fn absolute(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut parts = full.components();
    match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(letter) => {
                let mut out = PathBuf::from(format!("{}:", char::from(letter)));
                out.push(parts.as_path());
                out
            }
            _ => full,
        },
        _ => full,
    }
}

/// A key under which two spellings of one file compare equal.
pub fn path_key(path: &Path) -> String {
    let text = absolute(path).to_string_lossy().replace('\\', "/");
    if cfg!(windows) { text.to_lowercase() } else { text }
}

pub fn path_to_uri(path: &Path) -> Option<Uri> {
    let text = absolute(path).to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.parse().ok()
}

pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(rest.len());
    let mut input = rest.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let hex = [input.next()?, input.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    let text = String::from_utf8(bytes).ok()?;
    // `/C:/dir` is the Windows path `C:/dir`.
    let drive = text.as_bytes().get(2) == Some(&b':');
    let text = if cfg!(windows) && drive { text.strip_prefix('/').unwrap_or(&text) } else { &text };
    Some(PathBuf::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_spaces_and_non_ascii() {
        let path = std::env::temp_dir().join("a dir").join("né#.rs");
        let uri = path_to_uri(&path).unwrap();
        assert!(uri.as_str().starts_with("file:///"), "{}", uri.as_str());
        assert!(!uri.as_str().contains(' ') && !uri.as_str().contains('?'));
        assert_eq!(path_key(&uri_to_path(&uri).unwrap()), path_key(&path));
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_prefix_and_encoded_drive_colon() {
        assert_eq!(absolute(Path::new(r"\\?\C:\x\y.rs")), PathBuf::from(r"C:\x\y.rs"));
        let uri: Uri = "file:///c%3A/x/y.rs".parse().unwrap();
        assert_eq!(path_key(&uri_to_path(&uri).unwrap()), path_key(Path::new(r"C:\x\y.rs")));
    }
}
