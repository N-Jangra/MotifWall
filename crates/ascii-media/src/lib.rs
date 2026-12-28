//! Image and procedural media sources shared by the daemon.

use anyhow::{Context, Result};
use ascii_core::{ProxyConfig, ProxyStats};
use log::info;
mod shader;
pub mod external;
pub use external::{ExternalPlayer, ExternalSpec};
pub mod video;
use video::{Decode, VideoStream};

/// Width of frames for ASCII art: cells cannot show more detail.
const ASCII_WIDTH: u32 = 480;
/// Width of frames shown as plain video or pictures.
const PLAIN_WIDTH: u32 = 1920;
const MAX_TEXTURE: u32 = 8192;

/// How a source is to be decoded.
#[derive(Debug, Clone, Copy)]
pub struct SourceOptions {
    pub fps: u32,
    pub plain: bool,
    /// Only the first picture of a video.
    pub still: bool,
    pub performance: ascii_core::Performance,
}

impl SourceOptions {
    /// Identifies one decoder: screens with equal keys share it.
    pub fn key(&self, source: &str) -> String {
        let still = if self.still { "|still" } else { "" };
        format!("{source}|{}|{}|{}{still}", self.fps, self.plain, self.performance.label())
    }
}
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    /// Shared, so frames cached in RAM are not copied on every replay.
    pub rgba: std::sync::Arc<Vec<u8>>,
}

struct SourceEntry {
    label: String,
    is_static: bool,
    frame: VideoFrame,
    tick: u32,
    video: Option<VideoStream>,
    /// How to start the video again after `suspend`.
    reopen: Option<(PathBuf, Decode)>,
    /// Last time a video frame was handed to the renderer.
    shown: Instant,
}

#[derive(Default)]
pub struct MediaPool {
    sources: HashMap<String, SourceEntry>,
}

impl MediaPool {
    pub fn new() -> Self { Self::default() }

    pub fn ensure_source(&mut self, key: &str, path: Option<&Path>, options: SourceOptions, proxy: Option<&ProxyConfig>) -> Result<()> {
        if self.sources.contains_key(key) { return Ok(()); }
        let width = if options.plain { PLAIN_WIDTH } else { ASCII_WIDTH };
        let cache_dir = proxy.filter(|c| c.enabled && !options.plain && options.performance.saves_frames()).map(|c| c.resolved_cache_dir());
        let decode = Decode { fps: options.fps.clamp(5, 60), width, mode: options.performance, cache_dir };
        let mut video = None;
        let mut reopen = None;
        let (label, is_static, frame) = if let Some(path) = path.filter(|p| options.still && video::is_video(p)) {
            let mut img = image::load_from_memory(&video::one_frame(path, width)?)?.to_rgba8();
            if img.width() > width {
                img = image::imageops::thumbnail(&img, width, (img.height() * width / img.width()).max(1));
            }
            let (width, height) = img.dimensions();
            (path.display().to_string(), true, VideoFrame { width, height, rgba: img.into_raw().into() })
        } else if let Some(path) = path.filter(|p| video::is_video(p)) {
            reopen = Some((path.to_path_buf(), decode.clone()));
            let (stream, first) = VideoStream::open(path, decode)?;
            video = Some(stream);
            (path.display().to_string(), false, first)
        } else if let Some(path) = path {
            let mut img = image::open(path).with_context(|| format!("opening {}", path.display()))?;
            // Huge photos waste memory and can exceed the GPU's texture limit.
            // A still costs one upload, and one stretched over two screens
            // needs every pixel it has, so only the texture limit applies.
            let width = if options.plain { MAX_TEXTURE } else { width };
            if img.width() > width || img.height() > width {
                img = img.thumbnail(width, width);
            }
            let img = img.to_rgba8();
            let (width, height) = img.dimensions();
            (path.display().to_string(), true, VideoFrame { width, height, rgba: img.into_raw().into() })
        } else {
            let width = 320;
            let height = 180;
            ("procedural-demo".to_string(), false, Self::demo_frame(width, height, 0))
        };
        info!("Opened media source [{key}] -> {label}");
        self.sources.insert(key.to_string(), SourceEntry { label, is_static, frame, tick: 0, video, reopen, shown: Instant::now() });
        Ok(())
    }

