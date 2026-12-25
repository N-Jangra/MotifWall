//! Fullscreen-on-top windows for the MotifSaver screensaver, one per monitor.
//! Managed (not override-redirect) X11 windows, so that under XWayland the
//! compositor gives them keyboard focus. The wallpaper backend is separate.

use crate::{linux::query_monitors, MonitorInfo, SurfaceHandles};
use anyhow::{anyhow, Result};
use as_raw_xcb_connection::AsRawXcbConnection;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, XcbDisplayHandle, XcbWindowHandle};
use std::ffi::c_void;
use std::num::NonZeroU32;
use std::ptr::NonNull;
use x11rb::connection::Connection;
use x11rb::protocol::randr::{ConnectionExt as _, NotifyMask};
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, GrabMode,
    GrabStatus, PropMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::xcb_ffi::XCBConnection;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        _NET_ACTIVE_WINDOW,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_ABOVE,
    }
}

/// Input that matters to a screensaver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SaverEvent {
    KeyPress,
    KeyRelease,
    /// Mouse buttons, scroll steps and (emulated by the X server) touches.
    ButtonPress,
    ButtonRelease,
    /// Pointer position in screen coordinates.
    Motion(i32, i32),
    FocusIn,
    FocusOut,
    Close,
    /// A window changed size.
    Resized { window: u32, width: u32, height: u32 },
    /// The screen layout may have changed; ask `monitors_changed`.
    ScreensChanged,
}

pub struct SaverWindows {
    conn: XCBConnection,
    root: u32,
    atoms: Atoms,
    screen_num: usize,
    windows: Vec<(MonitorInfo, u32)>,
    cursor: u32,
    last_key: std::cell::Cell<u32>,
}

impl SaverWindows {
    /// Opens a black fullscreen window with no cursor on every monitor.
    pub fn open() -> Result<Self> {
        Self::create(true)
    }

    /// Opens one ordinary window, with a title bar and cursor, for previews.
    pub fn open_preview() -> Result<Self> {
        Self::create(false)
    }

    fn create(fullscreen: bool) -> Result<Self> {
        let (conn, screen_num) =
            XCBConnection::connect(None).map_err(|e| anyhow!("connecting to X11: {e}"))?;
        let atoms = Atoms::new(&conn)?.reply()?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;

        // A cursor made from an empty mask is invisible.
        let pixmap = conn.generate_id()?;
        conn.create_pixmap(1, pixmap, root, 1, 1)?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, pixmap, &Default::default())?;
        conn.poly_fill_rectangle(pixmap, gc, &[x11rb::protocol::xproto::Rectangle {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        }])?;
        // The GC's default foreground is 0, so the pixel is now clear.
        let cursor = conn.generate_id()?;
        conn.create_cursor(cursor, pixmap, pixmap, 0, 0, 0, 0, 0, 0, 0, 0)?;
        conn.free_gc(gc)?;
        conn.free_pixmap(pixmap)?;

