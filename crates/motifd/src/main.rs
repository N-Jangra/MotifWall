//! `motifd` — Sprint 3 + 4 + 5 Headless Cross-Platform ASCII Wallpaper Daemon
//!
//! Features:
//!   - Runs headless behind desktop icons on Windows 10/11, Wayland (KDE Plasma 6 / Hyprland), and X11
//!   - Local IPC server controlled by `motifwall` CLI (and future Settings GUI)
//!   - 3 Multi-Monitor Layouts: Independent, Clone (1 shared decoder), Span (virtual canvas UV crop)
//!   - Sprint 4: Smart Auto-Pause (per-monitor fullscreen/maximized occlusion + laptop battery saver),
//!     Automatic Wallpaper Changer (folder watch + shuffle + Day/Night schedules),
//!     and real-time GPU Transitions (Crossfade, Matrix Cascade Wipe, Glitch Scramble)
//!   - Sprint 5: Braille/Katakana ramps, Curated Style Presets, Phosphor Bloom Post-FX,
//!     and Smart 480p Proxy Cache for 4K/1440p clips

use anyhow::{anyhow, Result};
use ascii_core::{
    ipc_endpoint_label, DaemonStats, MonitorStats, DaemonConfig, DaemonStatus, IpcRequest, IpcResponse, IpcServer, LayoutMode,
    MediaSourceSpec, MonitorConfig, MonitorStatus, PlaylistConfig, PlaylistScheduler,
    TransitionStyle, Effect, STYLE_PRESET_NAMES,
};
use ascii_media::{external, ExternalPlayer, ExternalSpec, MediaPool, SourceOptions};
use ascii_platform::{
    create_backend, monitor_span_uv, BackendPreference, PlatformEvent, SmartPauseGuard,
    WallpaperBackend,
};
use ascii_render::AsciiGpuContext;
use log::{error, info, warn};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// A video hidden or paused for this long gives up its decoder and cached clip.
const RELEASE_AFTER: Duration = Duration::from_secs(30);

struct DaemonArgs {
    config_path: PathBuf,
    backend_pref: BackendPreference,
}

fn parse_args() -> Result<DaemonArgs> {
    let mut args = std::env::args().skip(1);
    let mut config_path = DaemonConfig::default_path();
    let mut backend_pref = BackendPreference::Auto;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "motifd v0.6 — MotifWall Headless Multi-Monitor Wallpaper Daemon\n\n\
                     USAGE:\n  motifd [OPTIONS]\n\n\
                     OPTIONS:\n  \
                     --config <FILE>     Path to config.toml (default: {})\n  \
                     --backend <MODE>    auto | wayland | x11 | windows (default: auto)\n",
                    DaemonConfig::default_path().display()
                );
                std::process::exit(0);
            }
            "--config" => {
                config_path = PathBuf::from(
                    args.next()
                        .ok_or_else(|| anyhow!("--config requires a file path"))?,
                );
            }
            "--backend" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow!("--backend requires auto|wayland|x11|windows"))?;
                backend_pref = match val.to_ascii_lowercase().as_str() {
                    "auto" => BackendPreference::Auto,
                    "wayland" => BackendPreference::Wayland,
                    "x11" => BackendPreference::X11,
                    "windows" => BackendPreference::Windows,
                    other => return Err(anyhow!("Unknown backend '{other}'")),
                };
            }
            other => return Err(anyhow!("Unknown option '{other}'. Use --help for usage.")),
        }
    }

    Ok(DaemonArgs {
        config_path,
        backend_pref,
    })
}

/// Active GPU transition state blending an outgoing wallpaper into the new incoming one.
struct ActiveTransition {
    prev_source_key: String,
    style: TransitionStyle,
    started: Instant,
    duration_secs: f32,
}

impl ActiveTransition {
    fn progress(&self) -> f32 {
        (self.started.elapsed().as_secs_f32() / self.duration_secs.max(0.15)).clamp(0.0, 1.0)
    }

    fn is_done(&self) -> bool {
        self.progress() >= 1.0
    }
}

/// Starts the renderer with a surface on every monitor.
fn open_gpu(
    backend: &dyn WallpaperBackend,
    settings: &ascii_core::AsciiSettings,
) -> Result<AsciiGpuContext> {
    let monitors = backend.monitors().to_vec();
    let first = monitors
        .first()
        .ok_or_else(|| anyhow!("No monitor surfaces available"))?;
    let handles = backend
        .surface_handles(&first.id)
        .ok_or_else(|| anyhow!("Missing raw OS handles for monitor '{}'", first.id))?;
    // SAFETY: the backend's windows outlive the renderer (see `DaemonState`).
    let mut gpu = unsafe {
        AsciiGpuContext::new_with_initial_surface(
            first.id.clone(),
            handles.display,
            handles.window,
            first.width,
            first.height,
            settings,
        )?
    };
    for mon in monitors.iter().skip(1) {
        if let Some(handles) = backend.surface_handles(&mon.id) {
            unsafe {
                gpu.add_surface(
                    mon.id.clone(),
                    handles.display,
                    handles.window,
                    mon.width,
                    mon.height,
                )?;
            }
        }
    }
    Ok(gpu)
}

struct DaemonState {
    config_path: PathBuf,
    config: DaemonConfig,
    last_config_mtime: Option<SystemTime>,
    // Fields are dropped in this order: GPU surfaces must go before the
    // backend closes the X11 connection they draw on.
    /// Only there while a screen is drawn here, not by `mpv` or switched off.
    gpu: Option<AsciiGpuContext>,
    backend: Box<dyn WallpaperBackend>,
    media_pool: MediaPool,
    /// Monitors whose original video is drawn by `mpv` instead of by us.
    players: HashMap<String, ExternalPlayer>,
    /// What `mpv` last stopped on. We draw it ourselves until it changes.
    failed_players: HashMap<String, ExternalSpec>,
    smart_pause: SmartPauseGuard,
    playlists: PlaylistScheduler,
    transitions: HashMap<String, ActiveTransition>,
    dirty_monitors: HashSet<String>,
    shutdown_requested: bool,
    /// Frames drawn here per monitor since `counted_from`.
    frames: HashMap<String, u32>,
    counted_from: Instant,
}

