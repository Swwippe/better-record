//! Win32 side of the preview: the child HWND, and a subclass of the Tauri
//! window that places it synchronously with the window's own resizes and DPI
//! changes (ADR 0002).
//!
//! Everything here runs on the UI (main) thread, except [`Viewport`], a
//! thread-safe handle that dispatches onto it.

use std::cell::{Cell, RefCell};
use std::num::NonZeroIsize;
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, WebviewWindow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, MONITOR_DEFAULTTONEAREST, MonitorFromWindow, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, HWND_TOP, IDC_ARROW, IsIconic, LoadCursorW, MSG,
    PM_NOREMOVE, PM_QS_SENDMESSAGE, PeekMessageW, RegisterClassExW, SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SetWindowPos, WINDOW_EX_STYLE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
};
use windows::core::{PCWSTR, w};

use crate::dto::ViewportLayout;
use crate::error::AppError;
use crate::viewport::renderer::{Renderer, Shared, SurfaceHandle, Target};

const CLASS_NAME: PCWSTR = w!("BetterRecordPreview");
const SUBCLASS_ID: usize = 0x4252_5650; // "BRVP"
/// Upper bound on how long a resize may block the UI thread waiting for the
/// render thread, so that a stall never becomes a frozen window.
const RESIZE_SYNC_TIMEOUT: Duration = Duration::from_millis(50);
const RENDERER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[expect(clippy::needless_pass_by_value, reason = "a `map_err` adapter")]
fn win32(e: windows::core::Error) -> AppError {
    AppError::new(br_core::ErrorCode::Os, e.to_string())
}

/// Thread-safe handle kept in Tauri's state.
#[derive(Debug)]
pub struct Viewport {
    parent: isize,
    shared: Arc<Shared>,
}

impl Viewport {
    /// Creates the child window and its render thread. Main thread only.
    pub fn attach(app: &AppHandle, window: &WebviewWindow) -> Result<Self, AppError> {
        let parent = window.hwnd()?;
        // SAFETY: plain query of this module's handle.
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map_err(win32)?.into();
        register_class(hinstance)?;

        // Hidden until the web UI sends a visible layout.
        // SAFETY: valid class, parent and instance.
        let child = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS_NAME,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(win32)?;

        let raw = NonZeroIsize::new(child.0 as isize).ok_or_else(|| AppError::internal("null child window"))?;
        // SAFETY: the child is destroyed only after the renderer has been shut
        // down in the parent's WM_DESTROY (children are destroyed after it).
        let handle = unsafe { SurfaceHandle::new(raw) };
        let renderer = match Renderer::spawn(handle, app.clone()) {
            Ok(r) => r,
            Err(e) => {
                // SAFETY: the window was created above and is not used elsewhere.
                let _ = unsafe { DestroyWindow(child) };
                return Err(e);
            }
        };
        let shared = Arc::clone(renderer.shared());
        let host = Box::new(Host {
            parent,
            child,
            layout: Cell::new(None),
            renderer: RefCell::new(Some(renderer)),
        });
        let ref_data = Box::into_raw(host) as usize;
        // SAFETY: `ref_data` stays valid until the subclass removes itself in WM_NCDESTROY.
        let installed = unsafe { SetWindowSubclass(parent, Some(parent_subclass_proc), SUBCLASS_ID, ref_data) };
        if !installed.as_bool() {
            // SAFETY: the subclass was not installed, so the box is still ours.
            let host = unsafe { Box::from_raw(ref_data as *mut Host) };
            host.shutdown_renderer();
            // SAFETY: as above.
            let _ = unsafe { DestroyWindow(child) };
            return Err(win32(windows::core::Error::from_thread()));
        }
        Ok(Self {
            parent: parent.0 as isize,
            shared,
        })
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// The subclass follows the window by itself.
    pub fn follow(&self) {}

    /// The subclass stops drawing when the window goes away.
    pub fn shutdown(&self) {}

    pub fn set_layout(&self, app: &AppHandle, layout: ViewportLayout) -> Result<(), AppError> {
        let layout = layout.validate()?;
        let parent = self.parent;
        app.run_on_main_thread(move || {
            let updated = with_host(HWND(parent as *mut _), |host| {
                host.layout.set(Some(layout));
                host.relayout(false);
            });
            if updated.is_none() {
                tracing::warn!("the preview host is gone; layout ignored");
            }
        })?;
        Ok(())
    }
}

struct Host {
    parent: HWND,
    child: HWND,
    layout: Cell<Option<ViewportLayout>>,
    renderer: RefCell<Option<Renderer>>,
}

impl Host {
    /// Places the child from the parent's client size, DPI and the layout.
    /// With `lockstep`, waits (bounded) until a frame of the new size is on
    /// screen, so that the window's resize and the preview move together.
    fn relayout(&self, lockstep: bool) {
        let Some(layout) = self.layout.get() else { return };
        let Ok(renderer) = self.renderer.try_borrow() else {
            return;
        };
        let Some(renderer) = renderer.as_ref() else { return };

        let mut client = RECT::default();
        // SAFETY: valid window and out-pointer.
        if let Err(e) = unsafe { GetClientRect(self.parent, &mut client) } {
            tracing::warn!("GetClientRect failed: {e}");
            return;
        }
        // SAFETY: plain query on a valid window.
        let dpi = unsafe { GetDpiForWindow(self.parent) };
        let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };

        // Each edge rounded on its own, as the browser snaps layout boxes.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "insets are validated to at most 16384 CSS px"
        )]
        let px = |css: f64| (css * scale).round() as i32;
        let x0 = px(layout.left);
        let y0 = px(layout.top);
        let width = (client.right - px(layout.right) - x0).max(0);
        let height = (client.bottom - px(layout.bottom) - y0).max(0);
        // SAFETY: plain query on a valid window.
        let minimized = unsafe { IsIconic(self.parent) }.as_bool();
        let visible = layout.visible && width > 0 && height > 0 && !minimized;

        let flags: SET_WINDOW_POS_FLAGS =
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        // SAFETY: valid child window.
        if let Err(e) = unsafe { SetWindowPos(self.child, Some(HWND_TOP), x0, y0, width, height, flags) } {
            tracing::warn!("SetWindowPos failed: {e}");
            return;
        }
        // SAFETY: plain query on a valid window.
        let monitor = unsafe { MonitorFromWindow(self.parent, MONITOR_DEFAULTTONEAREST) };

        tracing::debug!(
            "preview layout: client {}x{}, child at ({x0}, {y0}) {width}x{height}, visible {visible}, minimized {minimized}",
            client.right,
            client.bottom
        );
        let shared = renderer.shared();
        let generation = shared.request(Target {
            width: width.unsigned_abs(),
            height: height.unsigned_abs(),
            scale,
            visible,
            monitor: monitor.0 as isize,
        });
        if lockstep && visible {
            shared.wait_presented(generation, RESIZE_SYNC_TIMEOUT, pump_sent_messages);
        }
    }

    fn shutdown_renderer(&self) {
        let Ok(mut slot) = self.renderer.try_borrow_mut() else {
            tracing::error!("renderer busy during shutdown");
            return;
        };
        if let Some(renderer) = slot.take() {
            renderer.shutdown(RENDERER_SHUTDOWN_TIMEOUT, pump_sent_messages);
        }
    }
}

/// Runs `f` with the host attached to `parent`, if any. Main thread only.
fn with_host<R>(parent: HWND, f: impl FnOnce(&Host) -> R) -> Option<R> {
    let mut ref_data = 0usize;
    // SAFETY: valid out-pointer; only reads the subclass data.
    let found = unsafe { GetWindowSubclass(parent, Some(parent_subclass_proc), SUBCLASS_ID, Some(&mut ref_data)) };
    if !found.as_bool() || ref_data == 0 {
        return None;
    }
    // SAFETY: `ref_data` is the Box<Host> installed by `attach`, alive until WM_NCDESTROY.
    let host = unsafe { &*(ref_data as *const Host) };
    Some(f(host))
}

/// Delivers messages other threads sent to this one with `SendMessage` (DXGI
/// may), without dispatching posted messages: the UI thread can wait on the
/// render thread without risking a deadlock with the driver.
fn pump_sent_messages() {
    let mut msg = MSG::default();
    // SAFETY: valid out-pointer; nothing is removed from the queue.
    let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE) };
}

unsafe extern "system" fn parent_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    ref_data: usize,
) -> LRESULT {
    // Tauri handles the message first; the preview follows its layout.
    // SAFETY: forwards the message unchanged to the next procedure.
    let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    // SAFETY: see `with_host`. Only shared references are created, so
    // re-entrant messages (pumped during a lock-step wait) cannot alias.
    let host = unsafe { &*(ref_data as *const Host) };
    match msg {
        WM_SIZE | WM_DPICHANGED => host.relayout(true),
        // Children are destroyed after the parent's WM_DESTROY: stop rendering
        // while the child, and so the swapchain's target, still exists.
        WM_DESTROY => host.shutdown_renderer(),
        WM_NCDESTROY => {
            // SAFETY: removes the subclass installed by `attach`.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(parent_subclass_proc), SUBCLASS_ID) };
            // SAFETY: the subclass is gone; nothing refers to the box any more.
            drop(unsafe { Box::from_raw(ref_data as *mut Host) });
        }
        _ => {}
    }
    result
}

unsafe extern "system" fn child_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // The swapchain owns every pixel; GDI never paints behind it.
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: validates the update region of this window.
            let _ = unsafe { BeginPaint(hwnd, &mut ps) };
            // SAFETY: matches BeginPaint.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        // SAFETY: default handling of every other message.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn register_class(hinstance: HINSTANCE) -> Result<(), AppError> {
    let class = WNDCLASSEXW {
        cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
        lpfnWndProc: Some(child_wndproc),
        hInstance: hinstance,
        // SAFETY: a system cursor; no module needed.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(win32)?,
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    // SAFETY: the description is valid for the call.
    if unsafe { RegisterClassExW(&class) } == 0 {
        // SAFETY: plain query.
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(win32(windows::core::Error::from(err.to_hresult())));
        }
    }
    Ok(())
}
