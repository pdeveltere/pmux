//! Small helpers shared across modules.
use std::collections::HashSet;
use std::hash::Hash;
use std::path::Path;

/// Insert `key` if absent, remove it if present.
pub fn toggle<T: Eq + Hash>(set: &mut HashSet<T>, key: T) {
    if !set.remove(&key) {
        set.insert(key);
    }
}

/// A path's last component ("/" for the root).
pub fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
}

/// Quote `s` for a POSIX shell, leaving plain words as they are.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./+@%:".contains(&b)) {
        return s.into();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `v` as JSON, for pmux's own types and `serde_json::Value`. Those serialize except for a
/// `PathBuf` that isn't UTF-8, which macOS file systems (APFS, HFS+) don't allow; elsewhere such
/// a path panics here, as it would need the wire format to carry raw bytes.
pub fn json<T: serde::Serialize + ?Sized>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).expect("pmux types serialize to JSON")
}

/// [`json`] as a `String`.
pub fn json_str<T: serde::Serialize + ?Sized>(v: &T) -> String {
    serde_json::to_string(v).expect("pmux types serialize to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(shell_quote("src/main.rs"), "src/main.rs");
        assert_eq!(shell_quote("it's here"), "'it'\\''s here'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(file_name(Path::new("/")), "/");
        let mut s = HashSet::new();
        toggle(&mut s, 1);
        assert!(s.contains(&1));
        toggle(&mut s, 1);
        assert!(s.is_empty());
    }
}
