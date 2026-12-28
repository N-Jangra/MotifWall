//! Earlier copies of a settings file, so that a bad change can be undone.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Changes close together share one copy, taken before the first of them, so
/// that dragging a slider does not push every older copy out.
pub const GAP: Duration = Duration::from_secs(300);
const KEEP: usize = 5;

pub struct Backup {
    pub name: String,
    pub path: PathBuf,
    /// Seconds since 1970.
    pub taken: u64,
}

fn folder(file: &Path) -> PathBuf {
    file.with_file_name("backups")
}

/// Milliseconds since 1970, which also name the copy.
fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

/// The copies of `file`, newest first.
pub fn list(file: &Path) -> Vec<Backup> {
    let mut all: Vec<(u128, Backup)> = std::fs::read_dir(folder(file))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let millis: u128 = name.strip_suffix(".bak")?.parse().ok()?;
            let taken = (millis / 1000) as u64;
            Some((millis, Backup { name, path: entry.path(), taken }))
        })
        .collect();
    all.sort_by_key(|(millis, _)| std::cmp::Reverse(*millis));
    all.into_iter().map(|(_, backup)| backup).collect()
}

/// Copies `file` as it is now, unless the newest copy is the same or younger
/// than `gap`. True if a copy was made.
pub fn save(file: &Path, gap: Duration) -> std::io::Result<bool> {
    let Ok(contents) = std::fs::read(file) else { return Ok(false) };
    keep(file, &contents, gap)
}

/// The same for `contents`, which `file` held before it was changed.
pub fn keep(file: &Path, contents: &[u8], gap: Duration) -> std::io::Result<bool> {
    let copies = list(file);
    let now = now();
    if let Some(newest) = copies.first() {
        let age = now.saturating_sub(u128::from(newest.taken) * 1000);
        if (!gap.is_zero() && age < gap.as_millis()) || std::fs::read(&newest.path).is_ok_and(|c| c == contents) {
            return Ok(false);
        }
    }
    let folder = folder(file);
    std::fs::create_dir_all(&folder)?;
    // Never over an earlier copy made in the same millisecond.
    let mut millis = now;
    while folder.join(format!("{millis}.bak")).exists() {
        millis += 1;
    }
    std::fs::write(folder.join(format!("{millis}.bak")), contents)?;
    for old in list(file).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(old.path);
    }
    Ok(true)
}

/// Puts the copy called `name` back, after copying what it replaces.
pub fn restore(file: &Path, name: &str) -> std::io::Result<()> {
    let wanted = list(file)
        .into_iter()
        .find(|b| b.name == name)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "there is no such backup"))?;
    // Read first: the copy made below may push this one out.
    let contents = std::fs::read(wanted.path)?;
    save(file, Duration::ZERO)?;
    crate::config::write_atomic(file, &contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_spaced_limited_and_restorable() {
        let dir = std::env::temp_dir().join(format!("motif-backup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config");
        assert!(!save(&file, GAP).unwrap(), "nothing to copy yet");
        std::fs::write(&file, "good").unwrap();
        assert!(save(&file, GAP).unwrap());
        std::fs::write(&file, "bad").unwrap();
        assert!(!save(&file, GAP).unwrap(), "too soon after the last");
        restore(&file, &list(&file)[0].name).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "good");
        assert_eq!(std::fs::read_to_string(&list(&file)[0].path).unwrap(), "bad");
        for i in 0..15 {
            std::fs::write(&file, i.to_string()).unwrap();
            save(&file, Duration::ZERO).unwrap();
        }
        assert_eq!(list(&file).len(), KEEP);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
