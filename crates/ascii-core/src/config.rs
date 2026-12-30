//! Persistent multi-monitor daemon configuration (`config.toml`) for Sprints 3, 4 & 5.

use crate::drivers::GpuChoice;
use crate::AsciiSettings;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Multi-monitor layout strategy managed by `motifd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutMode {
    Independent,
    Clone,
    Span,
}

impl Default for LayoutMode {
    fn default() -> Self {
        Self::Clone
    }
}

impl LayoutMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "independent" => Some(Self::Independent),
            "clone" => Some(Self::Clone),
            "span" => Some(Self::Span),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self { Self::Independent => "independent", Self::Clone => "clone", Self::Span => "span" }
    }
}

/// Media source selected for one monitor or for the shared layout source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaSourceSpec {
    Procedural,
    File(String),
}

impl Default for MediaSourceSpec {
    fn default() -> Self {
        Self::Procedural
    }
}

impl MediaSourceSpec {
    pub fn display_label(&self) -> String {
        match self {
            Self::Procedural => "procedural-demo".to_string(),
            Self::File(p) => p.clone(),
        }
    }

    pub fn source_key(&self) -> String {
        match self {
            Self::Procedural => "procedural".to_string(),
            Self::File(path) => format!("file:{}", Path::new(path).canonicalize().unwrap_or_else(|_| PathBuf::from(path)).display()),
        }
    }
}

/// GPU wallpaper transition style used during automatic or manual wallpaper changes (Sprint 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u32)]
pub enum TransitionStyle {
    None = 0,
    Crossfade = 1,
    MatrixCascade = 2,
    GlitchScramble = 3,
    Wipe = 4,
    Iris = 5,
    Dissolve = 6,
    Blinds = 7,
}

impl Default for TransitionStyle {
    fn default() -> Self {
        Self::MatrixCascade
    }
}

impl TransitionStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Crossfade => "crossfade",
            Self::MatrixCascade => "matrix",
            Self::GlitchScramble => "glitch",
            Self::Wipe => "wipe",
            Self::Iris => "iris",
            Self::Dissolve => "dissolve",
            Self::Blinds => "blinds",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "none" | "off" | "instant" => Some(Self::None),
            "crossfade" | "fade" | "blend" => Some(Self::Crossfade),
            "matrix" | "cascade" | "matrixcascade" | "rain" => Some(Self::MatrixCascade),
            "glitch" | "scramble" | "glitchscramble" => Some(Self::GlitchScramble),
            "wipe" => Some(Self::Wipe),
            "iris" => Some(Self::Iris),
            "dissolve" => Some(Self::Dissolve),
            "blinds" => Some(Self::Blinds),
            _ => None,
        }
    }
}

/// Which resources video playback may use. Drawing is always on the GPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Performance {
    /// CPU decodes ASCII clips once; the frames are kept on disk.
    #[default]
    Balanced,
    /// GPU decodes ASCII clips once; the frames are kept on disk.
    GpuDisk,
    /// GPU decodes as the video plays; nothing is kept.
    Gpu,
    /// CPU decodes; video is kept in RAM.
    Memory,
    /// GPU decodes; video is kept in RAM.
    GpuRam,
    /// GPU decodes, frames pass through RAM to the CPU.
    All,
}

impl Performance {
    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::GpuDisk => "gpu-disk",
            Self::Gpu => "gpu",
            Self::Memory => "memory",
            Self::GpuRam => "gpu-ram",
            Self::All => "all",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "balanced" => Some(Self::Balanced),
            "gpu" => Some(Self::Gpu),
            "gpu-disk" => Some(Self::GpuDisk),
            "memory" | "ram" | "cpu" | "cpu-ram" => Some(Self::Memory),
            "gpu-ram" => Some(Self::GpuRam),
            "all" | "cpu-gpu-ram" => Some(Self::All),
            _ => None,
        }
    }

    /// Whether the graphics card may decode video for ASCII or stretched screens.
    pub fn gpu_decodes(self) -> bool {
        matches!(self, Self::GpuDisk | Self::Gpu | Self::GpuRam | Self::All)
    }

    /// Whether decoded ASCII frames are saved, so that a clip is decoded once.
    pub fn saves_frames(self) -> bool {
        matches!(self, Self::Balanced | Self::GpuDisk)
    }

    /// Whether decoded video is held in RAM.
    pub fn uses_ram(self) -> bool {
        matches!(self, Self::Memory | Self::GpuRam | Self::All)
    }
}

/// Smart Auto-Pause occlusion rule when fullscreen or maximized windows cover a monitor (Sprint 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PauseRule {
    /// Never auto-pause based on windows.
    Disabled,
    /// Pause ONLY the individual monitor covered by a fullscreen or maximized window.
    PerMonitor,
    /// Pause ALL monitors whenever ANY fullscreen application/game is active.
    PauseAllOnFullscreen,
}

impl Default for PauseRule {
    fn default() -> Self {
        Self::PerMonitor
    }
}

impl PauseRule {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::PerMonitor => "per-monitor",
            Self::PauseAllOnFullscreen => "pause-all-on-fullscreen",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "disabled" | "off" | "none" => Some(Self::Disabled),
            "per-monitor" | "permonitor" | "monitor" => Some(Self::PerMonitor),
            "pause-all" | "pause-all-on-fullscreen" | "all" | "fullscreen" => {
                Some(Self::PauseAllOnFullscreen)
            }
            _ => None,
        }
    }
}

/// Behavior when running on laptop battery power (Sprint 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "fps", rename_all = "kebab-case")]
pub enum BatteryPolicy {
    KeepRunning,
    PauseOnBattery,
    LowFps(u32),
}

impl Default for BatteryPolicy {
    fn default() -> Self {
        Self::LowFps(15)
    }
}

impl BatteryPolicy {
    pub fn label(self) -> String {
        match self {
            Self::KeepRunning => "keep-running".to_string(),
            Self::PauseOnBattery => "pause-on-battery".to_string(),
            Self::LowFps(fps) => format!("low-fps:{fps}"),
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let low = raw.to_ascii_lowercase();
        if let Some(fps_str) = low.strip_prefix("low-fps:") {
            let fps = fps_str.parse::<u32>().ok()?.clamp(5, 30);
            return Some(Self::LowFps(fps));
        }
        match low.as_str() {
            "keep" | "keep-running" | "off" => Some(Self::KeepRunning),
            "pause" | "pause-on-battery" => Some(Self::PauseOnBattery),
            "low-fps" | "throttle" => Some(Self::LowFps(15)),
            _ => None,
        }
    }
}

/// Smart auto-pause & power guard settings (Sprint 4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartPauseConfig {
    #[serde(default)]
    pub rule: PauseRule,
    #[serde(default)]
    pub battery: BatteryPolicy,
    /// Also pause on maximized desktop windows (not just exclusive fullscreen).
    #[serde(default = "default_true")]
    pub pause_on_maximized: bool,
    /// Poll interval in milliseconds for OS occlusion & power checks.
    #[serde(default = "default_poll_ms")]
    pub poll_interval_ms: u64,
}

fn default_true() -> bool {
    true
}
fn default_poll_ms() -> u64 {
    600
}

impl Default for SmartPauseConfig {
    fn default() -> Self {
        Self {
            rule: PauseRule::PerMonitor,
            battery: BatteryPolicy::LowFps(15),
            pause_on_maximized: true,
            poll_interval_ms: 600,
        }
    }
}

/// Automatic wallpaper changer / folder watcher / day-night schedule config (Sprint 4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Directories scanned automatically for videos, GIFs, and static images.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Explicit media files in the playlist.
    #[serde(default)]
    pub items: Vec<String>,
    /// Rotation interval in seconds (default 15 minutes = 900s).
    #[serde(default = "default_interval_secs")]
    pub interval_secs: u64,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub transition: TransitionStyle,
    /// GPU transition duration in seconds (default 1.5s).
    #[serde(default = "default_transition_secs")]
    pub transition_secs: f32,
    /// Optional time-of-day Day/Night playlist splitting.
    #[serde(default)]
    pub day_night_enabled: bool,
    #[serde(default = "default_day_hour")]
    pub day_start_hour: u8,
    #[serde(default = "default_night_hour")]
    pub night_start_hour: u8,
    #[serde(default)]
    pub day_items: Vec<String>,
    #[serde(default)]
    pub night_items: Vec<String>,
}

fn default_interval_secs() -> u64 {
    900
}
fn default_transition_secs() -> f32 {
    1.5
}
fn default_day_hour() -> u8 {
    7
}
fn default_night_hour() -> u8 {
    19
}

impl Default for PlaylistConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            folders: Vec::new(),
            items: Vec::new(),
            interval_secs: 900,
            shuffle: false,
            transition: TransitionStyle::MatrixCascade,
            transition_secs: 1.5,
            day_night_enabled: false,
            day_start_hour: 7,
            night_start_hour: 19,
            day_items: Vec::new(),
            night_items: Vec::new(),
        }
    }
}

/// Smart 480p Proxy Cache configuration for heavy 4K/1440p clips (Sprint 5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Videos wider than this threshold automatically trigger a background 480p proxy transcode.
    #[serde(default = "default_proxy_trigger_w")]
    pub trigger_width: u32,
    /// Maximum proxy width (height maintains aspect ratio, even-aligned).
    #[serde(default = "default_proxy_max_w")]
    pub max_width: u32,
    /// Optional custom proxy cache directory. Defaults to `~/.cache/motifwall/proxies`.
    #[serde(default)]
    pub cache_dir: Option<String>,
}

fn default_proxy_trigger_w() -> u32 {
    1280
}
fn default_proxy_max_w() -> u32 {
    640
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger_width: 1280,
            max_width: 640,
            cache_dir: None,
        }
    }
}

impl ProxyConfig {
    pub fn resolved_cache_dir(&self) -> PathBuf {
        if let Some(ref custom) = self.cache_dir {
            if !custom.is_empty() {
                return PathBuf::from(custom);
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(local) = std::env::var("LOCALAPPDATA") {
                return PathBuf::from(local).join("motifwall").join("proxies");
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
                if !xdg.is_empty() {
                    return PathBuf::from(xdg).join("motifwall").join("proxies");
                }
            }
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home)
                    .join(".cache")
                    .join("motifwall")
                    .join("proxies");
            }
        }
        PathBuf::from("motifwall-proxies")
    }
}

/// Per-monitor wallpaper state persisted in `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorConfig {
    #[serde(default)]
    pub source: MediaSourceSpec,
    #[serde(default)]
    pub settings: AsciiSettings,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub playlist: Option<PlaylistConfig>,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            source: MediaSourceSpec::Procedural,
            settings: AsciiSettings::default(),
            paused: false,
            playlist: None,
        }
    }
}

