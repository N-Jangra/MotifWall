//! Windows: one borderless window per monitor between the desktop wallpaper
//! and its icons, using the shell's `WorkerW` window.

use crate::*;
use anyhow::{anyhow, Context};
use raw_window_handle::{Win32WindowHandle, WindowsDisplayHandle};
use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::*;

struct WindowsBackend {
    /// The shell window ours are children of.
    parent: HWND,
    /// The icon layer, if it is a child of `parent` and ours must stay below it.
    icons: Option<HWND>,
    monitors: Vec<MonitorInfo>,
    windows: HashMap<String, HWND>,
    retired: Vec<HWND>,
    last_scan: Instant,
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(window, message, w, l)
}

unsafe extern "system" fn find_worker(top: HWND, out: LPARAM) -> BOOL {
    // The WorkerW we want is the one after the window holding the icons.
    if FindWindowExW(top, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
        if let Ok(worker) = FindWindowExW(HWND::default(), top, w!("WorkerW"), PCWSTR::null()) {
            *(out.0 as *mut HWND) = worker;
        }
    }
    BOOL(1)
}

fn shell_parent() -> Result<(HWND, Option<HWND>)> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).context("finding the desktop")?;
        // Asks the shell to create the window that sits behind the icons.
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, None);
        let mut worker = HWND::default();
        let _ = EnumWindows(Some(find_worker), LPARAM(&mut worker as *mut HWND as isize));
        if !worker.is_invalid() {
            return Ok((worker, None));
        }
        // Windows 11 24H2 keeps the icons and the wallpaper inside Progman.
        let icons = FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null());
        match icons {
            Ok(icons) => Ok((progman, Some(icons))),
            Err(_) => Err(anyhow!("cannot find the desktop's icon layer")),
        }
    }
}

unsafe extern "system" fn add_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    let list = &mut *(out.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
        let end = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
        // The same names the covered-screen detector uses.
        let id = String::from_utf16_lossy(&info.szDevice[..end]).trim_start_matches(r"\\.\").to_string();
        let r = info.monitorInfo.rcMonitor;
        list.push(MonitorInfo {
            name: id.clone(),
            id,
            width: (r.right - r.left) as u32,
            height: (r.bottom - r.top) as u32,
            x: r.left,
            y: r.top,
            is_primary: info.monitorInfo.dwFlags & 1 != 0,
            scale_factor: 1.0,
        });
    }
    BOOL(1)
}

fn query_monitors() -> Vec<MonitorInfo> {
    let mut list: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(add_monitor), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

fn instance() -> Result<HINSTANCE> {
    Ok(unsafe { GetModuleHandleW(PCWSTR::null())? }.into())
}

impl WindowsBackend {
    /// Child windows are placed relative to the virtual desktop's corner.
    fn origin() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN)) }
    }

    fn create(&self, m: &MonitorInfo) -> Result<HWND> {
        let (x, y) = Self::origin();
        unsafe {
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("MotifWallDesktopSurface"),
                w!("MotifWall"),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_DISABLED,
                m.x - x,
                m.y - y,
                m.width as i32,
                m.height as i32,
                self.parent,
                None,
                instance()?,
                None,
            )?;
            self.place(window);
            Ok(window)
        }
    }

    /// Keeps a window below the icons where they share a parent.
    fn place(&self, window: HWND) {
        if let Some(icons) = self.icons {
            unsafe {
                let _ = SetWindowPos(window, icons, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

impl WallpaperBackend for WindowsBackend {
    fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }
    fn virtual_bounds(&self) -> (i32, i32, u32, u32) {
        let left = self.monitors.iter().map(|m| m.x).min().unwrap_or(0);
        let top = self.monitors.iter().map(|m| m.y).min().unwrap_or(0);
        let right = self.monitors.iter().map(|m| m.x + m.width as i32).max().unwrap_or(0);
        let bottom = self.monitors.iter().map(|m| m.y + m.height as i32).max().unwrap_or(0);
        (left, top, (right - left) as u32, (bottom - top) as u32)
    }
    fn kind(&self) -> BackendKind {
        BackendKind::Windows
    }
    fn window_id(&self, id: &str) -> Option<u32> {
        // Window handles carry only 32 significant bits.
        self.windows.get(id).map(|w| w.0 as usize as u32)
    }
    fn set_visible(&mut self, id: &str, visible: bool) -> Result<()> {
        if let Some(&window) = self.windows.get(id) {
            unsafe {
                if IsWindowVisible(window).as_bool() != visible {
                    let _ = ShowWindow(window, if visible { SW_SHOWNA } else { SW_HIDE });
                }
            }
        }
        Ok(())
    }
    fn surface_handles(&self, id: &str) -> Option<SurfaceHandles> {
        let window = Win32WindowHandle::new(NonZeroIsize::new(self.windows.get(id)?.0 as isize)?);
        Some(SurfaceHandles {
            display: RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
            window: RawWindowHandle::Win32(window),
        })
    }
    fn poll_events(&mut self) -> Result<Vec<PlatformEvent>> {
        for window in self.retired.drain(..) {
            unsafe {
                let _ = DestroyWindow(window);
            }
        }
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        let mut events = Vec::new();
        if self.last_scan.elapsed() < Duration::from_secs(2) {
            return Ok(events);
        }
        self.last_scan = Instant::now();
        // Explorer restarting takes our windows with it; start over.
        if unsafe { !IsWindow(self.parent).as_bool() } {
            return Ok(vec![PlatformEvent::CloseRequested]);
        }
        let current = query_monitors();
        for old in &self.monitors {
            if !current.iter().any(|m| m.id == old.id) {
                self.retired.extend(self.windows.remove(&old.id));
                events.push(PlatformEvent::MonitorRemoved { monitor_id: old.id.clone() });
            }
        }
        for new in &current {
            let Some(&window) = self.windows.get(&new.id) else {
                let window = self.create(new)?;
                self.windows.insert(new.id.clone(), window);
                events.push(PlatformEvent::MonitorAdded(new.clone()));
                continue;
            };
            if self.monitors.iter().any(|m| {
                m.id == new.id && (m.x, m.y, m.width, m.height) != (new.x, new.y, new.width, new.height)
            }) {
                let (x, y) = Self::origin();
                unsafe {
                    MoveWindow(window, new.x - x, new.y - y, new.width as i32, new.height as i32, true)?;
                }
                events.push(PlatformEvent::SurfaceResized {
                    monitor_id: new.id.clone(),
                    width: new.width,
                    height: new.height,
                });
            }
            self.place(window);
        }
        self.monitors = current;
        Ok(events)
    }
}

pub fn create_backend(
    _preference: BackendPreference,
    _font: Option<&str>,
) -> Result<Box<dyn WallpaperBackend>> {
    unsafe {
        // Without this, scaled screens report shrunken sizes.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance()?,
            lpszClassName: w!("MotifWallDesktopSurface"),
            ..Default::default()
        };
        RegisterClassW(&class);
    }
    let (parent, icons) = shell_parent()?;
    let mut backend = WindowsBackend {
        parent,
        icons,
        monitors: query_monitors(),
        windows: HashMap::new(),
        retired: Vec::new(),
        last_scan: Instant::now(),
    };
    for monitor in backend.monitors.clone() {
        let window = backend.create(&monitor)?;
        backend.windows.insert(monitor.id.clone(), window);
    }
    Ok(Box::new(backend))
}
