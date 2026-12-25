//! Sprint 4 — Cross-Platform Smart Auto-Pause & Battery Guard.
//!
//! Automatically pauses covered monitors (0% CPU / 0% GPU while gaming or working!) across:
//!   - **Windows 10 & 11**: `EnumWindows` + `IsZoomed` / fullscreen rect matching + `MonitorFromWindow` + `GetSystemPowerStatus`.
//!   - **Linux Hyprland**: Real-time IPC event stream on `$XDG_RUNTIME_DIR/hypr/$SIG/.socket2.sock` + `hyprctl clients/monitors -j`.
//!   - **Linux X11**: EWMH `_NET_CLIENT_LIST` + `_NET_WM_STATE_FULLSCREEN` / `_NET_WM_STATE_MAXIMIZED_*` per RandR monitor.
//!   - **Linux Battery (KDE/Hyprland/X11)**: Zero-dependency `/sys/class/power_supply/*/status` inspection.

use crate::MonitorInfo;
use ascii_core::{BatteryPolicy, PauseRule, SmartPauseConfig};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::sync::Arc;

/// Snapshot of current per-monitor auto-pause state and laptop power status.
#[derive(Debug, Clone, Default)]
pub struct OcclusionSnapshot {
    pub on_battery: bool,
    pub any_fullscreen: bool,
    /// Map of `monitor_id -> reason` for every monitor currently auto-paused.
    pub paused_monitors: HashMap<String, String>,
    /// Optional global FPS cap override when running in `BatteryPolicy::LowFps(fps)`.
    pub battery_fps_cap: Option<u32>,
}

impl OcclusionSnapshot {
    pub fn is_monitor_paused(&self, monitor_id: &str) -> bool {
        self.paused_monitors.contains_key(monitor_id)
    }

    pub fn reason(&self, monitor_id: &str) -> Option<String> {
        self.paused_monitors.get(monitor_id).cloned()
    }
}

/// Polls (or listens via compositor events) to detect covered screens & battery state.
pub struct SmartPauseGuard {
    last_check: Instant,
    snapshot: OcclusionSnapshot,
    #[cfg(target_os = "linux")]
    hypr_dirty: Option<Arc<AtomicBool>>,
}

impl Default for SmartPauseGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl SmartPauseGuard {
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        let hypr_dirty = spawn_hyprland_socket2_watcher();

        Self {
            last_check: Instant::now() - Duration::from_secs(10),
            snapshot: OcclusionSnapshot::default(),
            #[cfg(target_os = "linux")]
            hypr_dirty,
        }
    }

    pub fn snapshot(&self) -> &OcclusionSnapshot {
        &self.snapshot
    }

    /// Refreshes occlusion & power status when due (or immediately when Hyprland fires a socket2 event).
    pub fn update(&mut self, cfg: &SmartPauseConfig, monitors: &[MonitorInfo]) -> bool {
        #[cfg(target_os = "linux")]
        let event_triggered = self
            .hypr_dirty
            .as_ref()
            .map(|flag| flag.swap(false, Ordering::AcqRel))
            .unwrap_or(false);
        #[cfg(not(target_os = "linux"))]
        let event_triggered = false;

        let poll_interval = Duration::from_millis(cfg.poll_interval_ms.clamp(200, 5000));
        if !event_triggered && self.last_check.elapsed() < poll_interval {
            return false;
        }
        self.last_check = Instant::now();

        let on_battery = detect_on_battery();
        let mut next = OcclusionSnapshot {
            on_battery,
            any_fullscreen: false,
            paused_monitors: HashMap::new(),
            battery_fps_cap: None,
        };

        // 1. Battery policy
        if on_battery {
            match cfg.battery {
                BatteryPolicy::KeepRunning => {}
                BatteryPolicy::PauseOnBattery => {
                    for m in monitors {
                        next.paused_monitors
                            .insert(m.id.clone(), "Battery saver".to_string());
                    }
                    let changed = next.paused_monitors != self.snapshot.paused_monitors
                        || next.on_battery != self.snapshot.on_battery;
                    self.snapshot = next;
                    return changed;
                }
                BatteryPolicy::LowFps(fps) => {
                    next.battery_fps_cap = Some(fps.clamp(5, 30));
                }
            }
        }

        // 2. Window occlusion per OS/compositor
        if cfg.rule != PauseRule::Disabled {
            let (covered, any_fs) = detect_covered_monitors(monitors, cfg.pause_on_maximized);
            next.any_fullscreen = any_fs;

            if cfg.rule == PauseRule::PauseAllOnFullscreen && any_fs {
                for m in monitors {
                    next.paused_monitors
                        .insert(m.id.clone(), "Fullscreen app active".to_string());
                }
            } else {
                for (mon_id, reason) in covered {
                    next.paused_monitors.insert(mon_id, reason);
                }
            }
        }

        let changed = next.paused_monitors != self.snapshot.paused_monitors
            || next.on_battery != self.snapshot.on_battery
            || next.battery_fps_cap != self.snapshot.battery_fps_cap;
        self.snapshot = next;
        changed
    }
}