/// Root configuration file for `motifd` (`~/.config/motifwall/config.toml` or `%APPDATA%\motifwall\config.toml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default)]
    pub performance: Performance,
    #[serde(default)]
    pub gpu: GpuChoice,
    /// Keep a copy of the old settings when they are changed.
    #[serde(default)]
    pub backups: bool,
    #[serde(default)]
    pub layout: LayoutMode,
    #[serde(default)]
    pub shared_source: MediaSourceSpec,
    #[serde(default)]
    pub shared_settings: AsciiSettings,
    #[serde(default)]
    pub global_paused: bool,
    #[serde(default)]
    pub smart_pause: SmartPauseConfig,
    #[serde(default)]
    pub playlist: PlaylistConfig,
    #[serde(default)]
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub monitors: BTreeMap<String, MonitorConfig>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            performance: Performance::default(),
            gpu: GpuChoice::default(),
            backups: false,
            layout: LayoutMode::Clone,
            shared_source: MediaSourceSpec::Procedural,
            shared_settings: AsciiSettings::default(),
            global_paused: false,
            smart_pause: SmartPauseConfig::default(),
            playlist: PlaylistConfig::default(),
            proxy: ProxyConfig::default(),
            monitors: BTreeMap::new(),
        }
    }
}

impl DaemonConfig {
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "windows")]
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("motifwall").join("config.toml");
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("motifwall").join("config.toml")
    }

    pub fn effective_source(&self, monitor: &str) -> MediaSourceSpec {
        if self.layout == LayoutMode::Independent {
            self.monitors.get(monitor).map(|m| m.source.clone()).unwrap_or_else(|| self.shared_source.clone())
        } else { self.shared_source.clone() }
    }

    pub fn effective_settings(&self, monitor: &str) -> AsciiSettings {
        if self.layout == LayoutMode::Independent {
            self.monitors.get(monitor).map(|m| m.settings.clone()).unwrap_or_else(|| self.shared_settings.clone())
        } else { self.shared_settings.clone() }
    }

    pub fn effective_paused(&self, monitor: &str) -> bool {
        self.global_paused || (self.layout == LayoutMode::Independent && self.monitors.get(monitor).map(|m| m.paused).unwrap_or(false))
    }

    pub fn load_or_default(path: &Path) -> Result<Self> {
        if !path.exists() { return Ok(Self::default()); }
        let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {} as JSON config", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic(path, &serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }
}

/// Replaces a file in one step, so that losing power cannot leave half of it.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // A link to a settings file kept elsewhere stays a link.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let temporary = path.with_extension("tmp");
    let mut file = fs::File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, &path)
}