impl DaemonState {
    fn start_transition(&mut self, monitor_id: &str, prev_key: String, style: TransitionStyle, duration: f32) {
        if style == TransitionStyle::None || duration <= 0.05 {
            self.transitions.remove(monitor_id);
            return;
        }
        self.transitions.insert(
            monitor_id.to_string(),
            ActiveTransition {
                prev_source_key: prev_key,
                style,
                started: Instant::now(),
                duration_secs: duration,
            },
        );
    }

    /// Switches to per-monitor control. Every monitor starts from what it is
    /// showing now, not from what it showed the last time it was independent.
    fn make_independent(&mut self) {
        if self.config.layout == LayoutMode::Independent {
            return;
        }
        for entry in self.config.monitors.values_mut() {
            entry.source = self.config.shared_source.clone();
            entry.settings = self.config.shared_settings.clone();
            entry.paused = false;
        }
        self.config.layout = LayoutMode::Independent;
    }

    fn source_options(&self, monitor_id: &str) -> SourceOptions {
        let settings = self.config.effective_settings(monitor_id);
        SourceOptions {
            fps: settings.fps_cap,
            plain: settings.plain_video,
            still: settings.still,
            performance: self.config.performance,
        }
    }

    fn media_key(&self, monitor_id: &str, source: &MediaSourceSpec) -> String {
        self.source_options(monitor_id).key(&source.source_key())
    }

    /// Off screens and `mpv` screens are not decoded or drawn here.
    fn draws(&self, monitor_id: &str) -> bool {
        self.config.effective_settings(monitor_id).enabled && !self.players.contains_key(monitor_id)
    }

    /// Plain video goes to `mpv` when it can draw the whole screen itself.
    fn external_spec(&self, monitor_id: &str, source: &MediaSourceSpec) -> Option<ExternalSpec> {
        let settings = self.config.effective_settings(monitor_id);
        let MediaSourceSpec::File(path) = source else {
            return None;
        };
        // A web page can only be shown by itself: not as characters, not stretched.
        let web = ascii_media::video::is_web(Path::new(path));
        if !web && (!settings.plain_video || settings.still || self.config.layout == LayoutMode::Span || !external::available()) {
            return None;
        }
        Some(ExternalSpec {
            path: path.into(),
            window: self.backend.window_id(monitor_id)?,
            fit: settings.fit_mode,
            fps: settings.fps_cap,
            performance: self.config.performance,
            plain: external::plain_filters(&settings.filters),
        })
    }

    /// Starts, keeps or stops the `mpv` of one monitor. True if it has one.
    fn sync_player(&mut self, monitor_id: &str, source: &MediaSourceSpec) -> bool {
        let Some(spec) = self.external_spec(monitor_id, source) else {
            self.players.remove(monitor_id);
            return false;
        };
        if self.failed_players.get(monitor_id) == Some(&spec) {
            self.players.remove(monitor_id);
            return false;
        }
        let filters = self.config.effective_settings(monitor_id).filters;
        if let Some(player) = self.players.get_mut(monitor_id) {
            if player.spec == spec && player.is_running() {
                player.set_filters(&filters);
                return true;
            }
        }
        self.players.remove(monitor_id);
        match ExternalPlayer::start(spec, &filters) {
            Ok(player) => {
                self.players.insert(monitor_id.to_string(), player);
                true
            }
            Err(e) => {
                warn!("{e:#}; drawing the video ourselves");
                false
            }
        }
    }

    /// Frame rates are averages since the previous call.
    fn stats(&mut self) -> DaemonStats {
        let seconds = self.counted_from.elapsed().as_secs_f32().max(0.001);
        let monitors = self
            .backend
            .monitors()
            .iter()
            .map(|mon| {
                let settings = self.config.effective_settings(&mon.id);
                let paused = self.config.effective_paused(&mon.id)
                    || self.smart_pause.snapshot().is_monitor_paused(&mon.id);
                let mut stats = MonitorStats {
                    id: mon.id.clone(),
                    drawn_by: "off".into(),
                    paused,
                    ..Default::default()
                };
                if !settings.enabled {
                    return stats;
                }
                if let Some(player) = self.players.get(&mon.id) {
                    let v = player.query(&[
                        "estimated-vf-fps",
                        "video-format",
                        "hwdec-current",
                        "width",
                        "height",
                        "frame-drop-count",
                    ]);
                    let web = ascii_media::video::is_web(&player.spec.path);
                    stats.drawn_by = if web { "webkit" } else { "mpv" }.into();
                    stats.pid = Some(player.pid());
                    stats.fps = if paused { 0.0 } else { v[0].as_f64().unwrap_or(0.0) as f32 };
                    stats.codec = v[1].as_str().unwrap_or_default().into();
                    stats.decoder = v[2].as_str().unwrap_or_default().into();
                    stats.width = v[3].as_u64().unwrap_or(0) as u32;
                    stats.height = v[4].as_u64().unwrap_or(0) as u32;
                    stats.dropped = v[5].as_u64().unwrap_or(0);
                } else {
                    let key = self.media_key(&mon.id, &self.config.effective_source(&mon.id));
                    stats.drawn_by = "motifd".into();
                    stats.fps = self.frames.get(&mon.id).copied().unwrap_or(0) as f32 / seconds;
                    stats.codec = if self.media_pool.is_static(&key) { "still" } else { "video" }.into();
                    if let Some(frame) = self.media_pool.latest_frame(&key) {
                        stats.width = frame.width;
                        stats.height = frame.height;
                    }
                }
                stats
            })
            .collect();
        self.frames.clear();
        self.counted_from = Instant::now();
        DaemonStats { pid: std::process::id(), monitors }
    }

