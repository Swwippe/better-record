//! Win32 side: the child HWND, and a subclass of the Tauri window that keeps the
//! child placed synchronously with the parent's own resize and DPI changes.
//!
//! Everything in this module runs on the UI (main) thread, except
//! [`Viewport`], which is a thread-safe handle that dispatches onto it.

use std::cell::{Cell, RefCell};
use std::num::NonZeroIsize;
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, HWND_TOP, IsIconic, LoadCursorW, MSG,
    PM_NOREMOVE, PM_QS_SENDMESSAGE, PeekMessageW, RegisterClassExW, SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SetWindowPos, IDC_ARROW, WINDOW_EX_STYLE, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS,
};
use windows::core::{PCWSTR, w};

use super::renderer::{Renderer, SurfaceHandle, Target};
use super::{Insets, ViewportError};

const CLASS_NAME: PCWSTR = w!("BetterRecordViewport");
const SUBCLASS_ID: usize = 0x4252_5650; // "BRVP"
/// Upper bound on how long a resize may block the UI thread waiting for the
/// render thread. Prevents a stall from turning into a frozen window.
const RESIZE_SYNC_TIMEOUT: Duration = Duration::from_millis(50);
const RENDERER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

pub const STATS_EVENT: &str = "viewport://stats";
pub const ERROR_EVENT: &str = "viewport://error";

/// Thread-safe handle stored in Tauri state.
pub struct Viewport {
    parent: isize,
}

impl Viewport {
    /// Creates the child window and its render thread. Must run on the main thread.
    pub fn attach(app: &AppHandle, parent: HWND) -> Result<Self, ViewportError> {
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        register_class(hinstance)?;

        // Created hidden: it is shown once the web UI has sent its first insets.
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
            )?
        };

        let reporter = {
            let app = app.clone();
            Box::new(move |r: Result<_, String>| {
                let emitted = match r {
                    Ok(stats) => {
                        tracing::debug!(target: "viewport::stats", ?stats);
                        app.emit(STATS_EVENT, stats)
                    }
                    Err(message) => app.emit(ERROR_EVENT, message),
                };
                if let Err(e) = emitted {
                    tracing::warn!("could not emit viewport event: {e}");
                }
            })
        };
        let hwnd = NonZeroIsize::new(child.0 as isize).ok_or(ViewportError::NotAttached)?;
        // SAFETY: the child is destroyed only after the renderer has been shut
        // down in the parent's WM_DESTROY (children are destroyed after it).
        let renderer = match Renderer::spawn(unsafe { SurfaceHandle::new(hwnd) }, reporter) {
            Ok(r) => r,
            Err(e) => {
                let _ = unsafe { DestroyWindow(child) };
                return Err(e);
            }
        };

        let host = Box::new(Host {
            parent,
            child,
            insets: Cell::new(None),
            sync_resize: Cell::new(true),
            renderer: RefCell::new(Some(renderer)),
        });
        let ref_data = Box::into_raw(host) as usize;
        if !unsafe { SetWindowSubclass(parent, Some(parent_subclass_proc), SUBCLASS_ID, ref_data) }.as_bool() {
            // SAFETY: the subclass was not installed, so we still own the box.
            let host = unsafe { Box::from_raw(ref_data as *mut Host) };
            host.shutdown_renderer();
            let _ = unsafe { DestroyWindow(child) };
            return Err(windows::core::Error::from_thread().into());
        }
        Ok(Self { parent: parent.0 as isize })
    }

    pub fn set_insets(&self, app: &AppHandle, insets: Insets) -> Result<(), ViewportError> {
        let insets = insets.validate()?;
        self.on_main_thread(app, move |host| {
            host.insets.set(Some(insets));
            host.relayout(false);
        })
    }

    pub fn set_sync_resize(&self, app: &AppHandle, enabled: bool) -> Result<(), ViewportError> {
        self.on_main_thread(app, move |host| host.sync_resize.set(enabled))
    }

    fn on_main_thread(&self, app: &AppHandle, f: impl FnOnce(&Host) + Send + 'static) -> Result<(), ViewportError> {
        let parent = self.parent;
        app.run_on_main_thread(move || {
            if with_host(HWND(parent as *mut _), f).is_none() {
                tracing::warn!("viewport host is gone; ignoring update");
            }
        })?;
        Ok(())
    }
}

