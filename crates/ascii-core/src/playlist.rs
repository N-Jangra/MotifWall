//! Sprint 4 — Automatic Wallpaper Changer, Folder Watcher & Day/Night Scheduler.
//! Zero extra crate dependencies: uses deterministic xorshift64 shuffling and
//! standard filesystem scanning for `.mp4`, `.webm`, `.mkv`, `.mov`, `.gif`, `.png`, `.jpg`, `.webp`.

use crate::config::{MediaSourceSpec, PlaylistConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often the time spent on the current wallpaper is written to disk.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// Where one playlist had got to, kept on disk across restarts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Position {
    order: Vec<String>,
    cursor: usize,
    shuffle: bool,
    /// Time the current wallpaper has been up while the daemon ran.
    elapsed_secs: u64,
    /// Whether it was picked for the day, with day and night on.
    #[serde(default)]
    day: Option<bool>,
}

/// The file types the playlist and the Library offer.
pub const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "webm", "mkv", "mov", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "gif", "png",
    "jpg", "jpeg", "webp", "bmp", "html", "htm",
];

fn is_supported_media(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| MEDIA_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// The media files directly inside a folder, in name order.
fn folder_media(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_supported_media(p))
        .map(|p| fs::canonicalize(&p).unwrap_or(p).to_string_lossy().to_string())
        .collect();
    found.sort();
    found
}