    fn sync_all(&mut self) {
        // Another card: the renderer and the players start again on it.
        if ascii_core::drivers::saved_gpu_choice() != self.config.gpu {
            ascii_core::drivers::set_gpu_choice(self.config.gpu);
            self.gpu = None;
            self.players.clear();
            self.failed_players.clear();
            self.media_pool.retain_only(&HashSet::new());
        }
        let monitors = self.backend.monitors().to_vec();
        let bounds = self.backend.virtual_bounds();
        let mut active_source_keys: HashSet<String> = HashSet::new();

        // Keep outgoing transition sources alive until their GPU blend finishes
        for tr in self.transitions.values() {
            active_source_keys.insert(tr.prev_source_key.clone());
        }

        // First hand out the screens `mpv` draws, to see what is left for us.
        let mut ours = Vec::new();
        for mon in &monitors {
            if self.config.layout == LayoutMode::Independent
                && !self.config.monitors.contains_key(&mon.id)
            {
                self.config.monitors.insert(
                    mon.id.clone(),
                    MonitorConfig {
                        source: self.config.shared_source.clone(),
                        settings: self.config.shared_settings.clone(),
                        paused: false,
                        playlist: None,
                    },
                );
            }

            let source = self.config.effective_source(&mon.id);
            let settings = self.config.effective_settings(&mon.id);
            if let Err(e) = self.backend.set_visible(&mon.id, settings.enabled) {
                warn!("Could not show or hide '{}': {e}", mon.id);
            }
            if !settings.enabled || self.sync_player(&mon.id, &source) {
                if !settings.enabled {
                    self.players.remove(&mon.id);
                }
                self.transitions.remove(&mon.id);
                self.dirty_monitors.remove(&mon.id);
                continue;
            }
            ours.push((mon, source, settings));
        }

        if ours.is_empty() {
            self.gpu = None;
            self.transitions.clear();
            self.dirty_monitors.clear();
            self.media_pool.retain_only(&HashSet::new());
            return;
        }
        if self.gpu.is_none() {
            match open_gpu(self.backend.as_ref(), &self.config.shared_settings) {
                Ok(gpu) => self.gpu = Some(gpu),
                Err(e) => {
                    error!("Could not start the renderer: {e:#}");
                    return;
                }
            }
        }
        // Taken out for the loop, which also needs the rest of `self`.
        let Some(mut gpu) = self.gpu.take() else {
            return;
        };

        for (mon, source, settings) in ours {
            let key = self.media_key(&mon.id, &source);
            let options = self.source_options(&mon.id);
            active_source_keys.insert(key.clone());

            let prev_key = self
                .transitions
                .get(&mon.id)
                .map(|tr| tr.prev_source_key.clone());

            let file_path = match &source {
                MediaSourceSpec::Procedural => None,
                MediaSourceSpec::File(p) => Some(Path::new(p)),
            };

            let proxy_cfg = &self.config.proxy;
            if let Err(e) =
                self.media_pool
                    .ensure_source(&key, file_path, options, Some(proxy_cfg))
            {
                warn!(
                    "Failed opening '{}' for monitor '{}': {e}. Falling back to procedural demo.",
                    source.display_label(),
                    mon.id
                );
                let demo_key = options.key(&MediaSourceSpec::Procedural.source_key());
                let _ = self
                    .media_pool
                    .ensure_source(&demo_key, None, options, None);
                active_source_keys.insert(demo_key.clone());
                let _ = gpu.set_surface_binding_with_prev(
                    &mon.id,
                    &demo_key,
                    prev_key.as_deref(),
                    settings.ramp.as_str(),
                    settings.font_path.as_deref(),
                );
            } else {
                if let Err(e) = gpu.set_surface_binding_with_prev(
                    &mon.id,
                    &key,
                    prev_key.as_deref(),
                    settings.ramp.as_str(),
                    settings.font_path.as_deref(),
                ) {
                    warn!("Failed binding GPU surface for monitor '{}': {e}", mon.id);
                }
                if let Some(frame) = self.media_pool.latest_frame(&key) {
                    gpu.upload_source_frame(&key, frame.width, frame.height, &frame.rgba);
                }
            }

            if self.config.layout == LayoutMode::Span {
                let uv = monitor_span_uv(mon, bounds);
                gpu.set_surface_span(&mon.id, uv, Some((bounds.2, bounds.3)));
            } else {
                gpu.set_surface_span(&mon.id, [0.0, 0.0, 1.0, 1.0], None);
            }

            self.dirty_monitors.insert(mon.id.clone());
        }

        self.media_pool.retain_only(&active_source_keys);
        gpu.prune_unused_sources(&active_source_keys);
        self.gpu = Some(gpu);
    }

    fn persist_config(&mut self) {
        if let Err(e) = self.config.save(&self.config_path) {
            warn!("Could not persist {}: {e}", self.config_path.display());
        } else {
            self.last_config_mtime = read_mtime(&self.config_path);
        }
    }