// =============================================================================
// WINDOWS 10 & 11: GetSystemPowerStatus + EnumWindows Occlusion
// =============================================================================
#[cfg(target_os = "windows")]
fn detect_on_battery() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe {
        if GetSystemPowerStatus(&mut st).is_ok() {
            // ACLineStatus == 0 means running strictly on battery (1 = AC, 255 = unknown)
            return st.ACLineStatus == 0;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn detect_covered_monitors(
    monitors: &[MonitorInfo],
    pause_on_maximized: bool,
) -> (HashMap<String, String>, bool) {
    use std::mem::size_of;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
    };

    struct CheckCtx<'a> {
        monitors: &'a [MonitorInfo],
        pause_on_maximized: bool,
        covered: HashMap<String, String>,
        any_fullscreen: bool,
    }

    let mut ctx = CheckCtx {
        monitors,
        pause_on_maximized,
        covered: HashMap::new(),
        any_fullscreen: false,
    };

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut CheckCtx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }

        // Skip desktop shell & our own wallpaper surface windows
        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "MotifWallDesktopSurface"
                | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }

        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return BOOL(1);
        }
        let ww = wr.right - wr.left;
        let wh = wr.bottom - wr.top;
        if ww < 300 || wh < 200 {
            return BOOL(1);
        }

        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut _ as *mut _).as_bool() {
            return BOOL(1);
        }
        let mr = mi.monitorInfo.rcMonitor;
        let mw = (mr.right - mr.left).max(1);
        let mh = (mr.bottom - mr.top).max(1);

        let is_fullscreen = wr.left <= mr.left + 2
            && wr.top <= mr.top + 2
            && wr.right >= mr.right - 2
            && wr.bottom >= mr.bottom - 2;
        let is_maximized = ctx.pause_on_maximized
            && (IsZoomed(hwnd).as_bool()
                || (ww as f32 >= mw as f32 * 0.94 && wh as f32 >= mh as f32 * 0.90));

        if is_fullscreen || is_maximized {
            let raw = &mi.szDevice;
            let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
            let clean_id = String::from_utf16_lossy(&raw[..end])
                .trim_start_matches(r"\\.\")
                .to_string();
            if is_fullscreen {
                ctx.any_fullscreen = true;
                ctx.covered
                    .insert(clean_id, "Fullscreen window".to_string());
            } else {
                ctx.covered
                    .entry(clean_id)
                    .or_insert_with(|| "Maximized window".to_string());
            }
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut CheckCtx as isize));
    }
    (ctx.covered, ctx.any_fullscreen)
}

// =============================================================================
// LINUX: /sys/class/power_supply + Hyprland socket2/hyprctl + X11 EWMH
// =============================================================================
#[cfg(target_os = "linux")]
fn detect_on_battery() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut saw_battery = false;
    let mut any_discharging = false;
    for entry in entries.flatten() {
        let p = entry.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        if kind.trim().eq_ignore_ascii_case("Battery") {
            saw_battery = true;
            let status = std::fs::read_to_string(p.join("status")).unwrap_or_default();
            if status.trim().eq_ignore_ascii_case("Discharging") {
                any_discharging = true;
            }
        }
    }
    saw_battery && any_discharging
}

/// Spawns a zero-polling background listener on Hyprland's real-time `socket2.sock` when present.
#[cfg(target_os = "linux")]
fn spawn_hyprland_socket2_watcher() -> Option<Arc<AtomicBool>> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    let sock_path = PathBuf::from(&runtime)
        .join("hypr")
        .join(&sig)
        .join(".socket2.sock");
    let stream = UnixStream::connect(&sock_path).ok()?;
    let dirty = Arc::new(AtomicBool::new(true));
    let dirty_bg = Arc::clone(&dirty);

    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        while reader.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
            if line.starts_with("fullscreen>>")
                || line.starts_with("workspace>>")
                || line.starts_with("openwindow>>")
                || line.starts_with("closewindow>>")
                || line.starts_with("movewindow>>")
            {
                dirty_bg.store(true, Ordering::Release);
            }
            line.clear();
        }
    });
    Some(dirty)
}