    fn demo_frame(width: u32, height: u32, tick: u32) -> VideoFrame {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height { for x in 0..width {
            let v = ((x.wrapping_add(y).wrapping_add(tick) % 256) as u8).saturating_add(24);
            rgba.extend_from_slice(&[v / 4, v, 255u8.saturating_sub(v / 2), 255]);
        }}
        VideoFrame { width, height, rgba: rgba.into() }
    }

    pub fn latest_frame(&self, key: &str) -> Option<&VideoFrame> { self.sources.get(key).map(|s| &s.frame) }
    pub fn label(&self, key: &str) -> String { self.sources.get(key).map(|s| s.label.clone()).unwrap_or_else(|| "unavailable".into()) }
    pub fn is_static(&self, key: &str) -> bool { self.sources.get(key).map(|s| s.is_static).unwrap_or(true) }
    pub fn active_decoder_count(&self) -> usize { self.sources.len() }
    pub fn retain_only(&mut self, keys: &HashSet<String>) { self.sources.retain(|k, _| keys.contains(k)); }
    /// Stops the decoder of a video nobody can see, keeping its last picture.
    /// The next unpaused `poll_source` starts it again, from the beginning.
    pub fn suspend(&mut self, key: &str) {
        if let Some(source) = self.sources.get_mut(key) {
            if source.video.take().is_some() {
                info!("Released the decoder of [{key}]");
            }
        }
    }

    pub fn poll_source(&mut self, key: &str, paused: bool, fps: Option<u32>) -> bool {
        let Some(source) = self.sources.get_mut(key) else { return false; };
        if !paused && source.video.is_none() {
            if let Some((path, decode)) = source.reopen.clone() {
                match VideoStream::open(&path, decode) {
                    Ok((stream, first)) => {
                        source.video = Some(stream);
                        source.frame = first;
                        source.shown = Instant::now();
                        return true;
                    }
                    Err(e) => {
                        // Left as a still, rather than trying on every tick.
                        log::warn!("{e:#}");
                        source.reopen = None;
                        source.is_static = true;
                    }
                }
            }
        }
        if let Some(video) = &source.video {
            video.set_paused(paused);
            if paused { return false; }
            // `fps` is the battery cap: show fewer frames, keep playback speed.
            if let Some(cap) = fps {
                if source.shown.elapsed() < Duration::from_secs(1) / cap.max(1) { return false; }
            }
            let Some(frame) = video.take_frame() else { return false; };
            source.frame = frame;
            source.shown = Instant::now();
            return true;
        }
        if source.is_static || paused { return false; }
        source.tick = source.tick.wrapping_add(fps.unwrap_or(1).max(1));
        source.frame = Self::demo_frame(source.frame.width, source.frame.height, source.tick);
        true
    }
    pub fn cache_stats(&self, cfg: &ProxyConfig) -> ProxyStats {
        let dir = cfg.resolved_cache_dir();
        let files = cache_files(&dir);
        ProxyStats {
            enabled: cfg.enabled,
            cache_dir: dir.to_string_lossy().into_owned(),
            cached_files: files.len(),
            total_bytes: files.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum(),
            active_jobs: 0,
        }
    }
    pub fn clear_cache(&self, cfg: &ProxyConfig) -> usize {
        cache_files(&cfg.resolved_cache_dir()).iter().filter(|f| std::fs::remove_file(f).is_ok()).count()
    }
}

/// Saved frames, plus the video copies earlier versions made.
fn cache_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "frames" || x == "mp4"))
        .collect()
}

