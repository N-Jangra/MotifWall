//! Cross-platform Local IPC between `motifd` (daemon) and `motifwall` (CLI / future UI).
//!   - Linux   : Unix socket `$XDG_RUNTIME_DIR/motifwall.sock`, for this user only
//!   - Windows : Localhost loopback IPC (`127.0.0.1:47821`)
//! Wire format: newline-delimited JSON (`IpcRequest` -> `IpcResponse`).

use crate::config::{
    BatteryPolicy, LayoutMode, MediaSourceSpec, PauseRule, TransitionStyle,
};
use crate::drivers::GpuChoice;
use crate::{Effect, Performance, AsciiSettings, ColorMode, FitMode, RampPreset, PALETTES};
use anyhow::{Context, Result};
use crate::config::PlaylistConfig;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;
// ... existing code ...
/// Partial shader-style update applied globally or to one specific monitor.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StylePatch {
    pub cell_width_px: Option<f32>,
    pub ramp: Option<RampPreset>,
    pub color_mode: Option<ColorMode>,
    pub palette_index: Option<usize>,
    pub fit_mode: Option<FitMode>,
    pub edge_aware: Option<bool>,
    pub edge_threshold: Option<f32>,
    pub scanlines: Option<bool>,
    pub bloom_strength: Option<f32>,
    pub contrast: Option<f32>,
    pub brightness: Option<f32>,
    pub fps_cap: Option<u32>,
    pub effect: Option<Effect>,
    pub plain_video: Option<bool>,
    #[serde(default)]
    pub still: Option<bool>,
    pub enabled: Option<bool>,
    /// A font file for ASCII art; empty for the system's monospace font.
    #[serde(default)]
    pub font_path: Option<String>,
    /// `(name, value)` pairs for `Filters::set`.
    #[serde(default)]
    pub filters: Vec<(String, String)>,
}

impl StylePatch {
    /// Applies every present field onto `target`.
    pub fn apply_to(&self, target: &mut AsciiSettings) {
        if let Some(path) = &self.font_path {
            target.font_path = (!path.is_empty()).then(|| path.clone());
        }
        if let Some(v) = self.cell_width_px {
            target.cell_width_px = v.clamp(4.0, 48.0);
        }
        if let Some(ref v) = self.ramp {
            target.ramp = v.clone();
        }
        if let Some(v) = self.color_mode {
            target.color_mode = v;
        }
        if let Some(v) = self.palette_index {
            target.palette_index = v % PALETTES.len();
        }
        if let Some(v) = self.fit_mode {
            target.fit_mode = v;
        }
        if let Some(v) = self.edge_aware {
            target.edge_aware = v;
        }
        if let Some(v) = self.edge_threshold {
            target.edge_threshold = v.clamp(0.05, 0.80);
        }
        if let Some(v) = self.scanlines {
            target.scanlines = v;
        }
        if let Some(v) = self.bloom_strength {
            target.bloom_strength = v.clamp(0.0, 1.2);
        }
        if let Some(v) = self.contrast {
            target.contrast = v.clamp(0.4, 2.5);
        }
        if let Some(v) = self.brightness {
            target.brightness = v.clamp(0.2, 2.2);
        }
        if let Some(v) = self.effect {
            target.effect = v;
        }
        for (name, value) in &self.filters {
            // The CLI has already rejected bad values.
            let _ = target.filters.set(name, value);
        }
        if let Some(v) = self.enabled {
            target.enabled = v;
        }
        if let Some(v) = self.still {
            target.still = v;
        }
        if let Some(v) = self.plain_video {
            target.plain_video = v;
        }
        if let Some(v) = self.fps_cap {
            target.fps_cap = v.clamp(10, 60);
        }
    }
}

