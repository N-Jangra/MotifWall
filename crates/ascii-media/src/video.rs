//! Looping video/GIF decoding through an `ffmpeg` child process.

use crate::VideoFrame;
use ascii_core::Performance;
use log::warn;
use anyhow::{anyhow, Context, Result};
use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "gif",
];

/// A web page, drawn by a browser engine instead of being decoded.
pub fn is_web(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Most RAM the decoded frames of one clip may take.
const CACHE_BYTES: usize = 1200 * 1024 * 1024;
/// Most disk one clip, and all clips together, may take.
const FILE_BYTES: u64 = 1024 * 1024 * 1024;
const DIR_BYTES: u64 = 3 * FILE_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decode {
    pub fps: u32,
    pub width: u32,
    pub mode: Performance,
    /// Where decoded frames are kept between runs.
    pub cache_dir: Option<PathBuf>,
}

pub(crate) struct VideoStream {
    child: Arc<Mutex<Option<Child>>>,
    latest: Arc<Mutex<Option<VideoFrame>>>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// The player thread and the saved frames it reads, to let go of both.
    saved: Option<(thread::JoinHandle<()>, PathBuf)>,
}

/// One picture from a video, as PNG, no wider than `width`.
pub(crate) fn one_frame(path: &Path, width: u32) -> Result<Vec<u8>> {
    // Videos often start black, so one second in is tried first.
    for seek in ["1", "0"] {
        let out = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-nostdin", "-ss", seek, "-i"])
            .arg(path)
            .args(["-map", "0:v:0", "-frames:v", "1", "-vf"])
            .arg(format!("scale=min(iw\\,{width}):-2"))
            .args(["-f", "image2pipe", "-c:v", "png", "-"])
            .output()
            .context("starting ffmpeg (is it installed?)")?;
        if !out.stdout.is_empty() {
            return Ok(out.stdout);
        }
    }
    Err(anyhow!("ffmpeg produced no video frame from {}", path.display()))
}

/// The file's own frame rate, rounded up. `None` if `ffprobe` cannot tell.
fn source_fps(path: &Path) -> Option<u32> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=avg_frame_rate", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    parse_rate(String::from_utf8_lossy(&out.stdout).lines().next()?)
}

fn parse_rate(text: &str) -> Option<u32> {
    let (frames, seconds) = text.trim().trim_end_matches(',').split_once('/')?;
    let rate = frames.parse::<f64>().ok()? / seconds.parse::<f64>().ok()?;
    // 29.97 counts as 30.
    (rate.is_finite() && rate >= 1.0).then(|| (rate - 0.01).ceil() as u32)
}

