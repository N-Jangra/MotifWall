//! Everything that talks to the engine or the disk. No widgets here, so all of
//! it can run off the window's thread.

use ascii_core::{IpcClient, IpcRequest, IpcResponse, MEDIA_EXTENSIONS};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn expand_home(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => home().join(rest).to_string_lossy().into_owned(),
        None => path.to_string(),
    }
}

fn cache_root() -> PathBuf {
    home().join(".cache/motifwall")
}

/// The `motifwall` installed beside this program, else the one on the path.
fn cli() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|me| me.with_file_name("motifwall"))
        .filter(|beside| beside.is_file())
        .unwrap_or_else(|| "motifwall".into())
}

/// Runs one command of the command line tool. The error is what it printed.
pub fn command(args: &[String]) -> Result<(), String> {
    let out = Command::new(cli())
        .args(args.iter().map(|a| expand_home(a)))
        .output()
        .map_err(|e| format!("cannot run motifwall: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = [out.stderr, out.stdout].concat();
    Err(String::from_utf8_lossy(&text).trim().to_string())
}

/// The engine's state, or `None` while it is not running.
pub fn status() -> Option<Value> {
    match IpcClient::send(&IpcRequest::GetStatus) {
        Ok(response @ IpcResponse::Status(_)) => serde_json::to_value(response).ok(),
        _ => None,
    }
}

pub fn is_web(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.ends_with(".html") || path.ends_with(".htm")
}

fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| MEDIA_EXTENSIONS.contains(&x.to_ascii_lowercase().as_str()))
}

pub struct Folder {
    pub dir: String,
    pub files: Vec<String>,
    pub dirs: Vec<String>,
}

pub fn files(dir: &str) -> Result<Folder, String> {
    let dir = PathBuf::from(expand_home(dir));
    let entries = std::fs::read_dir(&dir).map_err(|e| e.to_string())?;
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for path in entries.flatten().map(|e| e.path()) {
        let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        let name = path.to_string_lossy().into_owned();
        if path.is_dir() && !hidden {
            dirs.push(name);
        } else if path.is_file() && is_media(&path) {
            files.push(name);
        }
    }
    files.sort();
    dirs.sort();
    Ok(Folder { dir: dir.to_string_lossy().into_owned(), files, dirs })
}

/// A small preview of a media file, made once with `ffmpeg` and then kept.
pub fn thumbnail(file: &str) -> Option<PathBuf> {
    let file = Path::new(file);
    if !is_media(file) || is_web(&file.to_string_lossy()) {
        return None;
    }
    let meta = std::fs::metadata(file).ok()?;
    let mut hasher = DefaultHasher::new();
    (file, meta.len(), meta.modified().ok()).hash(&mut hasher);
    let dir = cache_root().join("thumbs");
    let cached = dir.join(format!("{:016x}.jpg", hasher.finish()));
    if cached.is_file() {
        return Some(cached);
    }
    std::fs::create_dir_all(&dir).ok()?;
    // Videos often start black, so one second in is tried first.
    for seek in ["1", "0"] {
        let _ = Command::new("ffmpeg")
            .args(["-loglevel", "quiet", "-nostdin", "-y", "-ss", seek, "-i"])
            .arg(file)
            .args(["-frames:v", "1", "-vf", "scale=360:-2"])
            .arg(&cached)
            .status();
        if cached.is_file() {
            return Some(cached);
        }
    }
    None
}

/// Earlier copies of the settings, newest first: name and time.
pub fn backups() -> Vec<(String, u64)> {
    ascii_core::backup::list(&ascii_core::DaemonConfig::default_path())
        .into_iter()
        .map(|b| (b.name, b.taken))
        .collect()
}

/// Size of the saved frames and thumbnails, after deleting them if asked.
pub fn cache(clear: bool) -> u64 {
    let entries = || {
        ["thumbs", "proxies"]
            .iter()
            .flat_map(|dir| std::fs::read_dir(cache_root().join(dir)).into_iter().flatten().flatten())
    };
    if clear {
        for entry in entries() {
            // Only what we write there.
            if entry.path().extension().is_some_and(|x| x == "jpg" || x == "frames" || x == "mp4") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        // A custom frame folder in the settings is known only to the daemon.
        let _ = command(&["proxy".into(), "clear".into()]);
    }
    entries().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

/// False on GNOME while our extension is not reporting covered screens.
pub fn detector_ok() -> bool {
    let gnome = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("GNOME"));
    let reporting = std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|d| Path::new(&d).join("motifwall-covered").is_file());
    !gnome || reporting
}

fn nvidia(args: &[&str]) -> Option<String> {
    let out = Command::new("nvidia-smi").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn process(pid: u32, smi: &str) -> Option<Value> {
    let read = |file: &str| std::fs::read_to_string(format!("/proc/{pid}/{file}")).ok();
    let stat = read("stat")?;
    // Fields after the name, which may itself hold spaces.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let ticks: u64 = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    // PSS shares library pages fairly between processes.
    let kilobytes = read("smaps_rollup")
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("Pss:")?.split_whitespace().next()?.parse::<u64>().ok()))
        .unwrap_or(0);
    // gpu pid type sm mem enc dec jpg ofa fb ccpm command
    let gpu = smi
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|c| c.get(1) == Some(&pid.to_string().as_str()));
    let n = |i: usize| gpu.as_ref().and_then(|c| c.get(i)).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
    Some(json!({ "pid": pid, "name": read("comm")?.trim(), "ticks": ticks, "ram": kilobytes * 1024,
        "gpu": n(3), "encoder": n(5), "decoder": n(6), "vram": n(9) }))
}

/// What the wallpaper is using now. CPU is total ticks, so two readings give a
/// percentage.
pub fn resources() -> Result<Value, String> {
    let stats = match IpcClient::send(&IpcRequest::Stats) {
        Ok(IpcResponse::Stats(s)) => s,
        Ok(_) => return Err("Restart motifd to see resources.".into()),
        Err(e) => return Err(format!("{e:#}")),
    };
    let smi = nvidia(&["pmon", "-c", "1", "-s", "um"]).unwrap_or_default();
    // The engine, its mpv and ffmpeg children, and this window.
    let mut pids = vec![stats.pid, std::process::id()];
    if let Ok(out) = Command::new("pgrep").args(["-P", &stats.pid.to_string()]).output() {
        pids.extend(String::from_utf8_lossy(&out.stdout).split_whitespace().filter_map(|x| x.parse::<u32>().ok()));
    }
    let processes: Vec<_> = pids.iter().filter_map(|&pid| process(pid, &smi)).collect();
    let card = nvidia(&[
        "--query-gpu=name,utilization.gpu,utilization.decoder,utilization.encoder,memory.used,memory.total,power.draw,temperature.gpu",
        "--format=csv,noheader,nounits",
    ])
    .and_then(|text| {
        let v: Vec<&str> = text.lines().next()?.split(", ").map(str::trim).collect();
        let n = |i: usize| v.get(i).and_then(|x| x.parse::<f64>().ok());
        Some(json!({ "name": v.first()?, "gpu": n(1), "decoder": n(2), "encoder": n(3),
            "used": n(4), "total": n(5), "watts": n(6), "celsius": n(7) }))
    });
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64();
    Ok(json!({ "time": now, "engine": stats.pid, "window": std::process::id(),
        "monitors": stats.monitors, "processes": processes, "card": card }))
}
