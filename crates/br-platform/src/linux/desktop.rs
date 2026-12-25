//! The displays and windows of an X server.

use br_core::{DisplayId, PhysicalRect, ScaleFactor, WindowId};
use x11rb::connection::Connection;
use x11rb::properties::WmClass;
use x11rb::protocol::composite::{self, ConnectionExt as _};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageOrder, MapState, Pixmap, Window};
use x11rb::rust_connection::RustConnection;

use super::failed;
use crate::{DisplayInfo, PlatformError, WindowInfo};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        EDID,
        UTF8_STRING,
        _GTK_FRAME_EXTENTS,
        _NET_CLIENT_LIST_STACKING,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WORKAREA,
    }
}

/// A connection to the X server.
pub struct Desktop {
    connection: RustConnection,
    root: Window,
    atoms: Atoms,
    scale: ScaleFactor,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desktop")
            .field("scale", &self.scale)
            .finish_non_exhaustive()
    }
}

/// Where a window is, and what to read to get its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowPlace {
    /// The window with its title bar, as the window manager made it.
    pub frame: Window,
    /// The visible part, in the coordinates of the screen.
    pub on_screen: PhysicalRect,
    /// The same part, inside the picture of `frame`.
    pub picture: PhysicalRect,
}

/// The picture of a window, kept by the X server even where others cover it.
#[derive(Debug)]
pub struct Redirected<'a> {
    desktop: &'a Desktop,
    pixmap: Pixmap,
}

impl Redirected<'_> {
    pub fn pixmap(&self) -> Pixmap {
        self.pixmap
    }
}

impl Drop for Redirected<'_> {
    fn drop(&mut self) {
        let _ = self.desktop.connection.free_pixmap(self.pixmap);
    }
}

impl Desktop {
    pub fn open() -> Result<Self, PlatformError> {
        let (connection, screen) = x11rb::connect(None)
            .map_err(|_| PlatformError::Unsupported("no X server answers (Wayland-only session?)"))?;
        let setup = connection.setup();
        let screen = &setup.roots[screen];
        let format = setup.pixmap_formats.iter().find(|f| f.depth == screen.root_depth);
        // What every desktop of the last twenty years uses.
        if setup.image_byte_order != ImageOrder::LSB_FIRST || format.is_none_or(|f| f.bits_per_pixel != 32) {
            return Err(PlatformError::Unsupported("the pixel format of this X server"));
        }
        let root = screen.root;
        let atoms = Atoms::new(&connection)
            .map_err(failed("InternAtom"))?
            .reply()
            .map_err(failed("InternAtom"))?;
        let scale = x11rb::resource_manager::new_from_default(&connection)
            .ok()
            .and_then(|db| db.get_value::<f64>("Xft.dpi", "").ok().flatten())
            .and_then(|dpi| ScaleFactor::new(dpi / 96.0))
            .unwrap_or(ScaleFactor::IDENTITY);
        Ok(Self {
            connection,
            root,
            atoms,
            scale,
        })
    }

    pub fn connection(&self) -> &RustConnection {
        &self.connection
    }

    pub fn root(&self) -> Window {
        self.root
    }

    /// X11 has one for the whole desktop.
    pub fn scale(&self) -> ScaleFactor {
        self.scale
    }

