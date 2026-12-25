//! Windows input recording: a hook thread (hooks and cursor poll), and a
//! caret thread (the place of the text being typed).

mod caret;
mod cursors;
mod hooks;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel};
use std::thread::JoinHandle;

use br_project::input_log::ClockKind;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

pub use self::caret::CaretFinder;
use self::cursors::WindowsCursors;
use crate::recorder::{Files, RING_CAPACITY, WriterThread};
use crate::{InputError, InputOptions, InputStats};

/// A running input recording. Stop it with [`stop`](Self::stop).
#[derive(Debug)]
pub struct InputRecorder {
    hook_thread: Option<JoinHandle<()>>,
    hook_thread_id: u32,
    writer: WriterThread,
    stop_caret: Arc<AtomicBool>,
}

impl InputRecorder {
    pub fn start(options: InputOptions) -> Result<Self, InputError> {
        let files = Files::create(&options, ClockKind::QueryPerformanceCounter)?;
        let (producer, consumer) = rtrb::RingBuffer::new(RING_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let (ready_tx, ready_rx) = sync_channel(1);
        let typed = Arc::new(AtomicBool::new(false));
        let hook_thread = std::thread::Builder::new()
            .name("input-hooks".into())
            .spawn({
                let (dropped, typed) = (Arc::clone(&dropped), Arc::clone(&typed));
                let geometry = options.geometry.clone();
                let synthetic = options.synthetic_shortcuts;
                move || hooks::run(producer, dropped, typed, synthetic, geometry, &ready_tx)
            })
            .map_err(|e| InputError::Thread(e.to_string()))?;
        let hook_thread_id = ready_rx
            .recv()
            .map_err(|_| InputError::Thread("the hook thread exited during setup".into()))?
            .map_err(InputError::Hooks)?;

        // Never joined: it may be waiting for another application's answer.
        // It holds nothing of the recording and ends at its next step.
        let stop_caret = Arc::new(AtomicBool::new(false));
        let (caret_tx, carets) = channel();
        let caret_thread = std::thread::Builder::new().name("input-caret".into()).spawn({
            let (stop, source) = (Arc::clone(&stop_caret), options.geometry.clone());
            move || caret::run(&typed, &stop, source.as_ref(), &caret_tx)
        });
        if let Err(e) = caret_thread {
            return Err(InputError::Thread(e.to_string()));
        }
        let writer = WriterThread::start(options, files, consumer, dropped, carets, WindowsCursors::new())?;
        Ok(Self {
            hook_thread: Some(hook_thread),
            hook_thread_id,
            writer,
            stop_caret,
        })
    }

    /// While `paused`, only where the pointer is and what it looks like are
    /// kept: it must be right when the recording goes on.
    pub fn set_paused(&self, paused: bool) {
        self.writer.set_paused(paused);
    }

    /// Stops the hooks, writes everything still buffered and makes the files durable.
    pub fn stop(mut self) -> Result<InputStats, InputError> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<InputStats, InputError> {
        self.stop_caret.store(true, Ordering::Release);
        if let Some(t) = self.hook_thread.take() {
            // SAFETY: posts to the hook thread's queue; it leaves its loop on WM_QUIT.
            let _ = unsafe { PostThreadMessageW(self.hook_thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            let _ = t.join();
        }
        self.writer.stop()
    }
}

impl Drop for InputRecorder {
    fn drop(&mut self) {
        if self.writer.is_running() {
            let _ = self.shutdown();
        }
    }
}