#[cfg(target_os = "linux")]
fn detect_covered_monitors(
    monitors: &[MonitorInfo],
    pause_on_maximized: bool,
) -> (HashMap<String, String>, bool) {
    // 1. Hyprland fast path via `hyprctl` JSON
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        if let Some(res) = detect_hyprland_occlusion(monitors, pause_on_maximized) {
            return res;
        }
    }

    // 2. GNOME Wayland: only the shell sees native windows, so our extension
    // writes the covered screens to a file.
    if let Some(res) = detect_gnome_occlusion(monitors, pause_on_maximized) {
        return res;
    }

    // 3. X11 EWMH path (`_NET_CLIENT_LIST` + `_NET_WM_STATE_FULLSCREEN` / `MAXIMIZED`)
    if std::env::var_os("DISPLAY").is_some() {
        if let Some(res) = detect_x11_occlusion(monitors, pause_on_maximized) {
            return res;
        }
    }

    (HashMap::new(), false)
}

/// Each line is `<screen number> fullscreen|maximized`, with screens numbered
/// left to right, then top to bottom.
#[cfg(target_os = "linux")]
fn parse_gnome_report(
    report: &str,
    monitors: &[MonitorInfo],
    pause_on_maximized: bool,
) -> (HashMap<String, String>, bool) {
    let mut ordered: Vec<&MonitorInfo> = monitors.iter().collect();
    ordered.sort_by_key(|m| (m.x, m.y));
    let mut covered = HashMap::new();
    let mut any_fs = false;
    for line in report.lines() {
        let Some((index, state)) = line.split_once(' ') else {
            continue;
        };
        let Some(monitor) = index.parse::<usize>().ok().and_then(|i| ordered.get(i)) else {
            continue;
        };
        let fullscreen = state == "fullscreen";
        any_fs |= fullscreen;
        if fullscreen || pause_on_maximized {
            covered.insert(monitor.id.clone(), format!("{state} window"));
        }
    }
    (covered, any_fs)
}

#[cfg(target_os = "linux")]
fn detect_gnome_occlusion(
    monitors: &[MonitorInfo],
    pause_on_maximized: bool,
) -> Option<(HashMap<String, String>, bool)> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let report = std::fs::read_to_string(std::path::Path::new(&dir).join("motifwall-covered")).ok()?;
    Some(parse_gnome_report(&report, monitors, pause_on_maximized))
}

#[cfg(target_os = "linux")]
fn detect_hyprland_occlusion(
    monitors: &[MonitorInfo],
    pause_on_maximized: bool,
) -> Option<(HashMap<String, String>, bool)> {
    use std::process::Command;

    let mon_out = Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
        .ok()?;
    let cli_out = Command::new("hyprctl")
        .args(["clients", "-j"])
        .output()
        .ok()?;
    let mon_json: serde_json::Value = serde_json::from_slice(&mon_out.stdout).ok()?;
    let cli_json: serde_json::Value = serde_json::from_slice(&cli_out.stdout).ok()?;

    // Map active workspace id -> monitor name
    let mut active_ws_to_mon: HashMap<i64, String> = HashMap::new();
    for m in mon_json.as_array()? {
        if let (Some(name), Some(ws_id)) = (
            m.get("name").and_then(|v| v.as_str()),
            m.get("activeWorkspace")
                .and_then(|w| w.get("id"))
                .and_then(|v| v.as_i64()),
        ) {
            active_ws_to_mon.insert(ws_id, name.to_string());
        }
    }

    let mut covered: HashMap<String, String> = HashMap::new();
    let mut any_fs = false;

    for c in cli_json.as_array()? {
        let hidden = c.get("hidden").and_then(|v| v.as_bool()).unwrap_or(false);
        if hidden {
            continue;
        }
        let ws_id = c
            .get("workspace")
            .and_then(|w| w.get("id"))
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);
        let Some(mon_name) = active_ws_to_mon.get(&ws_id) else {
            continue;
        };

        let fs_val = c.get("fullscreen").and_then(|v| v.as_i64()).unwrap_or(0);
        let fs_bool = c
            .get("fullscreen")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_fs = fs_bool || fs_val > 0;

        let mut is_max = false;
        if pause_on_maximized {
            if let (Some(sz), Some(minfo)) = (
                c.get("size").and_then(|v| v.as_array()),
                monitors
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(mon_name)),
            ) {
                let cw = sz.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
                let ch = sz.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mw = (minfo.width as f64) / (minfo.scale_factor.max(1.0) as f64);
                let mh = (minfo.height as f64) / (minfo.scale_factor.max(1.0) as f64);
                if cw >= mw * 0.90 && ch >= mh * 0.86 {
                    is_max = true;
                }
            }
        }

        if is_fs {
            any_fs = true;
            covered.insert(mon_name.clone(), "Hyprland fullscreen".to_string());
        } else if is_max {
            covered
                .entry(mon_name.clone())
                .or_insert_with(|| "Hyprland tiled/maximized".to_string());
        }
    }

    Some((covered, any_fs))
}