struct Host {
    parent: HWND,
    child: HWND,
    insets: Cell<Option<Insets>>,
    sync_resize: Cell<bool>,
    renderer: RefCell<Option<Renderer>>,
}

impl Host {
    /// Places the child from the current parent client size, DPI and insets.
    /// With `lockstep`, waits (bounded) until a frame of the new size is on screen
    /// so that the parent's resize and our content advance together.
    fn relayout(&self, lockstep: bool) {
        let Some(insets) = self.insets.get() else { return };
        let Ok(renderer) = self.renderer.try_borrow() else { return };
        let Some(renderer) = renderer.as_ref() else { return };

        let mut client = RECT::default();
        if let Err(e) = unsafe { GetClientRect(self.parent, &mut client) } {
            tracing::warn!("GetClientRect failed: {e}");
            return;
        }
        let dpi = unsafe { GetDpiForWindow(self.parent) };
        let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };

        // Round each edge independently, like the browser snaps layout boxes.
        let px = |css: f64| (css * scale).round() as i32;
        let x0 = px(insets.left);
        let y0 = px(insets.top);
        let width = (client.right - px(insets.right) - x0).max(0);
        let height = (client.bottom - px(insets.bottom) - y0).max(0);
        let visible = width > 0 && height > 0 && !unsafe { IsIconic(self.parent) }.as_bool();

        let flags: SET_WINDOW_POS_FLAGS =
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        if let Err(e) = unsafe { SetWindowPos(self.child, Some(HWND_TOP), x0, y0, width, height, flags) } {
            tracing::warn!("SetWindowPos failed: {e}");
            return;
        }

        let shared = renderer.shared();
        let generation =
            shared.request(Target { width: width as u32, height: height as u32, scale, visible });
        if lockstep && visible && self.sync_resize.get() {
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
    let found =
        unsafe { GetWindowSubclass(parent, Some(parent_subclass_proc), SUBCLASS_ID, Some(&mut ref_data)) };
    // SAFETY: ref_data is the Box<Host> installed by `attach`, alive until WM_NCDESTROY.
    (found.as_bool() && ref_data != 0).then(|| f(unsafe { &*(ref_data as *const Host) }))
}

/// Delivers messages that other threads sent to this thread with `SendMessage`
/// (DXGI may do so) without dispatching posted messages. Lets the UI thread
/// wait on the render thread without risking a deadlock.
fn pump_sent_messages() {
    let mut msg = MSG::default();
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
    // Let tao / wry handle the message first, then follow their layout.
    let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    // SAFETY: see `with_host`. Only shared references are created, so re-entrant
    // messages (pumped during a lock-step wait) cannot alias a `&mut`.
    let host = unsafe { &*(ref_data as *const Host) };
    match msg {
        WM_SIZE | WM_DPICHANGED => host.relayout(true),
        // Children are destroyed after the parent's WM_DESTROY: stop rendering
        // while the child HWND, and therefore the swapchain target, still exist.
        WM_DESTROY => host.shutdown_renderer(),
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(parent_subclass_proc), SUBCLASS_ID);
            drop(Box::from_raw(ref_data as *mut Host));
        },
        _ => {}
    }
    result
}

unsafe extern "system" fn child_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // The swapchain owns every pixel; GDI must never paint behind it.
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn register_class(hinstance: HINSTANCE) -> Result<(), ViewportError> {
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(child_wndproc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(windows::core::Error::from(err.to_hresult()).into());
        }
    }
    Ok(())
}
