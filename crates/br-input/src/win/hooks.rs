//! The hook thread: low-level mouse and keyboard hooks, plus a cursor poll on
//! the same thread's message loop.
//!
//! Hook callbacks run on this thread, inside `GetMessage`, and Windows removes
//! a hook whose callback is slow (`LowLevelHooksTimeout`). They therefore only
//! read QPC, filter, and push a `Copy` event into a preallocated lock-free
//! ring: no allocation, no lock, no I/O. Key presses that are not shortcuts
//! are dropped inside the callback and never leave it: only the fact that some
//! key was pressed does, as a flag for the caret thread.
//!
//! UIPI: hooks of a normal process are not called for input going to an
//! elevated (Administrator) window. While one has focus, clicks and
//! shortcuts are missing; the cursor poll still reports positions.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;

use br_core::{PhysicalRect, ScaleFactor};
use br_platform::qpc;
use br_project::input_log::MouseButton;
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetCursorInfo, GetMessageW,
    GetWindowDisplayAffinity, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, KillTimer, LLKHF_INJECTED, MSG, MSLLHOOKSTRUCT,
    SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WDA_EXCLUDEFROMCAPTURE, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WINDOW_DISPLAY_AFFINITY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WM_XBUTTONDOWN, WM_XBUTTONUP, WindowFromPoint,
};

use crate::GeometrySource;
use crate::keys::{ModifierState, hid_usage, is_shortcut};
use crate::raw::{RawEvent, RawKind};

/// Cursor poll period requested from the OS timer (about 64 Hz in practice).
const POLL_MS: u32 = 8;

/// Everything the callbacks touch, owned by the hook thread.
struct HookState {
    ring: rtrb::Producer<RawEvent>,
    dropped: Arc<AtomicU64>,
    /// Set when a key that is not a shortcut is pressed.
    typed: Arc<AtomicBool>,
    /// Takes the shortcuts sent by programs too.
    synthetic: bool,
    modifiers: ModifierState,
    position: (i32, i32),
    /// Key of the shortcut being held, to ignore keyboard auto-repeat.
    held_shortcut: Option<u16>,
    cursor: Option<(usize, bool)>,
    geometry_source: Option<GeometrySource>,
    geometry: Option<(PhysicalRect, ScaleFactor)>,
}