        let mut windows = Vec::new();
        let mut monitors = query_monitors(&conn, screen_num)?;
        if !fullscreen {
            monitors.sort_by_key(|m| !m.is_primary);
            monitors.truncate(1);
            for m in &mut monitors {
                (m.x, m.y) = (m.x + m.width as i32 / 6, m.y + m.height as i32 / 6);
                (m.width, m.height) = (m.width * 2 / 3, m.height * 2 / 3);
                m.name = "preview".into();
            }
        }
        for monitor in monitors {
            let window = conn.generate_id()?;
            conn.create_window(
                screen.root_depth,
                window,
                root,
                monitor.x as i16,
                monitor.y as i16,
                monitor.width as u16,
                monitor.height as u16,
                0,
                WindowClass::INPUT_OUTPUT,
                screen.root_visual,
                &CreateWindowAux::new()
                    .background_pixel(screen.black_pixel)
                    .cursor(if fullscreen { cursor } else { x11rb::NONE })
                    .event_mask(
                        EventMask::KEY_PRESS
                            | EventMask::KEY_RELEASE
                            | EventMask::BUTTON_PRESS
                            | EventMask::BUTTON_RELEASE
                            | EventMask::POINTER_MOTION
                            | EventMask::ENTER_WINDOW
                            | EventMask::FOCUS_CHANGE
                            | EventMask::STRUCTURE_NOTIFY,
                    ),
            )?;
            let mut hints = WmSizeHints::new();
            hints.position = Some((WmSizeHintsSpecification::UserSpecified, monitor.x, monitor.y));
            hints.size = Some((
                WmSizeHintsSpecification::UserSpecified,
                monitor.width as i32,
                monitor.height as i32,
            ));
            hints.set_normal_hints(&conn, window)?;
            conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"motifsaver\0motifsaver\0",
            )?;
            conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"MotifSaver",
            )?;
            conn.change_property32(
                PropMode::REPLACE,
                window,
                atoms.WM_PROTOCOLS,
                AtomEnum::ATOM,
                &[atoms.WM_DELETE_WINDOW],
            )?;
            // Set before mapping, so the window manager applies it from the start.
            if fullscreen { conn.change_property32(
                PropMode::REPLACE,
                window,
                atoms._NET_WM_STATE,
                AtomEnum::ATOM,
                &[atoms._NET_WM_STATE_FULLSCREEN, atoms._NET_WM_STATE_ABOVE],
            )?; }
            conn.map_window(window)?;
            windows.push((monitor, window));
        }

        let this = Self { conn, root, atoms, screen_num, windows, cursor, last_key: Default::default() };
        if fullscreen {
            this.conn.randr_select_input(root, NotifyMask::SCREEN_CHANGE)?;
        }
        this.request_focus()?;
        Ok(this)
    }

    /// Asks the window manager to focus the window on the primary monitor.
    pub fn request_focus(&self) -> Result<()> {
        let target = self
            .windows
            .iter()
            .find(|(m, _)| m.is_primary)
            .or_else(|| self.windows.first());
        let Some(&(_, window)) = target else {
            return Err(anyhow!("no monitors found"));
        };
        // Source 2 ("pager") is honoured despite focus-stealing prevention.
        let message = ClientMessageEvent::new(32, window, self.atoms._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
        self.conn.send_event(
            false,
            self.root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            message,
        )?;
        self.conn.flush()?;
        Ok(())
    }

    /// Whether monitors were plugged in, removed or rearranged since opening.
    pub fn monitors_changed(&self) -> Result<bool> {
        let layout = |m: &MonitorInfo| (m.name.clone(), m.x, m.y, m.width, m.height);
        let now = query_monitors(&self.conn, self.screen_num)?;
        Ok(!now.iter().map(layout).eq(self.windows.iter().map(|(m, _)| layout(m))))
    }

    /// Each monitor with the id of the window covering it.
    pub fn windows(&self) -> &[(MonitorInfo, u32)] {
        &self.windows
    }

    /// Sends all pointer input here, even over windows that other programs put
    /// inside ours. False until the windows are on screen, so try again.
    pub fn grab_pointer(&self) -> Result<bool> {
        let Some(&(_, window)) = self.windows.first() else {
            return Ok(false);
        };
        let mask = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
        let reply = self
            .conn
            .grab_pointer(
                false,
                window,
                mask,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                x11rb::NONE,
                self.cursor,
                x11rb::CURRENT_TIME,
            )?
            .reply()?;
        Ok(reply.status == GrabStatus::SUCCESS)
    }

    /// What a renderer needs to draw into a window. Valid while `self` is.
    pub fn surface_handles(&self, window: u32) -> Option<SurfaceHandles> {
        let connection = NonNull::new(self.conn.as_raw_xcb_connection().cast::<c_void>())?;
        let handle = XcbWindowHandle::new(NonZeroU32::new(window)?);
        Some(SurfaceHandles {
            display: RawDisplayHandle::Xcb(XcbDisplayHandle::new(
                Some(connection),
                self.screen_num as i32,
            )),
            window: RawWindowHandle::Xcb(handle),
        })
    }

    /// The keysym of the key in the last `KeyPress`.
    pub fn last_key(&self) -> u32 {
        self.last_key.get()
    }

    pub fn set_title(&self, title: &str) -> Result<()> {
        for &(_, window) in &self.windows {
            self.conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            )?;
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Whether one of our windows has keyboard focus.
    pub fn has_focus(&self) -> Result<bool> {
        let focus = self.conn.get_input_focus()?.reply()?.focus;
        Ok(self.windows.iter().any(|&(_, w)| w == focus))
    }

    /// The next pending event, without blocking.
    pub fn poll(&self) -> Result<Option<SaverEvent>> {
        while let Some(event) = self.conn.poll_for_event()? {
            return Ok(Some(match event {
                Event::KeyPress(e) => {
                    let mapping = self.conn.get_keyboard_mapping(e.detail, 1)?.reply()?;
                    self.last_key.set(mapping.keysyms.first().copied().unwrap_or(0));
                    SaverEvent::KeyPress
                }
                Event::KeyRelease(_) => SaverEvent::KeyRelease,
                Event::ButtonPress(_) => SaverEvent::ButtonPress,
                Event::ButtonRelease(_) => SaverEvent::ButtonRelease,
                Event::MotionNotify(e) => SaverEvent::Motion(e.root_x.into(), e.root_y.into()),
                Event::EnterNotify(e) => SaverEvent::Motion(e.root_x.into(), e.root_y.into()),
                Event::FocusIn(_) => SaverEvent::FocusIn,
                Event::ConfigureNotify(e) => SaverEvent::Resized {
                    window: e.window,
                    width: e.width.into(),
                    height: e.height.into(),
                },
                Event::FocusOut(_) => SaverEvent::FocusOut,
                Event::RandrScreenChangeNotify(_) => SaverEvent::ScreensChanged,
                Event::ClientMessage(e)
                    if e.data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW =>
                {
                    SaverEvent::Close
                }
                _ => continue,
            }));
        }
        Ok(None)
    }
}