    fn values(&self, window: Window, property: u32, kind: AtomEnum) -> Option<Vec<u32>> {
        let reply = self
            .connection
            .get_property(false, window, property, kind, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        Some(reply.value32()?.collect())
    }

    pub(super) fn displays(&self) -> Result<Vec<DisplayInfo>, PlatformError> {
        let monitors = self
            .connection
            .randr_get_monitors(self.root, true)
            .map_err(failed("RandR::GetMonitors"))?
            .reply()
            .map_err(failed("RandR::GetMonitors"))?;
        let resources = self
            .connection
            .randr_get_screen_resources_current(self.root)
            .map_err(failed("RandR::GetScreenResourcesCurrent"))?
            .reply()
            .map_err(failed("RandR::GetScreenResourcesCurrent"))?;
        let work_area = self.work_area();
        let mut displays = Vec::new();
        for m in &monitors.monitors {
            let bounds = PhysicalRect::new(i32::from(m.x), i32::from(m.y), m.width.into(), m.height.into());
            let connector = self.atom_name(m.name).unwrap_or_default();
            let output = m.outputs.first().copied();
            displays.push(DisplayInfo {
                name: output
                    .and_then(|o| self.model_name(o))
                    .unwrap_or_else(|| connector.clone()),
                bounds,
                work_area: work_area.and_then(|w| w.intersection(bounds)).unwrap_or(bounds),
                scale: self.scale,
                refresh_hz: output.and_then(|o| self.refresh_rate(o, &resources)),
                is_primary: m.primary,
                is_internal: ["eDP", "LVDS", "DSI"].iter().any(|p| connector.starts_with(p)),
                id: DisplayId::new(connector),
            });
        }
        // Without a primary one, the first is.
        displays.sort_by_key(|d| (!d.is_primary, d.bounds.x, d.bounds.y));
        if let Some(first) = displays.first_mut() {
            first.is_primary = true;
        }
        Ok(displays)
    }

    pub fn display_geometry(&self, id: &DisplayId) -> Option<(PhysicalRect, ScaleFactor)> {
        let monitors = self.connection.randr_get_monitors(self.root, true).ok()?.reply().ok()?;
        monitors
            .monitors
            .iter()
            .find(|m| self.atom_name(m.name).as_deref() == Some(id.as_str()))
            .map(|m| {
                let rect = PhysicalRect::new(i32::from(m.x), i32::from(m.y), m.width.into(), m.height.into());
                (rect, self.scale)
            })
    }

    fn atom_name(&self, atom: u32) -> Option<String> {
        let reply = self.connection.get_atom_name(atom).ok()?.reply().ok()?;
        String::from_utf8(reply.name).ok()
    }

    /// The desktop without its bars, over all the displays.
    fn work_area(&self) -> Option<PhysicalRect> {
        let v = self.values(self.root, self.atoms._NET_WORKAREA, AtomEnum::CARDINAL)?;
        let &[x, y, width, height, ..] = v.as_slice() else {
            return None;
        };
        Some(PhysicalRect::new(x.cast_signed(), y.cast_signed(), width, height))
    }

    /// What the display calls itself.
    fn model_name(&self, output: randr::Output) -> Option<String> {
        let edid = self
            .connection
            .randr_get_output_property(output, self.atoms.EDID, AtomEnum::ANY, 0, 64, false, false)
            .ok()?
            .reply()
            .ok()?
            .data;
        edid_name(&edid)
    }

    fn refresh_rate(&self, output: randr::Output, resources: &randr::GetScreenResourcesCurrentReply) -> Option<f64> {
        let time = resources.config_timestamp;
        let output = self.connection.randr_get_output_info(output, time).ok()?.reply().ok()?;
        let crtc = self
            .connection
            .randr_get_crtc_info(output.crtc, time)
            .ok()?
            .reply()
            .ok()?;
        let mode = resources.modes.iter().find(|m| m.id == crtc.mode)?;
        let pixels = f64::from(mode.htotal) * f64::from(mode.vtotal);
        (pixels > 0.0 && mode.dot_clock > 0).then(|| f64::from(mode.dot_clock) / pixels)
    }

    pub(super) fn windows(&self) -> Result<Vec<WindowInfo>, PlatformError> {
        let displays = self.displays()?;
        // From the back to the front, when there is a window manager.
        let mut list = self
            .values(self.root, self.atoms._NET_CLIENT_LIST_STACKING, AtomEnum::WINDOW)
            .unwrap_or_default();
        if list.is_empty() {
            list = self
                .connection
                .query_tree(self.root)
                .map_err(failed("QueryTree"))?
                .reply()
                .map_err(failed("QueryTree"))?
                .children;
        }
        Ok(list
            .into_iter()
            .rev()
            .filter_map(|w| self.window_info(w, &displays))
            .collect())
    }

    fn window_info(&self, window: Window, displays: &[DisplayInfo]) -> Option<WindowInfo> {
        let title = self.title(window).filter(|t| !t.trim().is_empty())?;
        let process_id = self
            .values(window, self.atoms._NET_WM_PID, AtomEnum::CARDINAL)
            .and_then(|v| v.first().copied())
            .unwrap_or(0);
        let kinds = self
            .values(window, self.atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM)
            .unwrap_or_default();
        let states = self
            .values(window, self.atoms._NET_WM_STATE, AtomEnum::ATOM)
            .unwrap_or_default();
        if process_id == std::process::id()
            || states.contains(&self.atoms._NET_WM_STATE_SKIP_TASKBAR)
            || kinds.contains(&self.atoms._NET_WM_WINDOW_TYPE_DOCK)
            || kinds.contains(&self.atoms._NET_WM_WINDOW_TYPE_DESKTOP)
        {
            return None;
        }
        let bounds = self
            .window_place(WindowId::from_raw(window.into()))
            .map(|p| p.on_screen);
        let is_minimized = states.contains(&self.atoms._NET_WM_STATE_HIDDEN);
        if bounds.is_none() && !is_minimized {
            return None;
        }
        let display = bounds.and_then(|b| {
            displays
                .iter()
                .filter_map(|d| d.bounds.intersection(b).map(|i| (i.size().area(), d)))
                .max_by_key(|(area, _)| *area)
                .map(|(_, d)| d.id.clone())
        });
        Some(WindowInfo {
            id: WindowId::from_raw(window.into()),
            title,
            process_id,
            executable: self.executable(window, process_id),
            bounds,
            display,
            is_minimized,
        })
    }

    pub fn title(&self, window: Window) -> Option<String> {
        let read = |property: u32, kind: u32| {
            let reply = self
                .connection
                .get_property(false, window, property, kind, 0, 1024)
                .ok()?
                .reply()
                .ok()?;
            (!reply.value.is_empty()).then(|| String::from_utf8_lossy(&reply.value).into_owned())
        };
        read(self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING)
            .or_else(|| read(AtomEnum::WM_NAME.into(), AtomEnum::ANY.into()))
    }

    fn executable(&self, window: Window, process_id: u32) -> Option<String> {
        let program = std::fs::read_link(format!("/proc/{process_id}/exe"))
            .ok()
            .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
        program.or_else(|| {
            let class = WmClass::get(&self.connection, window).ok()?.reply().ok()??;
            Some(String::from_utf8_lossy(class.class()).into_owned())
        })
    }

    /// `None` while the window is not shown, or once it is closed.
    pub fn window_place(&self, id: WindowId) -> Option<WindowPlace> {
        let client = Window::try_from(id.as_raw()).ok()?;
        let attributes = self.connection.get_window_attributes(client).ok()?.reply().ok()?;
        if attributes.map_state != MapState::VIEWABLE {
            return None;
        }
        // Up to what is directly on the desktop: the frame around it.
        let mut frame = client;
        loop {
            let tree = self.connection.query_tree(frame).ok()?.reply().ok()?;
            if tree.parent == tree.root || tree.parent == x11rb::NONE {
                break;
            }
            frame = tree.parent;
        }
        let g = self.connection.get_geometry(frame).ok()?.reply().ok()?;
        let border = i32::from(g.border_width);
        // Applications that draw their own title bar draw a shadow too, which
        // is not part of the window.
        let shadow = self
            .values(client, self.atoms._GTK_FRAME_EXTENTS, AtomEnum::CARDINAL)
            .and_then(|v| <[u32; 4]>::try_from(v).ok())
            .unwrap_or_default();
        let [left, right, top, bottom] = shadow;
        let width = u32::from(g.width).checked_sub(left.checked_add(right)?)?;
        let height = u32::from(g.height).checked_sub(top.checked_add(bottom)?)?;
        let (inner_x, inner_y) = (border + i32::try_from(left).ok()?, border + i32::try_from(top).ok()?);
        let place = WindowPlace {
            frame,
            on_screen: PhysicalRect::new(i32::from(g.x) + inner_x, i32::from(g.y) + inner_y, width, height),
            picture: PhysicalRect::new(inner_x, inner_y, width, height),
        };
        (!place.on_screen.is_empty()).then_some(place)
    }

    pub fn window_geometry(&self, id: WindowId) -> Option<(PhysicalRect, ScaleFactor)> {
        self.window_place(id).map(|p| (p.on_screen, self.scale))
    }

    /// Whether the window still exists, shown or not.
    pub fn window_exists(&self, id: WindowId) -> bool {
        Window::try_from(id.as_raw()).is_ok_and(|w| {
            self.connection
                .get_window_attributes(w)
                .is_ok_and(|cookie| cookie.reply().is_ok())
        })
    }

    /// The picture of a whole window, as it is now. It has to be asked for
    /// again when the window changes size.
    pub fn redirect(&self, frame: Window) -> Result<Redirected<'_>, PlatformError> {
        self.connection
            .composite_query_version(0, 4)
            .map_err(failed("Composite::QueryVersion"))?
            .reply()
            .map_err(failed("Composite::QueryVersion"))?;
        self.connection
            .composite_redirect_window(frame, composite::Redirect::AUTOMATIC)
            .map_err(failed("Composite::RedirectWindow"))?
            .check()
            .map_err(failed("Composite::RedirectWindow"))?;
        self.pixmap_of(frame)
    }