/// The local hour, 0 to 23.
#[cfg(unix)]
fn current_hour_24() -> u8 {
    extern "C" {
        // `struct tm` begins with the ints sec, min and hour; the buffer is
        // larger than the whole struct on every Unix.
        fn localtime_r(time: *const std::ffi::c_long, result: *mut [i32; 32]) -> *mut [i32; 32];
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let now = now as std::ffi::c_long;
    let mut parts = [0i32; 32];
    // SAFETY: both pointers are valid, and `parts` outsizes `struct tm`.
    let ok = unsafe { !localtime_r(&now, &mut parts).is_null() };
    if ok { parts[2] as u8 } else { 0 }
}

/// The local hour, 0 to 23.
#[cfg(windows)]
fn current_hour_24() -> u8 {
    #[link(name = "kernel32")]
    extern "system" {
        // SYSTEMTIME is eight 16-bit fields; the fifth is the hour.
        fn GetLocalTime(result: *mut [u16; 8]);
    }
    let mut parts = [0u16; 8];
    // SAFETY: the pointer is to a buffer the size of SYSTEMTIME.
    unsafe { GetLocalTime(&mut parts) };
    parts[4] as u8
}

/// Whether it is day now, if the playlist tells day from night.
fn period(cfg: &PlaylistConfig) -> Option<bool> {
    cfg.day_night_enabled.then(|| {
        let hr = current_hour_24();
        if cfg.day_start_hour < cfg.night_start_hour {
            hr >= cfg.day_start_hour && hr < cfg.night_start_hour
        } else {
            hr >= cfg.day_start_hour || hr < cfg.night_start_hour
        }
    })
}

/// Lightweight deterministic xorshift64 PRNG for zero-dependency playlist shuffling.
fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Runtime state for a single playlist stream (shared or per-monitor).
#[derive(Debug, Clone)]
pub struct PlaylistRuntime {
    pub items: Vec<MediaSourceSpec>,
    pub order: Vec<usize>,
    pub cursor: usize,
    pub last_switch: Instant,
    pub last_scan: Instant,
    rng_state: u64,
    shuffled: bool,
    /// Time the current wallpaper had been up before this run.
    carried: Duration,
    /// The period the current wallpaper was picked for.
    day: Option<bool>,
    /// A position read from disk, waiting for the files to be found.
    resume: Option<Position>,
}

impl PlaylistRuntime {
    pub fn new(seed: u64) -> Self {
        Self {
            items: Vec::new(),
            order: Vec::new(),
            cursor: 0,
            last_switch: Instant::now(),
            last_scan: Instant::now() - Duration::from_secs(60),
            rng_state: seed ^ 0xA5A5_5A5A_1234_5678,
            shuffled: false,
            carried: Duration::ZERO,
            day: None,
            resume: None,
        }
    }

    /// Scans configured folders & explicit item lists, applying Day/Night filtering when enabled.
    pub fn refresh_items(&mut self, cfg: &PlaylistConfig) {
        self.last_scan = Instant::now();
        let mut discovered: Vec<String> = Vec::new();
        let add = |path: String, list: &mut Vec<String>| {
            if !list.contains(&path) {
                list.push(path);
            }
        };

        // With day and night on, this period's files or folders are used in
        // place of the ordinary ones, unless it has none.
        if let Some(is_day) = period(cfg) {
            for p in if is_day { &cfg.day_items } else { &cfg.night_items } {
                let path = Path::new(p);
                if path.is_dir() {
                    folder_media(path).into_iter().for_each(|f| add(f, &mut discovered));
                } else if path.exists() {
                    add(p.clone(), &mut discovered);
                }
            }
        }

        if discovered.is_empty() {
            for p in &cfg.items {
                if Path::new(p).exists() {
                    add(p.clone(), &mut discovered);
                }
            }
            for folder in &cfg.folders {
                folder_media(Path::new(folder)).into_iter().for_each(|f| add(f, &mut discovered));
            }
        }

        let new_items: Vec<MediaSourceSpec> = discovered
            .into_iter()
            .map(MediaSourceSpec::File)
            .collect();

        if new_items != self.items {
            self.items = new_items;
            self.rebuild_order(cfg.shuffle);
        } else if cfg.shuffle != self.shuffled {
            // Reorder around the wallpaper that is up now.
            let current = self.order.get(self.cursor).copied();
            self.rebuild_order(cfg.shuffle);
            if let Some(at) = self.order.iter().position(|&i| Some(i) == current) {
                self.cursor = at;
            }
        }
        if !self.items.is_empty() {
            if let Some(saved) = self.resume.take() {
                self.restore(saved, cfg.shuffle);
            }
        }
    }

    fn path(&self, index: usize) -> String {
        self.items[index].display_label()
    }

    fn restore(&mut self, saved: Position, shuffle: bool) {
        // Keep a shuffled order, with files added since then at the end.
        if shuffle && saved.shuffle {
            let rank: HashMap<&str, usize> =
                saved.order.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
            let items = &self.items;
            self.order.sort_by_key(|&i| {
                rank.get(items[i].display_label().as_str()).copied().unwrap_or(usize::MAX)
            });
        }
        self.day = saved.day;
        let current = saved.order.get(saved.cursor);
        match self.order.iter().position(|&i| Some(&self.path(i)) == current) {
            Some(at) => {
                self.cursor = at;
                self.carried = Duration::from_secs(saved.elapsed_secs);
                self.last_switch = Instant::now();
            }
            // The file is gone: stay at about the same place.
            None => self.cursor = saved.cursor.min(self.order.len() - 1),
        }
    }

    fn position(&self) -> Position {
        Position {
            order: self.order.iter().map(|&i| self.path(i)).collect(),
            cursor: self.cursor,
            shuffle: self.shuffled,
            elapsed_secs: (self.carried + self.last_switch.elapsed()).as_secs(),
            day: self.day,
        }
    }

    fn rebuild_order(&mut self, shuffle: bool) {
        self.shuffled = shuffle;
        self.order = (0..self.items.len()).collect();
        if shuffle && self.order.len() > 1 {
            for i in (1..self.order.len()).rev() {
                let j = (xorshift64(&mut self.rng_state) as usize) % (i + 1);
                self.order.swap(i, j);
            }
        }
        if self.cursor >= self.order.len() {
            self.cursor = 0;
        }
    }

    /// Advances (`delta = +1`) or rewinds (`delta = -1`) to the next wallpaper in the playlist.
    pub fn step(&mut self, cfg: &PlaylistConfig, delta: isize) -> Option<MediaSourceSpec> {
        if self.items.is_empty() {
            self.refresh_items(cfg);
        }
        if self.items.is_empty() {
            return None;
        }
        let len = self.order.len() as isize;
        let next_idx = ((self.cursor as isize + delta) % len + len) % len;
        if next_idx == 0 && delta > 0 && cfg.shuffle {
            self.rebuild_order(true);
        }
        self.cursor = next_idx as usize;
        self.last_switch = Instant::now();
        self.carried = Duration::ZERO;
        self.day = period(cfg);
        let item_idx = self.order[self.cursor];
        self.items.get(item_idx).cloned()
    }

    /// Checks whether the rotation timer has elapsed and returns the next item if due.
    pub fn tick(&mut self, cfg: &PlaylistConfig) -> Option<MediaSourceSpec> {
        if !cfg.enabled {
            return None;
        }
        // Rescan watched folders every 15 seconds so dropped-in files appear automatically
        if self.last_scan.elapsed() >= Duration::from_secs(15) {
            self.refresh_items(cfg);
        }
        // Day turned to night, or back: change now, even with no timer.
        let now = period(cfg);
        if now != self.day {
            self.refresh_items(cfg);
            self.day = now;
            if now.is_some() && !self.items.is_empty() {
                // From the last place, so that the step lands on the first.
                self.cursor = self.order.len() - 1;
                return self.step(cfg, 1);
            }
        }
        // An interval of 0 means never: only Next and Previous change it.
        if self.items.len() <= 1 || cfg.interval_secs == 0 {
            return None;
        }
        let interval = Duration::from_secs(cfg.interval_secs.max(5));
        if self.carried + self.last_switch.elapsed() >= interval {
            return self.step(cfg, 1);
        }
        None
    }
}

/// Manages the shared playlist and optional per-monitor playlists inside `motifd`.
#[derive(Default)]
pub struct PlaylistScheduler {
    runtimes: HashMap<String, PlaylistRuntime>,
    state_path: Option<PathBuf>,
    /// Positions as last read or written, including playlists not yet running.
    saved: BTreeMap<String, Position>,
    last_save: Option<Instant>,
}

impl PlaylistScheduler {
    /// Continues from the positions in `state_path`, and keeps it up to date.
    pub fn new(state_path: PathBuf) -> Self {
        // A missing or unreadable file only means starting from the beginning.
        let saved = fs::read(&state_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            state_path: Some(state_path),
            saved,
            ..Self::default()
        }
    }

    pub fn runtime_mut(&mut self, key: &str) -> &mut PlaylistRuntime {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(42);
        let saved = &self.saved;
        self.runtimes.entry(key.to_string()).or_insert_with(|| {
            let mut runtime = PlaylistRuntime::new(seed);
            runtime.resume = saved.get(key).cloned();
            runtime
        })
    }

    pub fn refresh(&mut self, key: &str, cfg: &PlaylistConfig) -> usize {
        let rt = self.runtime_mut(key);
        rt.refresh_items(cfg);
        rt.items.len()
    }

    pub fn step(&mut self, key: &str, cfg: &PlaylistConfig, delta: isize) -> Option<MediaSourceSpec> {
        let next = self.runtime_mut(key).step(cfg, delta);
        if next.is_some() {
            self.save();
        }
        next
    }

    pub fn tick(&mut self, key: &str, cfg: &PlaylistConfig) -> Option<MediaSourceSpec> {
        let next = self.runtime_mut(key).tick(cfg);
        let due = self.last_save.map_or(true, |at| at.elapsed() >= SAVE_EVERY);
        if next.is_some() || (due && cfg.enabled) {
            self.save();
        }
        next
    }

    fn save(&mut self) {
        let Some(path) = &self.state_path else {
            return;
        };
        for (key, runtime) in &self.runtimes {
            // Do not overwrite a position that has not been restored yet.
            if !runtime.items.is_empty() {
                self.saved.insert(key.clone(), runtime.position());
            }
        }
        if self.saved.is_empty() {
            return;
        }
        self.last_save = Some(Instant::now());
        let written = serde_json::to_vec(&self.saved)
            .map_err(std::io::Error::from)
            .and_then(|bytes| crate::config::write_atomic(path, &bytes));
        if let Err(e) = written {
            eprintln!("Could not save the playlist position to {}: {e}", path.display());
        }
    }

    pub fn item_count(&self, key: &str) -> usize {
        self.runtimes.get(key).map(|r| r.items.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> (PathBuf, PlaylistConfig) {
        let dir = std::env::temp_dir().join(format!("motifwall-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..8 {
            fs::write(dir.join(format!("{i}.png")), b"x").unwrap();
        }
        let cfg = PlaylistConfig {
            enabled: true,
            folders: vec![dir.to_string_lossy().into_owned()],
            ..PlaylistConfig::default()
        };
        (dir, cfg)
    }

    #[test]
    fn resumes_a_shuffled_order_after_a_restart() {
        let (dir, mut cfg) = folder("resume");
        cfg.shuffle = true;
        let state = dir.join("state.json");
        let mut before = PlaylistScheduler::new(state.clone());
        before.step("a", &cfg, 1);
        before.step("a", &cfg, 1);
        let expected = before.saved["a"].clone();

        let mut after = PlaylistScheduler::new(state);
        after.refresh("a", &cfg);
        let resumed = after.runtimes["a"].position();
        assert_eq!((resumed.order, resumed.cursor), (expected.order, expected.cursor));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn time_already_shown_counts_after_a_restart() {
        let (dir, cfg) = folder("elapsed");
        let state = dir.join("state.json");
        let mut before = PlaylistScheduler::new(state.clone());
        before.step("a", &cfg, 1);
        before.saved.get_mut("a").unwrap().elapsed_secs = cfg.interval_secs;
        let bytes = serde_json::to_vec(&before.saved).unwrap();
        fs::write(&state, bytes).unwrap();

        let mut after = PlaylistScheduler::new(state);
        assert!(after.tick("a", &cfg).is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn day_and_night_use_their_own_folder() {
        let (dir, mut cfg) = folder("daynight");
        let (other, _) = folder("daynight-other");
        cfg.day_night_enabled = true;
        cfg.day_items = vec![other.to_string_lossy().into_owned()];
        cfg.night_items = cfg.day_items.clone();
        let mut runtime = PlaylistRuntime::new(1);
        runtime.refresh_items(&cfg);
        assert_eq!(runtime.items.len(), 8);
        let own = fs::canonicalize(&other).unwrap().to_string_lossy().into_owned();
        assert!(runtime.path(0).starts_with(&own));
        assert!(current_hour_24() < 24);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn a_new_period_changes_the_wallpaper_at_once() {
        let (dir, mut cfg) = folder("flip");
        cfg.interval_secs = 0;
        cfg.day_night_enabled = true;
        let mut runtime = PlaylistRuntime::new(1);
        assert!(runtime.tick(&cfg).is_some());
        assert!(runtime.tick(&cfg).is_none());
        runtime.day = runtime.day.map(|day| !day);
        assert!(runtime.tick(&cfg).is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn turning_shuffle_off_restores_the_folder_order() {
        let (dir, mut cfg) = folder("unshuffle");
        cfg.shuffle = true;
        let mut runtime = PlaylistRuntime::new(1);
        let current = runtime.step(&cfg, 1);
        cfg.shuffle = false;
        runtime.refresh_items(&cfg);
        assert_eq!(runtime.order, (0..8).collect::<Vec<_>>());
        assert_eq!(runtime.items.get(runtime.order[runtime.cursor]), current.as_ref());
        fs::remove_dir_all(dir).unwrap();
    }
}