impl HookState {
    /// Never blocks and never allocates: a full ring drops the event and counts it.
    fn push(&mut self, qpc: i64, kind: RawKind) {
        let event = RawEvent {
            time: qpc::ticks_to_mono(qpc),
            x: self.position.0,
            y: self.position.1,
            modifiers: self.modifiers.modifiers().0,
            kind,
        };
        if self.ring.push(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

thread_local! {
    // Const-initialized: no lazy allocation on first use inside a callback.
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Runs `f` on the hook state. Re-entrant calls (which Windows does not make
/// for LL hooks) are skipped instead of panicking.
fn with_state(f: impl FnOnce(&mut HookState)) {
    STATE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut()
            && let Some(state) = guard.as_mut()
        {
            f(state);
        }
    });
}

/// Whether what is at `point` can be recorded. The app's own controls over a
/// recording are left out of the picture, and so are the clicks on them.
fn in_the_picture(point: POINT) -> bool {
    // SAFETY: plain call; no window is a null handle.
    let window = unsafe { WindowFromPoint(point) };
    // SAFETY: any handle is allowed.
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let mut affinity = 0;
    // SAFETY: valid out-pointer; fails for an invalid handle.
    let known = unsafe { GetWindowDisplayAffinity(root, &mut affinity) }.is_ok();
    !known || WINDOW_DISPLAY_AFFINITY(affinity) != WDA_EXCLUDEFROMCAPTURE
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        let now = qpc::ticks();
        // SAFETY: for HC_ACTION, lParam points to a MSLLHOOKSTRUCT valid for this call.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let high = (info.mouseData >> 16) as u16;
        let kind = match wparam.0 as u32 {
            WM_MOUSEMOVE => Some(RawKind::Move),
            WM_LBUTTONDOWN => Some(RawKind::Button {
                button: MouseButton::Left,
                down: true,
            }),
            WM_LBUTTONUP => Some(RawKind::Button {
                button: MouseButton::Left,
                down: false,
            }),
            WM_RBUTTONDOWN => Some(RawKind::Button {
                button: MouseButton::Right,
                down: true,
            }),
            WM_RBUTTONUP => Some(RawKind::Button {
                button: MouseButton::Right,
                down: false,
            }),
            WM_MBUTTONDOWN => Some(RawKind::Button {
                button: MouseButton::Middle,
                down: true,
            }),
            WM_MBUTTONUP => Some(RawKind::Button {
                button: MouseButton::Middle,
                down: false,
            }),
            m @ (WM_XBUTTONDOWN | WM_XBUTTONUP) => {
                let button = if high == 1 {
                    MouseButton::Back
                } else {
                    MouseButton::Forward
                };
                Some(RawKind::Button {
                    button,
                    down: m == WM_XBUTTONDOWN,
                })
            }
            WM_MOUSEWHEEL => Some(RawKind::Wheel {
                delta: high.cast_signed(),
                horizontal: false,
            }),
            WM_MOUSEHWHEEL => Some(RawKind::Wheel {
                delta: high.cast_signed(),
                horizontal: true,
            }),
            _ => None,
        };
        let kind = kind.filter(|k| !matches!(k, RawKind::Button { .. }) || in_the_picture(info.pt));
        if let Some(kind) = kind {
            with_state(|s| {
                s.position = (info.pt.x, info.pt.y);
                s.push(now, kind);
            });
        }
    }
    // SAFETY: passes the event on unchanged, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        let now = qpc::ticks();
        // SAFETY: for HC_ACTION, lParam points to a KBDLLHOOKSTRUCT valid for this call.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let key = info.vkCode as u16;
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        let injected = info.flags.contains(LLKHF_INJECTED);
        if down || up {
            with_state(|s| {
                // Sent by a program: nobody pressed it. It can still be text
                // (a dictation), which the camera follows.
                if injected && !s.synthetic {
                    if down {
                        s.typed.store(true, Ordering::Release);
                    }
                    return;
                }
                let drawing = s.modifiers.draws();
                if s.modifiers.update(key, down) {
                    // A line ends when the keys go up, not at the next move.
                    if drawing != s.modifiers.draws() {
                        s.push(now, RawKind::Move);
                    }
                    return;
                }
                if up {
                    if s.held_shortcut == Some(key) {
                        s.held_shortcut = None;
                    }
                    return;
                }
                // Only shortcuts leave this callback; typed text is discarded here.
                if !is_shortcut(s.modifiers, key) {
                    s.typed.store(true, Ordering::Release);
                } else if s.held_shortcut != Some(key) {
                    s.held_shortcut = Some(key);
                    s.push(now, RawKind::Shortcut { key: hid_usage(key) });
                }
            });
        }
    }
    // SAFETY: passes the event on unchanged, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Cursor shape and position, and the captured area's geometry, from the
/// message loop (not a hook callback).
fn poll_cursor() {
    let now = qpc::ticks();
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size set; the call only writes into it.
    if unsafe { GetCursorInfo(&mut info) }.is_err() {
        return;
    }
    let visible = info.flags.0 & CURSOR_SHOWING.0 != 0;
    let handle = info.hCursor.0 as usize;
    let POINT { x, y } = info.ptScreenPos;
    with_state(|s| {
        if (x, y) != s.position {
            s.position = (x, y);
            s.push(now, RawKind::PolledMove);
        }
        if s.cursor != Some((handle, visible)) {
            s.cursor = Some((handle, visible));
            s.push(now, RawKind::Cursor { handle, visible });
        }
        // A minimized window has no geometry: it keeps its last one.
        let current = match &s.geometry_source {
            Some(GeometrySource::Window(id)) => br_platform::win32::window_geometry(*id),
            Some(GeometrySource::Display(id)) => br_platform::win32::display_geometry(id),
            Some(GeometrySource::Stage(_)) | None => None,
        };
        if let Some((rect, scale)) = current
            && s.geometry != Some((rect, scale))
        {
            s.geometry = Some((rect, scale));
            s.push(now, RawKind::Geometry { rect, scale });
        }
    });
}

/// Installs the hooks, reports the thread id (for `WM_QUIT`) on `ready`, and
/// runs the message loop until `WM_QUIT`.
pub(crate) fn run(
    ring: rtrb::Producer<RawEvent>,
    dropped: Arc<AtomicU64>,
    typed: Arc<AtomicBool>,
    synthetic: bool,
    geometry_source: Option<GeometrySource>,
    ready: &SyncSender<Result<u32, String>>,
) {
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(HookState {
            ring,
            dropped,
            typed,
            synthetic,
            modifiers: ModifierState::default(),
            position: (0, 0),
            held_shortcut: None,
            cursor: None,
            geometry_source,
            geometry: None,
        });
    });
    // Physical coordinates from GetCursorInfo, like the hooks report.
    let _ = br_platform::ensure_dpi_awareness();

    let hooks = match install() {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // SAFETY: a thread timer with no window; WM_TIMER arrives in this loop.
    let timer = unsafe { SetTimer(None, 0, POLL_MS, None) };
    poll_cursor();
    // SAFETY: plain query.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));

    let mut msg = MSG::default();
    // SAFETY: standard message loop; hook callbacks are dispatched from inside GetMessageW.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        if msg.message == WM_TIMER {
            poll_cursor();
        } else {
            // SAFETY: as above.
            unsafe { DispatchMessageW(&msg) };
        }
    }

    // SAFETY: the timer and hooks were created by this thread.
    unsafe {
        let _ = KillTimer(None, timer);
    }
    for hook in hooks {
        // SAFETY: as above.
        let _ = unsafe { UnhookWindowsHookEx(hook) };
    }
    STATE.with(|cell| cell.borrow_mut().take());
}

fn install() -> Result<[HHOOK; 2], String> {
    // SAFETY: plain query of this module's handle.
    let module = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
    // SAFETY: the callbacks are 'static functions of this module.
    let mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(module.into()), 0) }
        .map_err(|e| format!("mouse hook: {e}"))?;
    // SAFETY: as above.
    match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(module.into()), 0) } {
        Ok(keyboard) => Ok([mouse, keyboard]),
        Err(e) => {
            // SAFETY: installed just above by this thread.
            let _ = unsafe { UnhookWindowsHookEx(mouse) };
            Err(format!("keyboard hook: {e}"))
        }
    }
}
