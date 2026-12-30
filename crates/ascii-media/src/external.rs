//! Original-video wallpapers: `mpv` decodes and draws straight into our window,
//! so frames never pass through this process. Web pages are drawn the same way,
//! by WebKit.

use ascii_core::drivers::GpuChoice;
use anyhow::{Context, Result};
use crate::shader;
use crate::video::is_web;
use ascii_core::{Filters, FitMode, Performance};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct ExternalSpec {
    pub path: PathBuf,
    pub window: u32,
    pub fit: FitMode,
    pub fps: u32,
    pub performance: Performance,
    /// No look or effect is asked for, so the lighter video output will do.
    pub plain: bool,
}

/// Whether `filters` ask for nothing that only the full renderer can draw.
/// Brightness and speed are fine either way, and banding removal is given up.
pub fn plain_filters(f: &Filters) -> bool {
    f.contrast == 0
        && f.saturation == 0
        && f.gamma == 0
        && f.hue == 0
        && [f.sharpen, f.blur, f.vignette, f.grain, f.pixelate] == [0; 5]
        && f.look == Filters::default().look
        && f.upscaler == Filters::default().upscaler
}

/// NVIDIA's VDPAU takes less than half the memory of the other outputs.
fn light(spec: &ExternalSpec) -> bool {
    cfg!(target_os = "linux")
        && spec.plain
        && matches!(spec.performance, Performance::Balanced | Performance::GpuDisk | Performance::Gpu)
        && Path::new("/proc/driver/nvidia").exists()
        && !(ascii_core::drivers::gpu_choice() == GpuChoice::Integrated && ascii_core::drivers::hybrid())
        && crate::video::is_video(&spec.path)
}

pub struct ExternalPlayer {
    child: Child,
    socket: PathBuf,
    paused: bool,
    /// What mpv is showing now.
    filters: Filters,
    pub spec: ExternalSpec,
}

/// The helper that shows a web page; needs `python3-gi` and WebKitGTK.
const WEB_HELPER: &str = include_str!("web_wallpaper.py");

/// Signals a web helper and the processes WebKit started for it.
fn signal(child: &Child, signal: &str) -> bool {
    Command::new("kill")
        .args([signal, "--", &format!("-{}", child.id())])
        .status()
        .is_ok_and(|s| s.success())
}