    fn resolve_monitor_id(&self, query: &str) -> Option<String> {
        self.backend
            .monitors()
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(query) || m.name.eq_ignore_ascii_case(query))
            .map(|m| m.id.clone())
    }

    fn apply_media_change(
        &mut self,
        monitor_id: Option<String>,
        layout: Option<LayoutMode>,
        source: MediaSourceSpec,
        transition: Option<TransitionStyle>,
    ) -> Result<String> {
        if let MediaSourceSpec::File(ref p) = source {
            if !Path::new(p).exists() {
                return Err(anyhow!("Media file not found: {p}"));
            }
        }
        let tr_style = transition.unwrap_or(self.config.playlist.transition);
        let tr_dur = self.config.playlist.transition_secs;

        if let Some(mon_id) = monitor_id {
            let prev_key = self.media_key(&mon_id, &self.config.effective_source(&mon_id));
            let new_key = self.media_key(&mon_id, &source);
            match layout.unwrap_or(LayoutMode::Independent) {
                LayoutMode::Independent => self.make_independent(),
                other => self.config.layout = other,
            }
            let entry = self
                .config
                .monitors
                .entry(mon_id.clone())
                .or_insert_with(|| MonitorConfig {
                    source: self.config.shared_source.clone(),
                    settings: self.config.shared_settings.clone(),
                    paused: false,
                    playlist: None,
                });
            entry.source = source.clone();
            entry.paused = false;
            if prev_key != new_key {
                self.start_transition(&mon_id, prev_key, tr_style, tr_dur);
            }
            self.sync_all();
            self.persist_config();
            Ok(format!(
                "Set monitor '{}' to '{}' (layout: {}, transition: {})",
                mon_id,
                source.display_label(),
                self.config.layout.label(),
                tr_style.label()
            ))
        } else {
            let monitors = self.backend.monitors().to_vec();
            for m in &monitors {
                let new_key = self.media_key(&m.id, &source);
                let prev_key = self.media_key(&m.id, &self.config.effective_source(&m.id));
                if prev_key != new_key {
                    self.start_transition(&m.id, prev_key, tr_style, tr_dur);
                }
            }
            if let Some(l) = layout {
                self.config.layout = l;
            } else if self.config.layout == LayoutMode::Independent {
                self.config.layout = LayoutMode::Clone;
            }
            self.config.shared_source = source.clone();
            self.config.global_paused = false;
            self.sync_all();
            self.persist_config();
            Ok(format!(
                "Set shared wallpaper to '{}' (layout: {}, transition: {})",
                source.display_label(),
                self.config.layout.label(),
                tr_style.label()
            ))
        }
    }

    fn step_playlist(
        &mut self,
        monitor_query: Option<String>,
        delta: isize,
        transition: Option<TransitionStyle>,
    ) -> IpcResponse {
        if let Some(q) = monitor_query {
            let Some(mon_id) = self.resolve_monitor_id(&q) else {
                return IpcResponse::Error {
                    message: format!("Monitor '{q}' not found"),
                };
            };
            let pl_cfg = self
                .config
                .monitors
                .get(&mon_id)
                .and_then(|m| m.playlist.clone())
                .unwrap_or_else(|| self.config.playlist.clone());
            let Some(next_src) = self.playlists.step(&mon_id, &pl_cfg, delta) else {
                return IpcResponse::Error {
                    message: "Playlist is empty. Add a folder via `motifwall playlist --folder <DIR>`.".to_string(),
                };
            };
            let tr = transition.or(Some(pl_cfg.transition));
            match self.apply_media_change(Some(mon_id), Some(LayoutMode::Independent), next_src, tr) {
                Ok(msg) => IpcResponse::Ok { message: msg },
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        } else {
            let pl_cfg = self.config.playlist.clone();
            let Some(next_src) = self.playlists.step("__shared__", &pl_cfg, delta) else {
                return IpcResponse::Error {
                    message: "Shared playlist is empty. Add a folder via `motifwall playlist --folder <DIR>`.".to_string(),
                };
            };
            let tr = transition.or(Some(pl_cfg.transition));
            match self.apply_media_change(None, None, next_src, tr) {
                Ok(msg) => IpcResponse::Ok { message: msg },
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        }
    }

    fn build_status(&self) -> DaemonStatus {
        let occ = self.smart_pause.snapshot();
        let monitors = self
            .backend
            .monitors()
            .iter()
            .map(|m| {
                let src = self.config.effective_source(&m.id);
                let key = self.media_key(&m.id, &src);
                let settings = self.config.effective_settings(&m.id);
                MonitorStatus {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    width: m.width,
                    height: m.height,
                    x: m.x,
                    y: m.y,
                    is_primary: m.is_primary,
                    source: if self.draws(&m.id) { self.media_pool.label(&key) } else { src.display_label() },
                    is_static: self.draws(&m.id) && self.media_pool.is_static(&key),
                    paused: self.config.effective_paused(&m.id),
                    auto_paused: occ.is_monitor_paused(&m.id),
                    auto_pause_reason: occ.reason(&m.id),
                    cell_width_px: settings.cell_width_px,
                    ramp: settings.ramp.label().to_string(),
                    color_mode: settings.color_mode.label().to_string(),
                    bloom_strength: settings.bloom_strength,
                    settings,
                    playlist: self
                        .config
                        .monitors
                        .get(&m.id)
                        .and_then(|c| c.playlist.clone())
                        .unwrap_or_else(|| self.config.playlist.clone()),
                }
            })
            .collect();

        DaemonStatus {
            backend: self.backend.kind().label().to_string(),
            layout: self.config.layout,
            global_paused: self.config.global_paused,
            on_battery: occ.on_battery,
            smart_pause_rule: self.config.smart_pause.rule.label().to_string(),
            battery_policy: self.config.smart_pause.battery.label(),
            playlist_enabled: self.config.playlist.enabled,
            playlist: self.config.playlist.clone(),
            playlist_items: self.playlists.item_count("__shared__"),
            playlist_transition: self.config.playlist.transition.label().to_string(),
            transition_secs: self.config.playlist.transition_secs,
            pause_on_maximized: self.config.smart_pause.pause_on_maximized,
            performance: self.config.performance,
            gpu: self.config.gpu,
            backups: self.config.backups,
            config_path: self.config_path.to_string_lossy().to_string(),
            active_decoders: self.media_pool.active_decoder_count(),
            proxy: self.media_pool.cache_stats(&self.config.proxy),
            monitors,
        }
    }

    /// Runs a request, keeping a copy of the old settings if it changed them
    /// and backups are switched on.
    fn handle_ipc(&mut self, req: IpcRequest) -> IpcResponse {
        // A reload takes up a file that something else already wrote.
        let before = match req {
            IpcRequest::GetStatus | IpcRequest::ListMonitors | IpcRequest::Stats | IpcRequest::ReloadConfig => None,
            _ => std::fs::read(&self.config_path).ok(),
        };
        let response = self.answer(req);
        if let Some(before) = before.filter(|_| self.config.backups) {
            if std::fs::read(&self.config_path).is_ok_and(|now| now != before) {
                if let Err(e) = ascii_core::backup::keep(&self.config_path, &before, ascii_core::backup::GAP) {
                    warn!("Could not back up the settings: {e}");
                }
            }
        }
        response
    }

    fn answer(&mut self, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::GetStatus | IpcRequest::ListMonitors => {
                IpcResponse::Status(self.build_status())
            }
            IpcRequest::SetLayout { layout } => {
                match layout {
                    LayoutMode::Independent => self.make_independent(),
                    other => self.config.layout = other,
                }
                self.sync_all();
                self.persist_config();
                IpcResponse::Ok {
                    message: format!("Layout switched to '{}'", layout.label()),
                }
            }
            IpcRequest::SetMedia {
                monitor,
                layout,
                source,
                transition,
            } => {
                let mon_id = if let Some(ref q) = monitor {
                    match self.resolve_monitor_id(q) {
                        Some(id) => Some(id),
                        None => {
                            return IpcResponse::Error {
                                message: format!("Monitor '{q}' not found"),
                            }
                        }
                    }
                } else {
                    None
                };
                match self.apply_media_change(mon_id, layout, source, transition) {
                    Ok(msg) => IpcResponse::Ok { message: msg },
                    Err(e) => IpcResponse::Error {
                        message: e.to_string(),
                    },
                }
            }
            IpcRequest::SetPaused { monitor, paused } => {
                if let Some(mon_query) = monitor {
                    let Some(mon_id) = self.resolve_monitor_id(&mon_query) else {
                        return IpcResponse::Error {
                            message: format!("Monitor '{mon_query}' not found"),
                        };
                    };
                    self.make_independent();
                    let entry = self
                        .config
                        .monitors
                        .entry(mon_id.clone())
                        .or_insert_with(|| MonitorConfig {
                            source: self.config.shared_source.clone(),
                            settings: self.config.shared_settings.clone(),
                            paused,
                            playlist: None,
                        });
                    entry.paused = paused;
                    self.sync_all();
                    self.persist_config();
                    IpcResponse::Ok {
                        message: format!(
                            "Monitor '{}' {}",
                            mon_id,
                            if paused { "paused" } else { "resumed" }
                        ),
                    }
                } else {
                    self.config.global_paused = paused;
                    for m in self.backend.monitors() {
                        self.dirty_monitors.insert(m.id.clone());
                    }
                    self.persist_config();
                    IpcResponse::Ok {
                        message: if paused {
                            "All monitors paused (0% GPU idle)".to_string()
                        } else {
                            "All monitors resumed".to_string()
                        },
                    }
                }
            }
            IpcRequest::TogglePaused { monitor } => {
                let target_paused = if let Some(ref q) = monitor {
                    match self.resolve_monitor_id(q) {
                        Some(id) => !self.config.effective_paused(&id),
                        None => {
                            return IpcResponse::Error {
                                message: format!("Monitor '{q}' not found"),
                            }
                        }
                    }
                } else {
                    !self.config.global_paused
                };
                self.handle_ipc(IpcRequest::SetPaused {
                    monitor,
                    paused: target_paused,
                })
            }
            IpcRequest::PatchStyle { monitor, patch } => {
                if let Some(mon_query) = monitor {
                    let Some(mon_id) = self.resolve_monitor_id(&mon_query) else {
                        return IpcResponse::Error {
                            message: format!("Monitor '{mon_query}' not found"),
                        };
                    };
                    self.make_independent();
                    let entry = self
                        .config
                        .monitors
                        .entry(mon_id.clone())
                        .or_insert_with(|| MonitorConfig {
                            source: self.config.shared_source.clone(),
                            settings: self.config.shared_settings.clone(),
                            paused: false,
                            playlist: None,
                        });
                    patch.apply_to(&mut entry.settings);
                    self.sync_all();
                    self.persist_config();
                    IpcResponse::Ok {
                        message: format!("Updated ASCII style on monitor '{mon_id}'"),
                    }
                } else {
                    patch.apply_to(&mut self.config.shared_settings);
                    for entry in self.config.monitors.values_mut() {
                        patch.apply_to(&mut entry.settings);
                    }
                    self.sync_all();
                    self.persist_config();
                    IpcResponse::Ok {
                        message: "Updated ASCII style across all monitors".to_string(),
                    }
                }
            }
            IpcRequest::ApplyPreset { monitor, preset } => {
                if let Some(mon_query) = monitor {
                    let Some(mon_id) = self.resolve_monitor_id(&mon_query) else {
                        return IpcResponse::Error {
                            message: format!("Monitor '{mon_query}' not found"),
                        };
                    };
                    self.make_independent();
                    let entry = self
                        .config
                        .monitors
                        .entry(mon_id.clone())
                        .or_insert_with(|| MonitorConfig {
                            source: self.config.shared_source.clone(),
                            settings: self.config.shared_settings.clone(),
                            paused: false,
                            playlist: None,
                        });
                    if !entry.settings.apply_named_preset(&preset) {
                        return IpcResponse::Error {
                            message: format!(
                                "Unknown preset '{preset}'. Available: {}",
                                STYLE_PRESET_NAMES.join(", ")
                            ),
                        };
                    }
                    self.sync_all();
                    self.persist_config();
                    IpcResponse::Ok {
                        message: format!("Applied preset '{preset}' on monitor '{mon_id}'"),
                    }
                } else {
                    if !self.config.shared_settings.apply_named_preset(&preset) {
                        return IpcResponse::Error {
                            message: format!(
                                "Unknown preset '{preset}'. Available: {}",
                                STYLE_PRESET_NAMES.join(", ")
                            ),
                        };
                    }
                    for entry in self.config.monitors.values_mut() {
                        let _ = entry.settings.apply_named_preset(&preset);
                    }
                    self.sync_all();
                    self.persist_config();
                    IpcResponse::Ok {
                        message: format!("Applied preset '{preset}' across all monitors"),
                    }
                }
            }
            IpcRequest::NextWallpaper {
                monitor,
                transition,
            } => self.step_playlist(monitor, 1, transition),
            IpcRequest::PrevWallpaper {
                monitor,
                transition,
            } => self.step_playlist(monitor, -1, transition),
            IpcRequest::ConfigurePlaylist {
                monitor,
                enabled,
                add_folder,
                clear_folders,
                interval_secs,
                shuffle,
                transition,
                transition_secs,
                remove_folder,
                day_night,
                day_start_hour,
                night_start_hour,
                day_source,
                night_source,
            } => {
                let target_key;
                let pl_ref: &mut PlaylistConfig = if let Some(q) = monitor {
                    let Some(mon_id) = self.resolve_monitor_id(&q) else {
                        return IpcResponse::Error {
                            message: format!("Monitor '{q}' not found"),
                        };
                    };
                    self.make_independent();
                    target_key = mon_id.clone();
                    let entry = self
                        .config
                        .monitors
                        .entry(mon_id)
                        .or_insert_with(|| MonitorConfig {
                            source: self.config.shared_source.clone(),
                            settings: self.config.shared_settings.clone(),
                            paused: false,
                            playlist: Some(self.config.playlist.clone()),
                        });
                    entry
                        .playlist
                        .get_or_insert_with(|| self.config.playlist.clone())
                } else {
                    target_key = "__shared__".to_string();
                    &mut self.config.playlist
                };

                if clear_folders {
                    pl_ref.folders.clear();
                }
                if let Some(dir) = add_folder {
                    if !pl_ref.folders.contains(&dir) {
                        pl_ref.folders.push(dir);
                    }
                }
                if let Some(dir) = remove_folder {
                    pl_ref.folders.retain(|f| f != &dir);
                }
                if let Some(on) = day_night {
                    pl_ref.day_night_enabled = on;
                }
                if let Some(hour) = day_start_hour {
                    pl_ref.day_start_hour = hour.min(23);
                }
                if let Some(hour) = night_start_hour {
                    pl_ref.night_start_hour = hour.min(23);
                }
                let one = |path: String| if path.is_empty() { Vec::new() } else { vec![path] };
                if let Some(path) = day_source {
                    pl_ref.day_items = one(path);
                }
                if let Some(path) = night_source {
                    pl_ref.night_items = one(path);
                }
                if let Some(en) = enabled {
                    pl_ref.enabled = en;
                }
                if let Some(iv) = interval_secs {
                    pl_ref.interval_secs = if iv == 0 { 0 } else { iv.max(5) };
                }
                if let Some(sh) = shuffle {
                    pl_ref.shuffle = sh;
                }
                if let Some(tr) = transition {
                    pl_ref.transition = tr;
                }
                if let Some(dur) = transition_secs {
                    pl_ref.transition_secs = dur.clamp(0.1, 8.0);
                }

                let pl_clone = pl_ref.clone();
                let count = self.playlists.refresh(&target_key, &pl_clone);
                self.persist_config();
                IpcResponse::Ok {
                    message: format!(
                        "Playlist [{}] updated (enabled={}, items={}, interval={}s, transition={})",
                        target_key,
                        pl_clone.enabled,
                        count,
                        pl_clone.interval_secs,
                        pl_clone.transition.label()
                    ),
                }
            }
            IpcRequest::ConfigureSmartPause {
                rule,
                battery,
                pause_on_maximized,
            } => {
                if let Some(r) = rule {
                    self.config.smart_pause.rule = r;
                }
                if let Some(b) = battery {
                    self.config.smart_pause.battery = b;
                }
                if let Some(m) = pause_on_maximized {
                    self.config.smart_pause.pause_on_maximized = m;
                }
                self.persist_config();
                IpcResponse::Ok {
                    message: format!(
                        "Smart Auto-Pause updated (rule={}, battery={}, maximized={})",
                        self.config.smart_pause.rule.label(),
                        self.config.smart_pause.battery.label(),
                        self.config.smart_pause.pause_on_maximized
                    ),
                }
            }
            IpcRequest::SetPerformance { mode } => {
                self.config.performance = mode;
                self.sync_all();
                self.persist_config();
                IpcResponse::Ok {
                    message: format!("Performance mode: {}", mode.label()),
                }
            }
            IpcRequest::SetGpu { gpu } => {
                self.config.gpu = gpu;
                self.sync_all();
                self.persist_config();
                IpcResponse::Ok {
                    message: format!("Graphics card: {}", gpu.label()),
                }
            }
            IpcRequest::SetBackups { on } => {
                self.config.backups = on;
                self.persist_config();
                IpcResponse::Ok {
                    message: format!("Automatic backups: {}", if on { "on" } else { "off" }),
                }
            }
            IpcRequest::Stats => IpcResponse::Stats(self.stats()),
            IpcRequest::ProxyStatus => {
                IpcResponse::Proxy(self.media_pool.cache_stats(&self.config.proxy))
            }
            IpcRequest::ClearProxyCache => {
                let removed = self.media_pool.clear_cache(&self.config.proxy);
                IpcResponse::Ok {
                    message: format!("Cleared {removed} cached clip(s)"),
                }
            }
            IpcRequest::ReloadConfig => match DaemonConfig::load_or_default(&self.config_path) {
                Ok(cfg) => {
                    self.config = cfg;
                    self.last_config_mtime = read_mtime(&self.config_path);
                    self.playlists
                        .refresh("__shared__", &self.config.playlist.clone());
                    self.sync_all();
                    IpcResponse::Ok {
                        message: format!("Reloaded {}", self.config_path.display()),
                    }
                }
                Err(e) => IpcResponse::Error {
                    message: format!("Failed to reload config: {e}"),
                },
            },
            IpcRequest::SaveConfig => {
                self.persist_config();
                IpcResponse::Ok {
                    message: format!("Saved {}", self.config_path.display()),
                }
            }
            IpcRequest::Shutdown => {
                self.shutdown_requested = true;
                IpcResponse::Ok {
                    message: "motifd shutting down cleanly".to_string(),
                }
            }
        }
    }

    fn check_hot_reload(&mut self) {
        let cur_mtime = read_mtime(&self.config_path);
        if cur_mtime.is_some() && cur_mtime != self.last_config_mtime {
            match DaemonConfig::load_or_default(&self.config_path) {
                Ok(cfg) => {
                    info!(
                        "Detected edit to {}; hot-reloading daemon configuration.",
                        self.config_path.display()
                    );
                    self.config = cfg;
                    self.last_config_mtime = cur_mtime;
                    self.playlists
                        .refresh("__shared__", &self.config.playlist.clone());
                    self.sync_all();
                }
                Err(e) => warn!("Ignoring invalid hot-reload config edit: {e}"),
            }
        }
    }

    /// Ticks shared and per-monitor automatic wallpaper changer playlists (Sprint 4).
    fn tick_playlists(&mut self) {
        // Changing a wallpaper unpauses it, so paused screens are left alone.
        if self.config.global_paused {
            return;
        }
        if self.config.layout != LayoutMode::Independent {
            let pl_cfg = self.config.playlist.clone();
            if let Some(next_src) = self.playlists.tick("__shared__", &pl_cfg) {
                info!("Auto-changer advancing shared playlist -> {}", next_src.display_label());
                let _ = self.apply_media_change(None, None, next_src, Some(pl_cfg.transition));
            }
        } else {
            let monitors = self.backend.monitors().to_vec();
            for m in monitors {
                if self.config.effective_paused(&m.id) {
                    continue;
                }
                let pl_cfg = self
                    .config
                    .monitors
                    .get(&m.id)
                    .and_then(|mc| mc.playlist.clone())
                    .unwrap_or_else(|| self.config.playlist.clone());
                if let Some(next_src) = self.playlists.tick(&m.id, &pl_cfg) {
                    info!(
                        "Auto-changer advancing monitor '{}' -> {}",
                        m.id,
                        next_src.display_label()
                    );
                    let _ = self.apply_media_change(
                        Some(m.id),
                        Some(LayoutMode::Independent),
                        next_src,
                        Some(pl_cfg.transition),
                    );
                }
            }
        }
    }
}