#[cfg(test)]
fn options(fps: u32) -> SourceOptions {
    SourceOptions { fps, plain: false, still: false, performance: Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn video_and_gif_loop_and_pause() {
        for ext in ["mp4", "gif"] {
            let path = std::env::temp_dir().join(format!("motifwall-test-{}.{ext}", std::process::id()));
            let made = Command::new("ffmpeg")
                .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=10:duration=0.5"])
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success());
            let mut pool = MediaPool::new();
            pool.ensure_source("v", Some(&path), options(10), None).unwrap();
            let frame = pool.latest_frame("v").unwrap();
            assert_eq!((frame.width, frame.height), (480, 270));
            assert!(!pool.is_static("v"));

            // Runs well past the 0.5s clip length, so it must loop.
            let mut frames = 0;
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(1500) {
                frames += pool.poll_source("v", false, None) as u32;
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!((10..=17).contains(&frames), "{ext}: {frames} frames");

            pool.poll_source("v", true, None);
            std::thread::sleep(Duration::from_millis(400));
            assert!(!pool.poll_source("v", true, None));
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn ram_cache_loops_without_ffmpeg_and_big_pictures_shrink() {
        let dir = std::env::temp_dir().join(format!("motifwall-ram-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, filter: &str, extra: &[&str]| {
            let path = dir.join(name);
            assert!(Command::new("ffmpeg")
                .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", filter])
                .args(extra)
                .arg(&path)
                .status()
                .unwrap()
                .success());
            path
        };
        let clip = make("a.mp4", "testsrc=size=640x360:rate=10:duration=0.5", &[]);
        let photo = make("p.png", "testsrc=size=4000x2000", &["-frames:v", "1"]);
        let mut pool = MediaPool::new();
        let memory = SourceOptions { performance: ascii_core::Performance::Memory, ..options(10) };
        pool.ensure_source("v", Some(&clip), memory, None).unwrap();
        let mut frames = 0;
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1500) {
            frames += pool.poll_source("v", false, None) as u32;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!((10..=17).contains(&frames), "{frames} frames");
        pool.ensure_source("p", Some(&photo), options(10), None).unwrap();
        assert_eq!(pool.latest_frame("p").unwrap().width, 480);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stills_and_suspended_videos_hold_no_decoder() {
        let path = std::env::temp_dir().join(format!("motifwall-still-{}.mp4", std::process::id()));
        assert!(Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=10:duration=0.5"])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let mut pool = MediaPool::new();
        pool.ensure_source("s", Some(&path), SourceOptions { still: true, ..options(10) }, None).unwrap();
        assert!(pool.is_static("s"));
        assert_eq!(pool.latest_frame("s").unwrap().width, 480);

        pool.ensure_source("v", Some(&path), options(10), None).unwrap();
        pool.suspend("v");
        assert!(pool.sources["v"].video.is_none());
        assert!(!pool.poll_source("v", true, None));
        assert!(pool.sources["v"].video.is_none());
        assert!(pool.poll_source("v", false, None));
        assert!(pool.sources["v"].video.is_some());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn broken_video_is_an_error() {
        let path = std::env::temp_dir().join(format!("motifwall-bad-{}.mp4", std::process::id()));
        std::fs::write(&path, b"not a video").unwrap();
        assert!(MediaPool::new().ensure_source("b", Some(&path), options(30), None).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn frames_are_saved_once_and_replayed_without_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("motifwall-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("big.mp4");
        assert!(std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=10:duration=0.5"])
            .arg(&clip)
            .status()
            .unwrap()
            .success());
        let cfg = ProxyConfig { cache_dir: Some(dir.join("cache").to_string_lossy().into_owned().into()), ..ProxyConfig::default() };
        let frames = |pool: &mut MediaPool| {
            let mut count = 0;
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(1500) {
                count += pool.poll_source("v", false, None) as u32;
                std::thread::sleep(Duration::from_millis(10));
            }
            count
        };
        for run in ["first", "cached"] {
            let mut pool = MediaPool::new();
            pool.ensure_source("v", Some(&clip), options(10), Some(&cfg)).unwrap();
            assert_eq!(pool.latest_frame("v").unwrap().width, 480);
            let count = frames(&mut pool);
            assert!((10..=17).contains(&count), "{run}: {count}");
            assert_eq!(pool.cache_stats(&cfg).cached_files, 1, "{run}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
