//! `motifwall web`: a small control page served on localhost only.

use anyhow::{anyhow, Context, Result};
use ascii_core::{IpcClient, IpcResponse};
use ascii_core::{IpcRequest, MEDIA_EXTENSIONS};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const ICON: &str = include_str!("../../../packaging/motifwall.svg");
const PAGE: &str = include_str!("web.html");
pub fn serve(port: u16) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("could not listen on port {port}"))?;
    println!("MotifWall control page: http://127.0.0.1:{port}  (Ctrl+C to close)");
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            if let Err(e) = handle(stream, port) {
                eprintln!("web: {e:#}");
            }
        });
    }
    Ok(())
}

fn handle(mut stream: TcpStream, port: u16) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?).take(64 * 1024);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let (mut host_ok, mut from_page, mut length) = (false, false, 0usize);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            // Rejects other websites that point their own name at 127.0.0.1.
            "host" => {
                host_ok = value == format!("127.0.0.1:{port}") || value == format!("localhost:{port}")
            }
            // Other websites cannot send this header without permission.
            "x-motifwall" => from_page = true,
            "content-length" => length = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    let mut body = vec![0; length.min(16 * 1024)];
    reader.read_exact(&mut body)?;
    let body = String::from_utf8_lossy(&body);

    let route = request.split(' ').take(2).collect::<Vec<_>>().join(" ");
    let missing = || ("404 Not Found", "text/plain", b"not found".to_vec());
    let (status, kind, reply) = match route.as_str() {
        _ if !host_ok => ("403 Forbidden", "text/plain", b"forbidden".to_vec()),
        // The second address is the app window's: Chrome names the window after
        // it, and the dock finds our icon and name by that.
        "GET /" | "GET /motifwall" => ("200 OK", "text/html; charset=utf-8", PAGE.into()),
        "GET /icon.svg" => ("200 OK", "image/svg+xml", ICON.into()),
        "POST /cache" if from_page => ("200 OK", "application/json", cache(body.trim() == "clear").into()),
        "POST /resources" if from_page => ("200 OK", "application/json", resources().into()),
        "POST /detector" if from_page => ("200 OK", "application/json", detector().into()),
        "POST /cmd" if from_page => ("200 OK", "application/json", command(&body).into()),
        "POST /files" if from_page => ("200 OK", "application/json", files(body.trim()).into()),
        "POST /pick" if from_page => ("200 OK", "application/json", pick_folder(body.trim()).into()),
        "POST /thumb" if from_page => thumbnail(body.trim())
            .map(|jpeg| ("200 OK", "image/jpeg", jpeg))
            .unwrap_or_else(missing),
        _ => missing(),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    )?;
    stream.write_all(&reply)?;
    Ok(())
}

fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_string(),
    }
}

/// Runs one CLI command, given as one argument per line.
fn command(body: &str) -> String {
    let args: Vec<String> = body.lines().map(expand_home).collect();
    // These would print help and exit the server.
    let result = match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => Err(anyhow!("no command")),
        _ => crate::build_request(args.into_iter()).and_then(|r| IpcClient::send(&r)),
    };
    let response = result.unwrap_or_else(|e| IpcResponse::Error {
        message: format!("{e:#}"),
    });
    serde_json::to_string(&response).unwrap_or_default()
}

fn home() -> Result<String, std::env::VarError> {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
}

/// Where thumbnails and saved frames live.
fn cache_root() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("motifwall"))
    } else {
        home().ok().map(|h| PathBuf::from(h).join(".cache/motifwall"))
    }
}

#[cfg(windows)]
fn powershell(script: &str) -> std::io::Result<std::process::Output> {
    Command::new("powershell").args(["-NoProfile", "-STA", "-Command", script]).output()
}

/// The Windows folder window; prints the choice, or nothing if cancelled.
#[cfg(windows)]
fn chooser(_start: &str) -> std::io::Result<std::process::Output> {
    powershell("Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [Text.Encoding]::UTF8; $d.SelectedPath }")
}

