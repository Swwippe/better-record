//! Detects that the capture source went away.
//!
//! `GraphicsCaptureItem::Closed` is not a reliable signal: without a message
//! loop on the thread that created the item (a CLI, a worker thread) it was
//! never raised in our tests, neither for our own windows nor for other
//! processes'. This thread polls the source instead, and both paths end the
//! session the same way.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use br_core::DisplayId;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use crate::CaptureTarget;

const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// What identifies the source while it exists.
enum Watched {
    /// Window handles are recycled: the owning process must match too.
    Window {
        hwnd: usize,
        process_id: u32,
    },
    Display(DisplayId),
}

impl Watched {
    fn new(target: &CaptureTarget) -> Self {
        match target {
            CaptureTarget::Window(id) => {
                let hwnd = id.as_raw() as usize;
                Self::Window {
                    hwnd,
                    process_id: window_process(hwnd).unwrap_or(0),
                }
            }
            CaptureTarget::Display(id) => Self::Display(id.clone()),
        }
    }

    fn is_alive(&self) -> bool {
        match self {
            Self::Window { hwnd, process_id } => window_process(*hwnd) == Some(*process_id),
            Self::Display(id) => br_platform::win32::monitor_handle(id).is_ok(),
        }
    }
}

/// Owning process of a window, or `None` once the handle is invalid.
fn window_process(hwnd: usize) -> Option<u32> {
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: any HWND value is accepted.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid, writable u32.
    (unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } != 0).then_some(pid)
}

pub(super) struct Watchdog {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    /// Calls `on_lost` once, from the watchdog thread, when the source disappears.
    pub(super) fn spawn(target: &CaptureTarget, on_lost: impl FnOnce() + Send + 'static) -> std::io::Result<Self> {
        let watched = Watched::new(target);
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let thread = std::thread::Builder::new().name("capture-watchdog".into()).spawn({
            let stop = Arc::clone(&stop);
            move || {
                let (lock, cvar) = &*stop;
                let mut stopped = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !*stopped {
                    if !watched.is_alive() {
                        drop(stopped);
                        on_lost();
                        return;
                    }
                    stopped = cvar
                        .wait_timeout(stopped, POLL_INTERVAL)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.stop;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        cvar.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