#[cfg(target_os = "linux")]
fn detect_x11_occlusion(
    monitors: &[MonitorInfo],
    pause_on_maximized: bool,
) -> Option<(HashMap<String, String>, bool)> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState};
    use x11rb::xcb_ffi::XCBConnection;

    let (conn, screen_num) = XCBConnection::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;

    let atom_clients = conn
        .intern_atom(false, b"_NET_CLIENT_LIST")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let atom_state = conn
        .intern_atom(false, b"_NET_WM_STATE")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let atom_fs = conn
        .intern_atom(false, b"_NET_WM_STATE_FULLSCREEN")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let atom_max_v = conn
        .intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_VERT")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let atom_max_h = conn
        .intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_HORZ")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let atom_hidden = conn
        .intern_atom(false, b"_NET_WM_STATE_HIDDEN")
        .ok()?
        .reply()
        .ok()?
        .atom;

    let list_reply = conn
        .get_property(false, root, atom_clients, AtomEnum::WINDOW, 0, 256)
        .ok()?
        .reply()
        .ok()?;
    let wins: Vec<u32> = list_reply.value32()?.collect();

    let mut covered: HashMap<String, String> = HashMap::new();
    let mut any_fs = false;

    for win in wins {
        let Ok(cookie) = conn.get_window_attributes(win) else {
            continue;
        };
        let Ok(attrs) = cookie.reply() else {
            continue;
        };
        if attrs.map_state != MapState::VIEWABLE {
            continue;
        }
        let Ok(cookie) = conn.get_property(false, win, atom_state, AtomEnum::ATOM, 0, 32) else {
            continue;
        };
        let Ok(st_reply) = cookie.reply() else {
            continue;
        };
        let states: Vec<u32> = st_reply
            .value32()
            .map(|it| it.collect())
            .unwrap_or_default();
        if states.contains(&atom_hidden) {
            continue;
        }

        let is_fs = states.contains(&atom_fs);
        let is_max =
            pause_on_maximized && states.contains(&atom_max_v) && states.contains(&atom_max_h);
        if !is_fs && !is_max {
            continue;
        }

        let Ok(cookie) = conn.get_geometry(win) else {
            continue;
        };
        let Ok(geom) = cookie.reply() else {
            continue;
        };
        let Ok(cookie) = conn.translate_coordinates(win, root, 0, 0) else {
            continue;
        };
        let Ok(trans) = cookie.reply() else {
            continue;
        };
        let cx = trans.dst_x as i32 + (geom.width as i32) / 2;
        let cy = trans.dst_y as i32 + (geom.height as i32) / 2;

        if let Some(mon) = monitors.iter().find(|m| {
            cx >= m.x && cx <= m.x + m.width as i32 && cy >= m.y && cy <= m.y + m.height as i32
        }) {
            if is_fs {
                any_fs = true;
                covered.insert(mon.id.clone(), "X11 fullscreen".to_string());
            } else {
                covered
                    .entry(mon.id.clone())
                    .or_insert_with(|| "X11 maximized".to_string());
            }
        }
    }

    Some((covered, any_fs))
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn detect_on_battery() -> bool {
    false
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn detect_covered_monitors(
    _monitors: &[MonitorInfo],
    _pause_on_maximized: bool,
) -> (HashMap<String, String>, bool) {
    (HashMap::new(), false)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn gnome_report_maps_screens_left_to_right() {
        let monitor = |id: &str, x| MonitorInfo {
            id: id.into(),
            name: id.into(),
            width: 100,
            height: 100,
            x,
            y: 0,
            is_primary: false,
            scale_factor: 1.0,
        };
        let monitors = [monitor("right", 100), monitor("left", 0)];
        let (covered, any_fs) = parse_gnome_report("1 maximized\n", &monitors, true);
        assert!(covered.contains_key("right") && covered.len() == 1 && !any_fs);
        assert!(parse_gnome_report("1 maximized\n", &monitors, false).0.is_empty());
        let (covered, any_fs) = parse_gnome_report("0 fullscreen\n", &monitors, false);
        assert!(covered.contains_key("left") && any_fs);
    }
}