#[cfg(not(windows))]
fn chooser(start: &str) -> std::io::Result<std::process::Output> {
    Command::new("zenity")
        .args(["--file-selection", "--directory", "--title=Choose a wallpaper folder"])
        .arg(format!("--filename={start}"))
        .output()
}

fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| MEDIA_EXTENSIONS.contains(&x.to_ascii_lowercase().as_str()))
}

/// A small preview of a media file, made once with `ffmpeg` and then cached.
fn thumbnail(file: &str) -> Option<Vec<u8>> {
    let file = Path::new(file);
    if !is_media(file) {
        return None;
    }
    let meta = std::fs::metadata(file).ok()?;
    let mut hasher = DefaultHasher::new();
    (file, meta.len(), meta.modified().ok()).hash(&mut hasher);
    let dir = cache_root()?.join("thumbs");
    let cached = dir.join(format!("{:016x}.jpg", hasher.finish()));
    if let Ok(jpeg) = std::fs::read(&cached) {
        return Some(jpeg);
    }
    std::fs::create_dir_all(&dir).ok()?;
    // Videos often start black, so try one second in first; pictures and very
    // short clips have no such frame.
    for seek in ["1", "0"] {
        let _ = Command::new("ffmpeg")
            .args(["-loglevel", "quiet", "-nostdin", "-y", "-ss", seek, "-i"])
            .arg(file)
            .args(["-frames:v", "1", "-vf", "scale=360:-2"])
            .arg(&cached)
            .status();
        if let Ok(jpeg) = std::fs::read(&cached) {
            return Some(jpeg);
        }
    }
    None
}

/// Opens the desktop's folder chooser and returns what the user picked.
fn pick_folder(start: &str) -> String {
    let start = format!("{}/", expand_home(start).trim_end_matches('/'));
    let chosen = chooser(&start);
    match chosen {
        Ok(out) => {
            // Cancelling prints nothing.
            let dir = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            serde_json::json!({ "dir": dir }).to_string()
        }
        Err(_) => serde_json::json!({ "message": "No folder chooser (zenity) found. Type the path instead." }).to_string(),
    }
}

/// Size of the saved frames and thumbnails, after deleting them if asked.
/// Both are rebuilt when next needed.
fn cache(clear: bool) -> String {
    let Some(root) = cache_root() else {
        return serde_json::json!({ "bytes": 0 }).to_string();
    };
    if clear {
        for dir in ["thumbs", "proxies"] {
            for entry in std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
                // Only what we write there.
                if entry.path().extension().is_some_and(|x| x == "jpg" || x == "frames" || x == "mp4") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        // A custom frame folder in the settings is known only to the daemon.
        command("proxy\nclear");
    }
    let bytes: u64 = ["thumbs", "proxies"]
        .iter()
        .flat_map(|dir| std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum();
    serde_json::json!({ "bytes": bytes }).to_string()
}

/// What the wallpaper is using right now. CPU is given as total ticks, so the
/// page works out a percentage from two readings.
fn resources() -> String {
    let stats = match IpcClient::send(&IpcRequest::Stats) {
        Ok(IpcResponse::Stats(s)) => s,
        Ok(_) => return serde_json::json!({ "message": "Restart motifd to see resources." }).to_string(),
        Err(e) => return serde_json::json!({ "message": format!("{e:#}") }).to_string(),
    };
    let smi = nvidia(&["pmon", "-c", "1", "-s", "um"]).unwrap_or_default();
    // Engine, its mpv and ffmpeg children, and this page's server.
    let mut pids = vec![stats.pid, std::process::id()];
    pids.extend(children(stats.pid));
    let processes: Vec<_> = pids.iter().filter_map(|&pid| process(pid, &smi)).collect();
    let card = nvidia(&[
        "--query-gpu=name,utilization.gpu,utilization.decoder,utilization.encoder,memory.used,memory.total,power.draw,temperature.gpu",
        "--format=csv,noheader,nounits",
    ])
    .and_then(|text| {
        let v: Vec<&str> = text.lines().next()?.split(", ").map(str::trim).collect();
        let n = |i: usize| v.get(i).and_then(|x| x.parse::<f32>().ok());
        Some(serde_json::json!({ "name": v.first()?, "gpu": n(1), "decoder": n(2), "encoder": n(3),
            "used": n(4), "total": n(5), "watts": n(6), "celsius": n(7) }))
    });
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    serde_json::json!({ "time": now.as_secs_f64(), "engine": stats.pid, "server": std::process::id(),
        "monitors": stats.monitors, "processes": processes, "card": card })
    .to_string()
}

fn nvidia(args: &[&str]) -> Option<String> {
    let out = Command::new("nvidia-smi").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(not(windows))]
fn children(pid: u32) -> Vec<u32> {
    let Ok(out) = Command::new("pgrep").args(["-P", &pid.to_string()]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout).split_whitespace().filter_map(|x| x.parse().ok()).collect()
}

#[cfg(not(windows))]
fn process(pid: u32, smi: &str) -> Option<serde_json::Value> {
    let read = |file: &str| std::fs::read_to_string(format!("/proc/{pid}/{file}")).ok();
    let stat = read("stat")?;
    // Fields after the name, which may itself hold spaces.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let ticks: u64 = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    // PSS shares library pages fairly between processes.
    let kilobytes = read("smaps_rollup")
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("Pss:")?.split_whitespace().next()?.parse::<u64>().ok()))
        .unwrap_or(0);
    Some(reading(pid, read("comm")?.trim(), ticks, kilobytes * 1024, smi))
}