/// Command sent from `motifwall` CLI (or future UI) to `motifd`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    GetStatus,
    ListMonitors,
    SetMedia {
        /// `Some(id)` switches to Independent layout for that monitor; `None` updates shared source.
        monitor: Option<String>,
        /// Optional explicit layout override (`independent` / `clone` / `span`).
        layout: Option<LayoutMode>,
        source: MediaSourceSpec,
        /// Optional GPU transition override when changing wallpapers.
        #[serde(default)]
        transition: Option<TransitionStyle>,
    },
    SetLayout {
        layout: LayoutMode,
    },
    SetPaused {
        monitor: Option<String>,
        paused: bool,
    },
    TogglePaused {
        monitor: Option<String>,
    },
    PatchStyle {
        monitor: Option<String>,
        patch: StylePatch,
    },
    ApplyPreset {
        monitor: Option<String>,
        preset: String,
    },
    NextWallpaper {
        monitor: Option<String>,
        #[serde(default)]
        transition: Option<TransitionStyle>,
    },
    PrevWallpaper {
        monitor: Option<String>,
        #[serde(default)]
        transition: Option<TransitionStyle>,
    },
    ConfigurePlaylist {
        monitor: Option<String>,
        enabled: Option<bool>,
        add_folder: Option<String>,
        clear_folders: bool,
        interval_secs: Option<u64>,
        shuffle: Option<bool>,
        transition: Option<TransitionStyle>,
        transition_secs: Option<f32>,
        #[serde(default)]
        remove_folder: Option<String>,
        #[serde(default)]
        day_night: Option<bool>,
        #[serde(default)]
        day_start_hour: Option<u8>,
        #[serde(default)]
        night_start_hour: Option<u8>,
        /// A file or folder for the day; empty for none.
        #[serde(default)]
        day_source: Option<String>,
        #[serde(default)]
        night_source: Option<String>,
    },
    ConfigureSmartPause {
        rule: Option<PauseRule>,
        battery: Option<BatteryPolicy>,
        pause_on_maximized: Option<bool>,
    },
    SetPerformance {
        mode: Performance,
    },
    SetGpu {
        gpu: GpuChoice,
    },
    SetBackups {
        on: bool,
    },
    ProxyStatus,
    ClearProxyCache,
    /// Frame rates and decoders, for the resources page.
    Stats,
    ReloadConfig,
    SaveConfig,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyStats {
    pub enabled: bool,
    pub cache_dir: String,
    pub cached_files: usize,
    pub total_bytes: u64,
    pub active_jobs: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorStats {
    pub id: String,
    /// `mpv`, `motifd` or `off`.
    pub drawn_by: String,
    /// The process drawing only this screen, if there is one.
    pub pid: Option<u32>,
    pub fps: f32,
    pub paused: bool,
    pub codec: String,
    /// `none` when the processor decodes.
    pub decoder: String,
    pub width: u32,
    pub height: u32,
    pub dropped: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStats {
    pub pid: u32,
    pub monitors: Vec<MonitorStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorStatus {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub is_primary: bool,
    pub source: String,
    pub is_static: bool,
    pub paused: bool,
    pub auto_paused: bool,
    pub auto_pause_reason: Option<String>,
    pub cell_width_px: f32,
    pub ramp: String,
    pub color_mode: String,
    pub bloom_strength: f32,
    pub settings: AsciiSettings,
    /// This screen's saved playlist: its own, or the shared one.
    #[serde(default)]
    pub playlist: PlaylistConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub backend: String,
    pub layout: LayoutMode,
    pub global_paused: bool,
    pub on_battery: bool,
    pub smart_pause_rule: String,
    pub battery_policy: String,
    pub playlist_enabled: bool,
    /// The saved playlist shared by all screens, for the control page.
    #[serde(default)]
    pub playlist: PlaylistConfig,
    pub playlist_items: usize,
    pub playlist_transition: String,
    pub transition_secs: f32,
    pub pause_on_maximized: bool,
    pub performance: Performance,
    #[serde(default)]
    pub gpu: GpuChoice,
    #[serde(default)]
    pub backups: bool,
    pub config_path: String,
    pub active_decoders: usize,
    pub proxy: ProxyStats,
    pub monitors: Vec<MonitorStatus>,
}

/// Response returned from `motifd` to the CLI client.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok { message: String },
    Status(DaemonStatus),
    Proxy(ProxyStats),
    Stats(DaemonStats),
    Error { message: String },
}

/// Where `motifd` listens: a socket only this user can open. `MOTIFWALL_SOCKET`
/// lets a second daemon (the benchmark) run alongside.
#[cfg(unix)]
fn ipc_addr() -> String {
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    set("MOTIFWALL_SOCKET")
        .or_else(|| set("XDG_RUNTIME_DIR").map(|d| d.join("motifwall.sock")))
        // Not /tmp, where another user could take the name first.
        .unwrap_or_else(|| set("HOME").unwrap_or_default().join(".cache/motifwall/motifd.sock"))
        .to_string_lossy()
        .into_owned()
}

/// Windows has no such socket here, so the loopback network is used.
#[cfg(not(unix))]
fn ipc_addr() -> String {
    let port = std::env::var("MOTIFWALL_PORT").ok().and_then(|p| p.parse().ok());
    format!("127.0.0.1:{}", port.unwrap_or(47821u16))
}

pub fn ipc_endpoint_label() -> String {
    ipc_addr()
}

#[cfg(unix)]
type Listener = std::os::unix::net::UnixListener;
#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type Listener = std::net::TcpListener;
#[cfg(not(unix))]
type Stream = std::net::TcpStream;

#[cfg(unix)]
fn listen(address: &str) -> std::io::Result<Listener> {
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let path = std::path::Path::new(address);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // A socket nobody answers was left by a daemon that was killed.
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        if Stream::connect(path).is_ok() {
            return Err(Error::new(ErrorKind::AddrInUse, "motifd is already running"));
        }
        std::fs::remove_file(path)?;
    }
    let listener = Listener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(not(unix))]
fn listen(address: &str) -> std::io::Result<Listener> {
    Listener::bind(address)
}

pub struct IpcServer {
    listener: Listener,
}

impl IpcServer {
    pub fn bind() -> Result<Self> {
        let listener = listen(&ipc_addr())
            .with_context(|| format!("could not bind local IPC at {}", ipc_addr()))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener })
    }

    pub fn poll<F>(&self, mut handler: F)
    where
        F: FnMut(IpcRequest) -> IpcResponse,
    {
        loop {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut line = String::new();
                    let result = BufReader::new(&mut stream).read_line(&mut line);
                    let response = match result {
                        Ok(_) => match serde_json::from_str::<IpcRequest>(&line) {
                            Ok(request) => handler(request),
                            Err(error) => IpcResponse::Error { message: error.to_string() },
                        },
                        Err(error) => IpcResponse::Error { message: error.to_string() },
                    };
                    if let Ok(mut payload) = serde_json::to_vec(&response) {
                        payload.push(b'\n');
                        let _ = stream.write_all(&payload);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }
}

pub struct IpcClient;

impl IpcClient {
    pub fn send(request: &IpcRequest) -> Result<IpcResponse> {
        let mut stream = Stream::connect(ipc_addr())
            .with_context(|| format!("could not connect to motifd IPC at {}", ipc_addr()))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut payload = serde_json::to_vec(request)?;
        payload.push(b'\n');
        stream.write_all(&payload)?;
        let mut response = String::new();
        BufReader::new(stream).read_line(&mut response)?;
        serde_json::from_str(&response).context("invalid response from motifd")
    }
}

#[cfg(all(test, unix))]
mod socket_tests {
    use super::{listen, Stream};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_socket_is_private_single_and_replaced_when_stale() {
        let path = std::env::temp_dir().join(format!("motifwall-sock-{}", std::process::id()));
        let address = path.to_str().unwrap();
        let first = listen(address).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(listen(address).is_err(), "a second daemon must not take over");
        assert!(Stream::connect(&path).is_ok());
        drop(first);
        assert!(listen(address).is_ok());
        std::fs::remove_file(path).unwrap();
    }
}