    /// Like [`redirect`](Self::redirect), for a window that already is.
    pub fn pixmap_of(&self, frame: Window) -> Result<Redirected<'_>, PlatformError> {
        let pixmap = self
            .connection
            .generate_id()
            .map_err(failed("allocating a pixmap id"))?;
        self.connection
            .composite_name_window_pixmap(frame, pixmap)
            .map_err(failed("Composite::NameWindowPixmap"))?
            .check()
            .map_err(failed("Composite::NameWindowPixmap"))?;
        Ok(Redirected { desktop: self, pixmap })
    }
}

/// The name in the description that a display gives of itself.
fn edid_name(edid: &[u8]) -> Option<String> {
    // Four descriptors of 18 bytes; the name has the tag 0xFC.
    let text = (0..4)
        .filter_map(|i| edid.get(54 + i * 18..72 + i * 18))
        .find(|d| d[..5] == [0, 0, 0, 0xFC, 0])
        .map(|d| &d[5..])?;
    let name: String = text
        .iter()
        .take_while(|&&c| c != b'\n')
        .map(|&c| char::from(c))
        .filter(|c| !c.is_control())
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_display_is_read() {
        let mut edid = vec![0u8; 128];
        edid[72..90].copy_from_slice(b"\0\0\0\xFC\0DELL U2723QE\n");
        assert_eq!(edid_name(&edid).as_deref(), Some("DELL U2723QE"));
        assert_eq!(edid_name(&edid[..80]), None);
        assert_eq!(edid_name(&[]), None);
    }
}