/// One process's figures, with the GPU columns from `nvidia-smi pmon`.
fn reading(pid: u32, name: &str, ticks: u64, ram: u64, smi: &str) -> serde_json::Value {
    // gpu pid type sm mem enc dec jpg ofa fb ccpm command
    let gpu = smi.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|c| c.get(1) == Some(&pid.to_string().as_str()));
    let n = |i: usize| gpu.as_ref().and_then(|c| c.get(i)).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
    serde_json::json!({ "pid": pid, "name": name, "ticks": ticks, "ram": ram,
        "gpu": n(3), "encoder": n(5), "decoder": n(6), "vram": n(9) })
}

#[cfg(windows)]
fn children(pid: u32) -> Vec<u32> {
    let script = format!("(Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}').ProcessId");
    let Ok(out) = powershell(&script) else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout).split_whitespace().filter_map(|x| x.parse().ok()).collect()
}

/// CPU time is counted in hundredths of a second, as on Linux.
#[cfg(windows)]
fn process(pid: u32, smi: &str) -> Option<serde_json::Value> {
    let script = format!("$p = Get-Process -Id {pid} -ErrorAction Stop; '{{0}} {{1}} {{2}}' -f $p.ProcessName, [int64]($p.TotalProcessorTime.TotalMilliseconds / 10), $p.WorkingSet64");
    let out = powershell(&script).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fields = text.split_whitespace();
    let (name, ticks, ram) = (fields.next()?, fields.next()?.parse::<u64>().ok()?, fields.next()?.parse::<u64>().ok()?);
    Some(reading(pid, name, ticks, ram, smi))
}

/// False on GNOME while our extension is not reporting covered screens.
fn detector() -> String {
    let gnome = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("GNOME"));
    let reporting = std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|d| Path::new(&d).join("motifwall-covered").is_file());
    serde_json::json!({ "ok": !gnome || reporting }).to_string()
}

fn files(dir: &str) -> String {
    let dir = PathBuf::from(expand_home(dir));
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => return serde_json::json!({ "message": e.to_string() }).to_string(),
    };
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
    serde_json::json!({ "dir": dir.to_string_lossy(), "files": files, "dirs": dirs }).to_string()
}
