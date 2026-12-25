//! Wallpaper windows and monitors: `linux.rs` (X11, Wayland) and `win32.rs`.

use anyhow::Result;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

pub mod smart_pause;
pub use smart_pause::{OcclusionSnapshot, SmartPauseGuard};

#[derive(Debug, Clone, Copy)]
pub enum BackendPreference {
    Auto,
    Wayland,
    X11,
    Windows,
}
#[derive(Debug, Clone, Copy)]
pub enum BackendKind {
    X11,
    #[cfg(target_os = "linux")]
    Wayland,
    #[cfg(target_os = "windows")]
    Windows,
}
impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::X11 => "x11",
            #[cfg(target_os = "linux")]
            Self::Wayland => "wayland",
            #[cfg(target_os = "windows")]
            Self::Windows => "windows",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub is_primary: bool,
    pub scale_factor: f32,
}

#[derive(Clone, Copy)]
pub struct SurfaceHandles {
    pub display: RawDisplayHandle,
    pub window: RawWindowHandle,
}

pub enum PlatformEvent {
    SurfaceResized {
        monitor_id: String,
        width: u32,
        height: u32,
    },
    MonitorAdded(MonitorInfo),
    MonitorRemoved {
        monitor_id: String,
    },
    CloseRequested,
}

pub trait WallpaperBackend {
    fn monitors(&self) -> &[MonitorInfo];
    fn virtual_bounds(&self) -> (i32, i32, u32, u32);
    fn kind(&self) -> BackendKind;
    /// The X11 window of a monitor, for players that draw into it.
    fn window_id(&self, _monitor_id: &str) -> Option<u32> {
        None
    }
    fn set_visible(&mut self, _monitor_id: &str, _visible: bool) -> Result<()> {
        Ok(())
    }
    fn surface_handles(&self, monitor_id: &str) -> Option<SurfaceHandles>;
    fn poll_events(&mut self) -> Result<Vec<PlatformEvent>>;
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::create_backend;
#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "windows")]
pub use win32::create_backend;

pub fn monitor_span_uv(monitor: &MonitorInfo, bounds: (i32, i32, u32, u32)) -> [f32; 4] {
    let (x, y, width, height) = bounds;
    if width == 0 || height == 0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    [
        (monitor.x - x) as f32 / width as f32,
        (monitor.y - y) as f32 / height as f32,
        monitor.width as f32 / width as f32,
        monitor.height as f32 / height as f32,
    ]
}
#[cfg(target_os = "linux")]
pub mod saver;
