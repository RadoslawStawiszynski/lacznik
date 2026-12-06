//! Query history: newline-delimited JSON, newest last, capped.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

pub const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub when: String,
    pub profile: String,
    pub sql: String,
    pub ok: bool,
    pub millis: u128,
    #[serde(default)]
    pub rows: Option<usize>,
}

pub fn load(path: &Path) -> Vec<HistoryEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Append an entry; rewrites the file (trimmed to the cap) when it grows too long.
pub fn append(path: &Path, entry: &HistoryEntry) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{}", serde_json::to_string(entry)?)?;
    drop(f);
    let all = load(path);
    if all.len() > MAX_ENTRIES + 100 {
        rewrite(path, &all[all.len() - MAX_ENTRIES..])?;
    }
    Ok(())
}

pub fn clear(path: &Path) -> anyhow::Result<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn rewrite(path: &Path, entries: &[HistoryEntry]) -> anyhow::Result<()> {
    let mut s = String::new();
    for e in entries {
        s.push_str(&serde_json::to_string(e)?);
        s.push('\n');
    }
    std::fs::write(path, s)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(n: usize) -> HistoryEntry {
        HistoryEntry {
            when: "2026-01-01T00:00:00".into(),
            profile: "p".into(),
            sql: format!("SELECT {n}"),
            ok: true,
            millis: 1,
            rows: Some(1),
        }
    }

    #[test]
    fn append_load_clear_and_cap() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h.jsonl");
        assert!(load(&p).is_empty());
        for n in 0..(MAX_ENTRIES + 150) {
            append(&p, &e(n)).unwrap();
        }
        let all = load(&p);
        assert!(all.len() >= MAX_ENTRIES && all.len() <= MAX_ENTRIES + 100);
        assert_eq!(all.last().unwrap().sql, format!("SELECT {}", MAX_ENTRIES + 149));
        clear(&p).unwrap();
        assert!(load(&p).is_empty());
    }
}
