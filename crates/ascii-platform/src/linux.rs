//! X11 and `wlr-layer-shell` wallpaper windows.

use crate::*;
use anyhow::anyhow;
use as_raw_xcb_connection::AsRawXcbConnection;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle, XcbDisplayHandle,
    XcbWindowHandle,
};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::num::NonZeroU32;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::randr::ConnectionExt as RandrExt;
use x11rb::protocol::shape::{self, SK, SO};
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask, PropMode, StackMode,
    WindowClass,
};
use x11rb::wrapper::ConnectionExt as X11WrapperExt;
use x11rb::xcb_ffi::XCBConnection;

struct X11Backend {
    conn: Arc<XCBConnection>,
    screen_num: usize,
    monitors: Vec<MonitorInfo>,
    /// One wallpaper window per monitor, keyed by monitor id.
    windows: HashMap<String, u32>,
    /// Monitors whose window is unmapped because the wallpaper is off.
    hidden: HashSet<String>,
    /// Windows of unplugged monitors, destroyed after their surfaces are dropped.
    retired: Vec<u32>,
    last_lower: Instant,
    last_scan: Instant,
}

/// Push the wallpaper below every other desktop-type window, such as the
/// window GNOME's icon extension (DING) draws the desktop icons in.
fn lower_window(conn: &XCBConnection, window: u32) -> Result<()> {
    conn.configure_window(
        window,
        &ConfigureWindowAux::new().stack_mode(StackMode::BELOW),
    )?;
    conn.flush()?;
    Ok(())
}

/// The active RandR monitors, or the whole screen if RandR reports none.
pub(crate) fn query_monitors(conn: &XCBConnection, screen_num: usize) -> Result<Vec<MonitorInfo>> {
    let screen = &conn.setup().roots[screen_num];
    let mut monitors = Vec::new();
    // GetMonitors needs RandR 1.5, negotiated by QueryVersion.
    if conn.randr_query_version(1, 5).ok().and_then(|c| c.reply().ok()).is_some() {
        if let Some(reply) = conn
            .randr_get_monitors(screen.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            for m in reply.monitors {
                let name = String::from_utf8_lossy(&conn.get_atom_name(m.name)?.reply()?.name)
                    .into_owned();
                monitors.push(MonitorInfo {
                    id: name.clone(),
                    name,
                    width: u32::from(m.width),
                    height: u32::from(m.height),
                    x: i32::from(m.x),
                    y: i32::from(m.y),
                    is_primary: m.primary,
                    scale_factor: 1.0,
                });
            }
        }
    }
    if monitors.is_empty() {
        monitors.push(MonitorInfo {
            id: "screen-0".into(),
            name: "X11 screen 0".into(),
            width: u32::from(screen.width_in_pixels),
            height: u32::from(screen.height_in_pixels),
            x: 0,
            y: 0,
            is_primary: true,
            scale_factor: 1.0,
        });
    }
    Ok(monitors)
}