fn start_web(spec: &ExternalSpec) -> Result<Child> {
    let mut command = Command::new("python3");
    command
        .args(["-I", "-c", WEB_HELPER])
        .arg(format!("--wid={}", spec.window))
        .arg(format!("--fps={}", spec.fps))
        .arg("--")
        .arg(&spec.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .envs(ascii_core::drivers::offload_env().iter().copied());
    // Its own group, so that pausing and stopping reach all of it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.spawn().context("starting the web page helper (is python3 installed?)")
}

impl ExternalPlayer {
    pub fn start(spec: ExternalSpec, filters: &Filters) -> Result<Self> {
        if is_web(&spec.path) {
            let child = start_web(&spec)?;
            let socket = PathBuf::new();
            return Ok(Self { child, socket, paused: false, filters: filters.clone(), spec });
        }
        let socket = socket_path(&format!("motifwall-mpv-{}-{}", std::process::id(), spec.window));
        let fit = match spec.fit {
            FitMode::Fill => "--panscan=1.0",
            FitMode::Fit => "--panscan=0.0",
            FitMode::Stretch => "--keepaspect=no",
        };
        // Drops frames above the chosen rate, sparing the GPU. Never for a
        // still picture: the filter swallows its only frame and mpv quits.
        let light = light(&spec);
        let rate = crate::video::is_video(&spec.path)
            .then(|| format!("--vf=lavfi=[fps='min({},source_fps)']", spec.fps));
        // Only the driver for this computer's card: about 70 MB less per screen.
        let drivers = ascii_core::drivers::player_drivers()
            .filter(|_| std::env::var_os(ascii_core::drivers::DRIVERS).is_none());
        let child = Command::new("mpv")
            .envs(drivers.map(|names| (ascii_core::drivers::DRIVERS, names)))
            .envs(ascii_core::drivers::offload_env().iter().copied())
            // Under Wayland mpv would open its own window and ignore `--wid`.
            // (Elsewhere the variable is simply not set.)
            .env_remove("WAYLAND_DISPLAY")
            .arg(format!("--wid={}", spec.window))
            .args(["--no-config", "--no-terminal", "--no-audio", "--profile=fast"])
            .args(["--loop-file=inf", "--image-display-duration=inf"])
            .args(resources(spec.performance))
            // Later options win; the others are what is tried if VDPAU fails.
            .args(light.then_some(["--vo=vdpau,gpu-next,gpu", "--hwdec=vdpau,auto-safe"]).into_iter().flatten())
            .args(["--no-osc", "--osd-level=0", "--no-input-default-bindings"])
            .args(["--input-vo-keyboard=no", "--cursor-autohide=no", "--stop-screensaver=no"])
            .arg(fit)
            // After `--profile=fast`, so these win over it.
            .args(properties(filters, spec.window).iter().map(|(name, value)| format!("--{name}={value}")))
            .args(rate)
            .arg(format!("--input-ipc-server={}", socket.display()))
            .arg("--")
            .arg(&spec.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("starting mpv (is it installed?)")?;
        Ok(Self { child, socket, paused: false, filters: filters.clone(), spec })
    }

    /// Cheap to call every tick. Retries until mpv has opened its socket.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        if is_web(&self.spec.path) {
            if signal(&self.child, if paused { "-STOP" } else { "-CONT" }) {
                self.paused = paused;
            }
            return;
        }
        let command = format!("{{\"command\":[\"set_property\",\"pause\",{paused}]}}\n");
        if send(&self.socket, &command).is_ok() {
            self.paused = paused;
        }
    }

    /// Changes filters on the running video. Call until it sticks: mpv may
    /// not have opened its socket yet.
    pub fn set_filters(&mut self, filters: &Filters) {
        if self.filters == *filters || is_web(&self.spec.path) {
            return;
        }
        let commands: String = properties(filters, self.spec.window)
            .iter()
            .map(|(name, value)| {
                let value = value.replace('\\', "\\\\").replace('"', "\\\"");
                format!("{{\"command\":[\"set_property_string\",\"{name}\",\"{value}\"]}}\n")
            })
            .collect();
        if send(&self.socket, &commands).is_ok() {
            self.filters = filters.clone();
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Current values of mpv properties; `null` for any it cannot give.
    pub fn query(&self, names: &[&str]) -> Vec<serde_json::Value> {
        query(&self.socket, names).unwrap_or_else(|_| vec![serde_json::Value::Null; names.len()])
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for ExternalPlayer {
    fn drop(&mut self) {
        // Only while it is ours: after `wait` the number may be reused.
        if is_web(&self.spec.path) && matches!(self.child.try_wait(), Ok(None)) {
            signal(&self.child, "-KILL");
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn query(socket: &Path, names: &[&str]) -> std::io::Result<Vec<serde_json::Value>> {
    let mut stream = connect(socket, Duration::from_millis(200))?;
    for (id, name) in names.iter().enumerate() {
        let command = serde_json::json!({ "command": ["get_property", name], "request_id": id + 1 });
        writeln!(stream, "{command}")?;
    }
    let mut values = vec![serde_json::Value::Null; names.len()];
    let mut left = names.len();
    let mut lines = BufReader::new(stream).lines();
    while left > 0 {
        let line = lines.next().ok_or(std::io::ErrorKind::UnexpectedEof)??;
        let reply: serde_json::Value = serde_json::from_str(&line)?;
        // Events carry no request_id of ours.
        let Some(id) = reply["request_id"].as_u64().filter(|id| *id > 0) else { continue };
        if let Some(slot) = values.get_mut(id as usize - 1) {
            *slot = reply["data"].clone();
            left -= 1;
        }
    }
    Ok(values)
}

/// Where `mpv` listens for commands.
#[cfg(not(windows))]
fn socket_path(name: &str) -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from).join(name)
}

#[cfg(windows)]
fn socket_path(name: &str) -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\{name}"))
}

#[cfg(not(windows))]
fn connect(socket: &Path, timeout: Duration) -> std::io::Result<std::os::unix::net::UnixStream> {
    let stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(timeout))?;
    Ok(stream)
}

/// A named pipe opens like a file. It has no read timeout; `mpv` replies at once.
#[cfg(windows)]
fn connect(socket: &Path, _timeout: Duration) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().read(true).write(true).open(socket)
}

/// How `mpv` decodes, and whether it keeps the looping file in RAM.
fn resources(mode: Performance) -> Vec<&'static str> {
    let decoder = match mode {
        Performance::Memory => "--hwdec=no",
        // The `-copy` decoders hand each frame back to the CPU's memory.
        Performance::All => "--hwdec=auto-copy-safe",
        _ => "--hwdec=auto-safe",
    };
    let mut args = vec![decoder];
    if mode.uses_ram() {
        args.extend(["--cache=yes", "--demuxer-max-bytes=512MiB", "--demuxer-max-back-bytes=512MiB"]);
    } else if mode == Performance::Gpu {
        args.push("--cache=no");
    }
    args
}

/// Sends newline-terminated commands and waits for one reply to each: mpv
/// drops the rest if the connection closes first.
fn send(socket: &Path, commands: &str) -> std::io::Result<()> {
    let mut stream = connect(socket, Duration::from_millis(500))?;
    stream.write_all(commands.as_bytes())?;
    let mut replies = BufReader::new(stream).lines();
    let mut left = commands.lines().count();
    while left > 0 {
        let line = replies.next().ok_or(std::io::ErrorKind::UnexpectedEof)??;
        // Event notices share the connection; only replies carry "error".
        if line.contains("\"error\"") {
            left -= 1;
        }
    }
    Ok(())
}

/// The filters as mpv properties.
fn properties(f: &Filters, window: u32) -> Vec<(&'static str, String)> {
    let scale = match f.upscaler.as_str() {
        "smooth" => "spline36",
        "sharp" => "ewa_lanczossharp",
        _ => "bilinear",
    };
    let yes = |on: bool| if on { "yes" } else { "no" }.to_string();
    vec![
        ("brightness", f.brightness.to_string()),
        ("contrast", f.contrast.to_string()),
        ("saturation", f.saturation.to_string()),
        ("gamma", f.gamma.to_string()),
        ("hue", f.hue.to_string()),
        ("speed", format!("{:.2}", f.speed as f32 / 100.0)),
        ("deband", yes(f.deband)),
        ("scale", scale.to_string()),
        ("glsl-shaders", shader_file(f, window).unwrap_or_default()),
    ]
}

/// Writes the effect shader. The name follows the content, so mpv reloads it.
fn shader_file(f: &Filters, window: u32) -> Option<String> {
    let source = shader::source(f)?;
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let path = dir.join(format!("motifwall-{window}-{:x}.glsl", hasher.finish()));
    std::fs::write(&path, source).ok()?;
    Some(path.to_string_lossy().into_owned())
}

pub fn available() -> bool {
    let program = format!("mpv{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&program).is_file()))
}