fn spawn_ffmpeg(path: &Path, decode: &Decode, looping: bool) -> Result<(Child, ChildStdout)> {
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if decode.mode.gpu_decodes() {
        // Falls back to the CPU when the file or driver cannot do it.
        // "auto" would pick NVIDIA's decoder even when told to stay off that card.
        let integrated = ascii_core::drivers::gpu_choice() == ascii_core::drivers::GpuChoice::Integrated;
        command.args(["-hwaccel", if integrated && ascii_core::drivers::hybrid() { "vaapi" } else { "auto" }]);
    }
    if looping && !decode.mode.gpu_decodes() {
        // Every decoder thread keeps frames of its own, and two are ample for
        // live playback. The one-time pass to disk still takes all of them.
        command.args(["-threads", "2"]);
    }
    if looping {
        command.args(["-stream_loop", "-1"]);
    }
    let mut child = command
        .arg("-i")
        .arg(path)
        .args(["-map", "0:v:0", "-vf"])
        .arg(format!("fps={},scale=min(iw\\,{}):-2", decode.fps, decode.width))
        .args(["-f", "image2pipe", "-c:v", "pam", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("starting ffmpeg (is it installed?)")?;
    let stdout = child.stdout.take().context("capturing ffmpeg output")?;
    Ok((child, stdout))
}

impl VideoStream {
    /// Starts playback and waits for the first frame, so bad files fail here.
    pub fn open(path: &Path, mut decode: Decode) -> Result<(Self, VideoFrame)> {
        // Repeating frames to reach a higher rate than the file has would cost
        // decoding and drawing for nothing.
        if let Some(rate) = source_fps(path) {
            decode.fps = decode.fps.min(rate);
        }
        let ram = decode.mode.uses_ram();
        // Not a clip already found too long to save: writing a gigabyte of it
        // again each time only wears the disk and pushes other clips out.
        let saved = decode.cache_dir.as_ref().filter(|_| !ram).map(|d| frames_file(d, path, &decode))
            .filter(|f| !too_long(f).exists());
        let ready = saved.as_ref().filter(|f| f.is_file()).cloned();
        let (child, stdout) = match ready {
            Some(_) => (None, None),
            None => {
                let (child, stdout) = spawn_ffmpeg(path, &decode, !ram && saved.is_none())?;
                (Some(child), Some(stdout))
            }
        };
        let child = Arc::new(Mutex::new(child));
        let latest = Arc::new(Mutex::new(None));
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (first_tx, first_rx) = mpsc::channel();
        let mut stream = Self {
            child: child.clone(),
            latest: latest.clone(),
            paused: paused.clone(),
            stop: stop.clone(),
            saved: None,
        };
        let mut player = Player {
            path: path.to_path_buf(),
            decode,
            child,
            latest,
            paused,
            stop,
            first_tx: Some(first_tx),
            due: Instant::now(),
        };
        let kept = saved.clone();
        let thread = thread::spawn(move || match (stdout, saved) {
            (None, Some(file)) => player.replay(&file),
            (Some(stdout), Some(file)) => player.record(stdout, &file),
            (Some(stdout), None) => player.run(stdout, ram),
            (None, None) => {}
        });
        stream.saved = kept.map(|file| (thread, file));

        // Dropping `stream` on error kills ffmpeg.
        let first = first_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| anyhow!("ffmpeg produced no video frame from {}", path.display()))?;
        Ok((stream, first))
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn take_frame(&self) -> Option<VideoFrame> {
        self.latest.lock().ok()?.take()
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut child) = self.child.lock() {
            if let Some(child) = child.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        // Waits at most one frame time. Only then is nothing reading the file.
        if let Some((thread, file)) = self.saved.take() {
            let _ = thread.join();
            forget(&file);
        }
    }
}

/// Asks the OS to drop a file from its page cache, which would otherwise hold
/// a whole clip in RAM long after it stopped playing.
#[cfg(target_os = "linux")]
fn forget(file: &Path) {
    use std::os::fd::AsRawFd;
    let Ok(file) = File::open(file) else { return };
    // Pages not yet on disk cannot be dropped.
    let _ = file.sync_data();
    // SAFETY: the descriptor is open for the whole call, which touches no memory of ours.
    unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
}

#[cfg(not(target_os = "linux"))]
fn forget(_: &Path) {}

/// The background thread that hands out frames at playback speed.
struct Player {
    path: PathBuf,
    decode: Decode,
    child: Arc<Mutex<Option<Child>>>,
    latest: Arc<Mutex<Option<VideoFrame>>>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    first_tx: Option<mpsc::Sender<VideoFrame>>,
    due: Instant,
}

impl Player {
    /// Waits out a pause, then publishes `frame` and sleeps one frame time.
    /// While paused nothing is read, so ffmpeg blocks on the full pipe.
    fn show(&mut self, frame: VideoFrame) {
        match self.first_tx.take() {
            Some(tx) => drop(tx.send(frame)),
            None => {
                if let Ok(mut slot) = self.latest.lock() {
                    *slot = Some(frame);
                }
            }
        }
        self.due += Duration::from_secs(1) / self.decode.fps;
        let now = Instant::now();
        if self.due > now {
            thread::sleep(self.due - now);
        } else {
            self.due = now;
        }
        while self.paused.load(Ordering::Relaxed) && !self.stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));
            self.due = Instant::now();
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Replaces the finished or unwanted ffmpeg with an endlessly looping one.
    fn restart_looping(&mut self) -> Option<ChildStdout> {
        // The lock orders this against `drop`, so no ffmpeg is left behind.
        let mut child = self.child.lock().ok()?;
        if let Some(old) = child.as_mut() {
            let _ = old.kill();
            let _ = old.wait();
        }
        if self.stopped() {
            return None;
        }
        let (next, stdout) = spawn_ffmpeg(&self.path, &self.decode, true).ok()?;
        *child = Some(next);
        Some(stdout)
    }

    /// Plays the first pass from ffmpeg while saving it, then replays the file.
    fn record(&mut self, stdout: ChildStdout, file: &Path) {
        let part = file.with_extension(format!("{}.part", std::process::id()));
        match self.save(stdout, &part) {
            Ok(true) if fs::rename(&part, file).is_ok() => return self.replay(file),
            Ok(_) => {}
            Err(e) => warn!("frame cache: {e}"),
        }
        let _ = fs::remove_file(&part);
        if let Some(stdout) = self.restart_looping() {
            self.run(stdout, false);
        }
    }

    /// `Ok(true)` once the whole clip is on disk.
    fn save(&mut self, stdout: ChildStdout, part: &Path) -> std::io::Result<bool> {
        let dir = part.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        make_room(dir, DIR_BYTES - FILE_BYTES);
        let mut out = BufWriter::new(File::create(part)?);
        let mut reader = BufReader::new(stdout);
        let mut written = 0u64;
        while !self.stopped() {
            let Some(frame) = read_pam(&mut reader) else {
                out.flush()?;
                let done = self.child.lock().ok().and_then(|mut c| c.as_mut().and_then(|c| c.wait().ok()));
                return Ok(written > 0 && done.is_some_and(|s| s.success()));
            };
            if written == 0 {
                out.write_all(&frame.width.to_le_bytes())?;
                out.write_all(&frame.height.to_le_bytes())?;
            }
            written += frame.rgba.len() as u64;
            if written > FILE_BYTES {
                // Only a note for next time, so a failure does not matter.
                let _ = File::create(too_long(&part.with_extension("").with_extension("frames")));
                return Ok(false);
            }
            out.write_all(&frame.rgba)?;
            self.show(frame);
        }
        Ok(false)
    }

    /// Loops the saved frames. No ffmpeg, and the OS can drop the pages.
    fn replay(&mut self, file: &Path) {
        let Ok(input) = File::open(file) else { return };
        let mut reader = BufReader::new(input);
        let mut header = [0; 8];
        if reader.read_exact(&mut header).is_err() {
            return;
        }
        let width = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let height = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let bytes = width as usize * height as usize * 4;
        if bytes == 0 || bytes > 64 * 1024 * 1024 {
            return;
        }
        let mut frames = 0u64;
        while !self.stopped() {
            let mut rgba = vec![0; bytes];
            if reader.read_exact(&mut rgba).is_err() {
                // End of the clip; a file without one whole frame is broken.
                if frames == 0 || reader.seek(SeekFrom::Start(8)).is_err() {
                    return;
                }
                continue;
            }
            frames += 1;
            self.show(VideoFrame { width, height, rgba: Arc::new(rgba) });
        }
    }

    fn run(&mut self, stdout: ChildStdout, cache: bool) {
        let mut reader = BufReader::new(stdout);
        let mut frames = Vec::new();
        let mut bytes = 0;
        let mut too_big = false;
        while !self.stop.load(Ordering::Relaxed) {
            let Some(frame) = read_pam(&mut reader) else {
                break;
            };
            if cache {
                bytes += frame.rgba.len();
                if bytes > CACHE_BYTES {
                    too_big = true;
                    break;
                }
                frames.push(frame.clone());
            }
            self.show(frame);
        }
        if !cache || self.stopped() {
            return;
        }
        if too_big {
            warn!("{} does not fit the RAM cache; streaming it", self.path.display());
            drop(frames);
            if let Some(stdout) = self.restart_looping() {
                self.run(stdout, false);
            }
            return;
        }
        if let Ok(mut child) = self.child.lock() {
            if let Some(child) = child.as_mut() {
                let _ = child.wait();
            }
        }
        if frames.len() < 2 {
            return;
        }
        for frame in frames.iter().cycle() {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            self.show(frame.clone());
        }
    }
}

/// Names the saved frames after everything that changes them.
fn frames_file(dir: &Path, path: &Path, decode: &Decode) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    let meta = fs::metadata(path).ok();
    let modified = meta.as_ref().and_then(|m| m.modified().ok());
    (path, meta.map(|m| m.len()), modified, decode.fps, decode.width).hash(&mut hasher);
    dir.join(format!("{:016x}.frames", hasher.finish()))
}