fn create_wallpaper_window(
    conn: &XCBConnection,
    screen_num: usize,
    monitor: &MonitorInfo,
) -> Result<u32> {
    let screen = &conn.setup().roots[screen_num];
    let window = conn.generate_id()?;
    conn.create_window(
        screen.root_depth,
        window,
        screen.root,
        monitor.x as i16,
        monitor.y as i16,
        monitor.width as u16,
        monitor.height as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .background_pixel(screen.black_pixel)
            .event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY),
    )?;
    // Ask the window manager to keep our position instead of choosing one.
    let mut hints = WmSizeHints::new();
    hints.position = Some((WmSizeHintsSpecification::UserSpecified, monitor.x, monitor.y));
    hints.size = Some((
        WmSizeHintsSpecification::UserSpecified,
        monitor.width as i32,
        monitor.height as i32,
    ));
    hints.set_normal_hints(conn, window)?;
    // The GNOME extension finds our windows by this class.
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"motifwall\0motifwall\0",
    )?;
    // Register the surface as the desktop itself so GNOME places it in its
    // wallpaper layer instead of presenting a fullscreen application window.
    let window_type = conn
        .intern_atom(false, b"_NET_WM_WINDOW_TYPE")?
        .reply()?
        .atom;
    let desktop_type = conn
        .intern_atom(false, b"_NET_WM_WINDOW_TYPE_DESKTOP")?
        .reply()?
        .atom;
    conn.change_property32(
        PropMode::REPLACE,
        window,
        window_type,
        AtomEnum::ATOM,
        &[desktop_type],
    )?;
    // An empty input shape lets desktop icons and clicks pass through the
    // wallpaper surface. Shape 1.1 added input regions.
    if let Ok(cookie) = shape::query_version(conn) {
        if let Ok(version) = cookie.reply() {
            if version.major_version > 1
                || (version.major_version == 1 && version.minor_version >= 1)
            {
                shape::rectangles(
                    conn,
                    SO::SET,
                    SK::INPUT,
                    x11rb::protocol::xproto::ClipOrdering::UNSORTED,
                    window,
                    0,
                    0,
                    &[],
                )?;
            }
        }
    }
    conn.map_window(window)?;
    lower_window(conn, window)?;
    Ok(window)
}

impl X11Backend {
    /// Matches the windows to the monitors currently plugged in.
    fn rescan(&mut self) -> Result<Vec<PlatformEvent>> {
        let current = query_monitors(&self.conn, self.screen_num)?;
        let mut events = Vec::new();
        for old in &self.monitors {
            if !current.iter().any(|m| m.id == old.id) {
                self.hidden.remove(&old.id);
                self.retired.extend(self.windows.remove(&old.id));
                events.push(PlatformEvent::MonitorRemoved {
                    monitor_id: old.id.clone(),
                });
            }
        }
        for new in &current {
            let Some(&window) = self.windows.get(&new.id) else {
                let window = create_wallpaper_window(&self.conn, self.screen_num, new)?;
                self.windows.insert(new.id.clone(), window);
                events.push(PlatformEvent::MonitorAdded(new.clone()));
                continue;
            };
            let moved = self.monitors.iter().any(|m| {
                m.id == new.id
                    && (m.x, m.y, m.width, m.height) != (new.x, new.y, new.width, new.height)
            });
            if moved {
                self.conn.configure_window(
                    window,
                    &ConfigureWindowAux::new()
                        .x(new.x)
                        .y(new.y)
                        .width(new.width)
                        .height(new.height),
                )?;
                events.push(PlatformEvent::SurfaceResized {
                    monitor_id: new.id.clone(),
                    width: new.width,
                    height: new.height,
                });
            }
        }
        self.monitors = current;
        Ok(events)
    }
}

impl WallpaperBackend for X11Backend {
    fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }
    fn virtual_bounds(&self) -> (i32, i32, u32, u32) {
        let left = self.monitors.iter().map(|m| m.x).min().unwrap_or(0);
        let top = self.monitors.iter().map(|m| m.y).min().unwrap_or(0);
        let right = self.monitors.iter().map(|m| m.x + m.width as i32).max();
        let bottom = self.monitors.iter().map(|m| m.y + m.height as i32).max();
        (
            left,
            top,
            (right.unwrap_or(0) - left) as u32,
            (bottom.unwrap_or(0) - top) as u32,
        )
    }
    fn kind(&self) -> BackendKind {
        BackendKind::X11
    }
    fn window_id(&self, id: &str) -> Option<u32> {
        self.windows.get(id).copied()
    }
    fn set_visible(&mut self, id: &str, visible: bool) -> Result<()> {
        let Some(&window) = self.windows.get(id) else {
            return Ok(());
        };
        if visible && self.hidden.remove(id) {
            self.conn.map_window(window)?;
            lower_window(&self.conn, window)?;
        } else if !visible && self.hidden.insert(id.to_string()) {
            self.conn.unmap_window(window)?;
            self.conn.flush()?;
        }
        Ok(())
    }
    fn surface_handles(&self, id: &str) -> Option<SurfaceHandles> {
        let raw = self.conn.as_raw_xcb_connection();
        let connection = NonNull::new(raw.cast::<c_void>())?;
        let mut window = XcbWindowHandle::new(NonZeroU32::new(*self.windows.get(id)?)?);
        window.visual_id = None;
        Some(SurfaceHandles {
            display: RawDisplayHandle::Xcb(XcbDisplayHandle::new(
                Some(connection),
                self.screen_num as i32,
            )),
            window: RawWindowHandle::Xcb(window),
        })
    }
    fn poll_events(&mut self) -> Result<Vec<PlatformEvent>> {
        for window in self.retired.drain(..) {
            self.conn.destroy_window(window)?;
        }
        let mut events = Vec::new();
        if self.last_scan.elapsed() >= Duration::from_secs(2) {
            events = self.rescan()?;
            self.last_scan = Instant::now();
        }
        // Re-assert the position: the icon window may be restacked or restarted.
        if self.last_lower.elapsed() >= Duration::from_millis(500) {
            for &window in self.windows.values() {
                lower_window(&self.conn, window)?;
            }
            self.last_lower = Instant::now();
        }
        Ok(events)
    }
}