fn read_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn run() -> Result<()> {
    let args = parse_args()?;
    // A damaged file must not stop the wallpaper at login. It is kept aside.
    let config = DaemonConfig::load_or_default(&args.config_path).or_else(|e| {
        let aside = args.config_path.with_extension("damaged");
        fs::rename(&args.config_path, &aside)?;
        warn!("{e:#}. Using the defaults; the old file is at {}", aside.display());
        anyhow::Ok(DaemonConfig::default())
    })?;
    if !args.config_path.exists() {
        let _ = config.save(&args.config_path);
    }
    let last_config_mtime = read_mtime(&args.config_path);

    let backend = create_backend(args.backend_pref, None)?;
    info!("Active desktop backend : {}", backend.kind().label());
    info!("Config path            : {}", args.config_path.display());

    let ipc = IpcServer::bind()?;
    info!("IPC listening on       : {}", ipc_endpoint_label());

    let mut playlists =
        PlaylistScheduler::new(args.config_path.with_file_name("playlist-state.json"));
    playlists.refresh("__shared__", &config.playlist);

    let mut state = DaemonState {
        config_path: args.config_path,
        config,
        last_config_mtime,
        backend,
        gpu: None,
        media_pool: MediaPool::new(),
        players: HashMap::new(),
        failed_players: HashMap::new(),
        smart_pause: SmartPauseGuard::new(),
        playlists,
        transitions: HashMap::new(),
        dirty_monitors: HashSet::new(),
        shutdown_requested: false,
        frames: HashMap::new(),
        counted_from: Instant::now(),
    };
    state.sync_all();

    let running = AtomicBool::new(true);

    info!(
        "motifd v0.6 ready across {} monitor(s) [{} layout | smart-pause: {} | frame cache: {}].",
        state.backend.monitors().len(),
        state.config.layout.label(),
        state.config.smart_pause.rule.label(),
        if state.config.proxy.enabled { "ON" } else { "OFF" }
    );

    let start_time = Instant::now();
    let mut last_hot_check = Instant::now();
    let mut last_animated: HashMap<String, Instant> = HashMap::new();
    let mut paused_since: HashMap<String, Instant> = HashMap::new();

    while running.load(Ordering::Relaxed) && !state.shutdown_requested {
        // 1. Service any pending CLI / UI IPC commands
        ipc.poll(|req| state.handle_ipc(req));
        if state.shutdown_requested {
            break;
        }

        // 2. Check config.toml for external edits & tick playlists
        if last_hot_check.elapsed() >= Duration::from_millis(500) {
            state.check_hot_reload();
            state.tick_playlists();
            last_hot_check = Instant::now();
        }

        // 3. Process OS compositor events (hotplug, resize, close)
        let events = state.backend.poll_events()?;
        let mut layout_dirty = false;
        for ev in events {
            match ev {
                PlatformEvent::SurfaceResized {
                    monitor_id,
                    width,
                    height,
                } => {
                    if let Some(gpu) = state.gpu.as_mut() {
                        gpu.resize_surface(&monitor_id, width, height);
                    }
                    state.dirty_monitors.insert(monitor_id);
                    layout_dirty = true;
                }
                PlatformEvent::MonitorAdded(mon) => {
                    // Without a renderer, `sync_all` makes the surface if one is needed.
                    if let (Some(gpu), Some(handles)) =
                        (state.gpu.as_mut(), state.backend.surface_handles(&mon.id))
                    {
                        if let Err(e) = unsafe {
                            gpu.add_surface(
                                mon.id.clone(),
                                handles.display,
                                handles.window,
                                mon.width,
                                mon.height,
                            )
                        } {
                            warn!("Failed attaching hotplugged monitor '{}': {e}", mon.id);
                            continue;
                        }
                    }
                    info!("Attached hotplugged monitor '{}'", mon.id);
                    layout_dirty = true;
                }
                PlatformEvent::MonitorRemoved { monitor_id } => {
                    if let Some(gpu) = state.gpu.as_mut() {
                        gpu.remove_surface(&monitor_id);
                    }
                    state.dirty_monitors.remove(&monitor_id);
                    state.transitions.remove(&monitor_id);
                    info!("Detached monitor '{monitor_id}'");
                    layout_dirty = true;
                }
                PlatformEvent::CloseRequested => {
                    state.shutdown_requested = true;
                }
            }
        }
        if layout_dirty {
            state.sync_all();
        }

        // 4. Sprint 4 Smart Auto-Pause & Battery Guard check
        let monitors = state.backend.monitors().to_vec();
        if state.smart_pause.update(&state.config.smart_pause, &monitors) {
            for m in &monitors {
                if !state.smart_pause.snapshot().is_monitor_paused(&m.id) {
                    state.dirty_monitors.insert(m.id.clone());
                }
            }
        }
        let battery_fps = state.smart_pause.snapshot().battery_fps_cap;

        // 5. Retire finished GPU transitions and release outgoing decoders cleanly
        let finished_tr: Vec<String> = state
            .transitions
            .iter()
            .filter(|(_, tr)| tr.is_done())
            .map(|(id, _)| id.clone())
            .collect();
        if !finished_tr.is_empty() {
            for id in finished_tr {
                state.transitions.remove(&id);
                state.dirty_monitors.insert(id);
            }
            state.sync_all();
        }

        // 6. Poll each deduplicated media source ONCE
        let mut source_users: HashMap<String, Vec<(String, bool)>> = HashMap::new();
        let mut player_stopped = false;
        for mon in &monitors {
            let paused = state.config.effective_paused(&mon.id)
                || state.smart_pause.snapshot().is_monitor_paused(&mon.id);
            if let Some(player) = state.players.get_mut(&mon.id) {
                player.set_paused(paused);
                player.set_filters(&state.config.effective_settings(&mon.id).filters);
                if !player.is_running() {
                    state.failed_players.insert(mon.id.clone(), player.spec.clone());
                    player_stopped = true;
                    state.players.remove(&mon.id);
                    warn!("mpv stopped on '{}'", mon.id);
                }
                continue;
            }
            if !state.draws(&mon.id) {
                continue;
            }
            let key = state.media_key(&mon.id, &state.config.effective_source(&mon.id));
            let paused = state.config.effective_paused(&mon.id)
                || state.smart_pause.snapshot().is_monitor_paused(&mon.id);
            source_users
                .entry(key)
                .or_default()
                .push((mon.id.clone(), paused));
            if let Some(tr) = state.transitions.get(&mon.id) {
                source_users
                    .entry(tr.prev_source_key.clone())
                    .or_default()
                    .push((mon.id.clone(), paused));
                if !paused {
                    // Force smooth 60fps progression during GPU transitions even between two static images!
                    state.dirty_monitors.insert(mon.id.clone());
                }
            }
        }

        if player_stopped {
            state.sync_all();
            continue;
        }

        paused_since.retain(|key, _| source_users.contains_key(key));
        let mut any_active_animated = !state.transitions.is_empty();
        let mut min_interval_ms = 33u64;

        for (key, users) in &source_users {
            let all_paused = users.iter().all(|(_, paused)| *paused);
            if !all_paused {
                paused_since.remove(key);
            } else if paused_since.entry(key.clone()).or_insert_with(Instant::now).elapsed() >= RELEASE_AFTER {
                state.media_pool.suspend(key);
            }
            if !all_paused && !state.media_pool.is_static(key) {
                any_active_animated = true;
            }
            if state.media_pool.poll_source(key, all_paused, battery_fps) {
                if let Some(frame) = state.media_pool.latest_frame(key) {
                    if let Some(gpu) = state.gpu.as_mut() {
                        gpu.upload_source_frame(key, frame.width, frame.height, &frame.rgba);
                    }
                }
                for (mon_id, paused) in users {
                    if !*paused {
                        state.dirty_monitors.insert(mon_id.clone());
                    }
                }
            }
        }

        // Animated themes move on still pictures and between video frames.
        for mon in &monitors {
            let settings = state.config.effective_settings(&mon.id);
            let paused = state.config.effective_paused(&mon.id)
                || state.smart_pause.snapshot().is_monitor_paused(&mon.id);
            if settings.effect == Effect::None || settings.plain_video || paused || !state.draws(&mon.id) {
                continue;
            }
            any_active_animated = true;
            let fps = battery_fps.unwrap_or(settings.fps_cap).min(settings.fps_cap).clamp(5, 60);
            let due = last_animated.get(&mon.id).is_none_or(|at: &Instant| {
                at.elapsed() >= Duration::from_secs(1) / fps
            });
            if due {
                last_animated.insert(mon.id.clone(), Instant::now());
                state.dirty_monitors.insert(mon.id.clone());
            }
        }

        // 7. Render ONLY dirty monitors (true 0% GPU on static, manually paused, or auto-paused screens!)
        if !state.dirty_monitors.is_empty() {
            let t = start_time.elapsed().as_secs_f32();
            let to_draw: Vec<String> = state.dirty_monitors.drain().collect();
            for mon_id in to_draw {
                if !state.draws(&mon_id) {
                    continue;
                }
                let settings = state.config.effective_settings(&mon_id);
                let eff_fps = battery_fps
                    .map(|bf| bf.min(settings.fps_cap))
                    .unwrap_or(settings.fps_cap)
                    .clamp(5, 60);
                min_interval_ms = min_interval_ms.min((1000 / eff_fps) as u64);

                let (tr_prog, tr_style) = state
                    .transitions
                    .get(&mon_id)
                    .map(|tr| (tr.progress(), tr.style))
                    .unwrap_or((1.0, TransitionStyle::None));

                let Some(gpu) = state.gpu.as_mut() else {
                    continue;
                };
                *state.frames.entry(mon_id.clone()).or_default() += 1;
                if let Err(e) = gpu.render_surface_with_transition(
                    &mon_id, t, &settings, tr_prog, tr_style,
                ) {
                    error!("Render error on monitor '{mon_id}': {e}");
                }
            }
        }

        // 8. Sleep gently (~0% CPU when every monitor is static or paused)
        if any_active_animated {
            thread::sleep(Duration::from_millis(min_interval_ms.min(16)));
        } else {
            thread::sleep(Duration::from_millis(75));
        }
    }

    info!("motifd stopped cleanly.");
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("motifd: {e:#}");
        std::process::exit(1);
    }
}