/// The empty file that notes a clip as too long to save.
fn too_long(frames: &Path) -> PathBuf {
    frames.with_extension("toolong")
}

/// Deletes the oldest saved clips until at most `keep` bytes remain.
fn make_room(dir: &Path, keep: u64) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.metadata().ok()?.len(), e.path())))
        .filter(|(_, _, p)| p.extension().is_some_and(|x| x == "frames" || x == "part" || x == "mp4"))
        .collect();
    // A crash or a power cut can leave half a clip that nothing will finish.
    files.retain(|(modified, _, path)| {
        let abandoned = path.extension().is_some_and(|x| x == "part")
            && modified.elapsed().is_ok_and(|age| age > Duration::from_secs(24 * 3600));
        !(abandoned && fs::remove_file(path).is_ok())
    });
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, size, path) in files {
        if total <= keep {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// Parses one binary PAM image as written by ffmpeg.
fn read_pam(reader: &mut impl BufRead) -> Option<VideoFrame> {
    let (mut width, mut height) = (0u32, 0u32);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line == "ENDHDR" {
            break;
        }
        match line.split_once(' ') {
            Some(("WIDTH", v)) => width = v.parse().ok()?,
            Some(("HEIGHT", v)) => height = v.parse().ok()?,
            _ => {}
        }
    }
    if width == 0 || height == 0 {
        return None;
    }
    let mut rgba = vec![0; width as usize * height as usize * 4];
    reader.read_exact(&mut rgba).ok()?;
    Some(VideoFrame { width, height, rgba: Arc::new(rgba) })
}

#[cfg(test)]
mod rate_tests {
    #[test]
    fn frame_rates_round_up() {
        assert_eq!(super::parse_rate("30/1"), Some(30));
        assert_eq!(super::parse_rate("30000/1001\n"), Some(30));
        assert_eq!(super::parse_rate("25/2"), Some(13));
        assert_eq!(super::parse_rate("0/0"), None);
    }
}

#[cfg(test)]
mod note_tests {
    use super::too_long;
    use std::path::Path;

    #[test]
    fn a_clip_too_long_to_save_is_noted_beside_its_frames() {
        let part = Path::new("/c/0123456789abcdef.4242.part");
        let note = too_long(&part.with_extension("").with_extension("frames"));
        assert_eq!(note, too_long(Path::new("/c/0123456789abcdef.frames")));
    }
}