pub fn create_backend(
    _preference: BackendPreference,
    _font: Option<&str>,
) -> Result<Box<dyn WallpaperBackend>> {
    #[cfg(target_os = "linux")]
    if matches!(
        _preference,
        BackendPreference::Auto | BackendPreference::Wayland
    ) && std::env::var_os("WAYLAND_DISPLAY").is_some()
    {
        match WaylandBackend::connect() {
            Ok(backend) => return Ok(Box::new(backend)),
            Err(error) if matches!(_preference, BackendPreference::Wayland) => return Err(error),
            Err(error) => eprintln!("Wayland layer-shell unavailable ({error}); trying X11"),
        }
    }
    if matches!(_preference, BackendPreference::Wayland) {
        return Err(anyhow!(
            "Wayland was requested but WAYLAND_DISPLAY is not set"
        ));
    }
    let (conn, screen_num) =
        XCBConnection::connect(None).map_err(|e| anyhow!("connecting to X11: {e}"))?;
    let conn = Arc::new(conn);
    let monitors = query_monitors(&conn, screen_num)?;
    let mut windows = HashMap::new();
    for monitor in &monitors {
        let window = create_wallpaper_window(&conn, screen_num, monitor)?;
        windows.insert(monitor.id.clone(), window);
    }
    Ok(Box::new(X11Backend {
        conn,
        screen_num,
        monitors,
        windows,
        retired: Vec::new(),
        hidden: HashSet::new(),
        last_lower: Instant::now(),
        last_scan: Instant::now(),
    }))
}

#[cfg(target_os = "linux")]
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
};
#[cfg(target_os = "linux")]
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_region, wl_surface},
    Connection as WlConnection, EventQueue, Proxy, QueueHandle,
};

#[cfg(target_os = "linux")]
struct WaylandState {
    registry: RegistryState,
    outputs: OutputState,
    layer: LayerSurface,
    width: u32,
    height: u32,
    configured: bool,
    closed: bool,
}

#[cfg(target_os = "linux")]
impl ProvidesRegistryState for WaylandState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers!();
}

#[cfg(target_os = "linux")]
impl CompositorHandler for WaylandState {
    fn scale_factor_changed(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }
    fn surface_enter(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl OutputHandler for WaylandState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &WlConnection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &WlConnection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: wl_output::WlOutput,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl wayland_client::Dispatch<wl_region::WlRegion, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_region::WlRegion,
        _: wl_region::Event,
        _: &(),
        _: &WlConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl LayerShellHandler for WaylandState {
    fn closed(&mut self, _: &WlConnection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.closed = true;
    }
    fn configure(
        &mut self,
        _: &WlConnection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        if cfg.new_size.0 > 0 && cfg.new_size.1 > 0 {
            self.width = cfg.new_size.0;
            self.height = cfg.new_size.1;
        }
        self.configured = true;
    }
}

#[cfg(target_os = "linux")]
delegate_compositor!(WaylandState);
#[cfg(target_os = "linux")]
delegate_output!(WaylandState);
#[cfg(target_os = "linux")]
delegate_layer!(WaylandState);
#[cfg(target_os = "linux")]
delegate_registry!(WaylandState);

#[cfg(target_os = "linux")]
struct WaylandBackend {
    conn: WlConnection,
    queue: EventQueue<WaylandState>,
    state: WaylandState,
    monitor: MonitorInfo,
}

#[cfg(target_os = "linux")]
impl WaylandBackend {
    fn connect() -> Result<Self> {
        let conn =
            WlConnection::connect_to_env().map_err(|e| anyhow!("connecting to Wayland: {e}"))?;
        let (globals, mut queue) =
            registry_queue_init(&conn).map_err(|e| anyhow!("reading Wayland globals: {e}"))?;
        let qh = queue.handle();
        let compositor = CompositorState::bind(&globals, &qh)
            .map_err(|e| anyhow!("binding wl_compositor: {e}"))?;
        let shell = LayerShell::bind(&globals, &qh)
            .map_err(|e| anyhow!("compositor does not provide wlr-layer-shell: {e}"))?;
        let surface = compositor.create_surface(&qh);
        let layer =
            shell.create_layer_surface(&qh, surface, Layer::Bottom, Some("motifwall"), None);
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let region = compositor.wl_compositor().create_region(&qh, ());
        layer.wl_surface().set_input_region(Some(&region));
        region.destroy();
        layer.commit();
        let mut state = WaylandState {
            registry: RegistryState::new(&globals),
            outputs: OutputState::new(&globals, &qh),
            layer,
            width: 1,
            height: 1,
            configured: false,
            closed: false,
        };
        while !state.configured && !state.closed {
            queue
                .blocking_dispatch(&mut state)
                .map_err(|e| anyhow!("waiting for Wayland layer configure: {e}"))?;
        }
        if state.closed {
            return Err(anyhow!("Wayland compositor closed the MotifWall layer"));
        }
        let monitor = MonitorInfo {
            id: "wayland-output-0".into(),
            name: "Wayland output".into(),
            width: state.width,
            height: state.height,
            x: 0,
            y: 0,
            is_primary: true,
            scale_factor: 1.0,
        };
        Ok(Self {
            conn,
            queue,
            state,
            monitor,
        })
    }
}

#[cfg(target_os = "linux")]
impl WallpaperBackend for WaylandBackend {
    fn monitors(&self) -> &[MonitorInfo] {
        std::slice::from_ref(&self.monitor)
    }
    fn virtual_bounds(&self) -> (i32, i32, u32, u32) {
        (0, 0, self.monitor.width, self.monitor.height)
    }
    fn kind(&self) -> BackendKind {
        BackendKind::Wayland
    }
    fn surface_handles(&self, id: &str) -> Option<SurfaceHandles> {
        if id != self.monitor.id {
            return None;
        }
        let display = NonNull::new(self.conn.backend().display_ptr() as *mut _)?;
        let surface = NonNull::new(self.state.layer.wl_surface().id().as_ptr() as *mut _)?;
        Some(SurfaceHandles {
            display: RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display)),
            window: RawWindowHandle::Wayland(WaylandWindowHandle::new(surface)),
        })
    }
    fn poll_events(&mut self) -> Result<Vec<PlatformEvent>> {
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| anyhow!("dispatching Wayland events: {e}"))?;
        self.conn
            .flush()
            .map_err(|e| anyhow!("flushing Wayland requests: {e}"))?;
        if self.state.closed {
            return Ok(vec![PlatformEvent::CloseRequested]);
        }
        if self.state.width != self.monitor.width || self.state.height != self.monitor.height {
            self.monitor.width = self.state.width;
            self.monitor.height = self.state.height;
            return Ok(vec![PlatformEvent::SurfaceResized {
                monitor_id: self.monitor.id.clone(),
                width: self.monitor.width,
                height: self.monitor.height,
            }]);
        }
        Ok(Vec::new())
    }
}

