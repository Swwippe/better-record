//! Input recording on macOS, through event taps that only listen.
//!
//! The mouse needs no permission. Keyboard shortcuts need the one named Input
//! Monitoring: without it, they are not recorded and the rest is. Key presses
//! that are not shortcuts are dropped as soon as they are read and are never
//! stored. Option alone is not a shortcut here: it types characters.
//!
//! The place of the text being typed needs the one named Accessibility.

pub(crate) mod caret;
mod cursor;
mod keymap;

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, SyncSender};
use std::time::{Duration, Instant};

use br_core::{MonoTime, MonotonicClock, PhysicalRect, ScaleFactor};
use br_platform::SystemClock;
use br_platform::macos::Desktop;
use br_project::input_log::{Modifiers, MouseButton};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, CGPoint, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType, CGMouseButton, CGPreflightListenEventAccess,
    CGRequestListenEventAccess,
};

use self::cursor::Cursors;
pub(crate) use self::cursor::connect;
use crate::GeometrySource;
use crate::keys::{ModifierState, hid_usage, is_shortcut, vk};
use crate::raw::{RawEvent, RawKind};
use crate::threaded::Shape;

/// How long the thread waits for an event before it looks at the rest.
const TURN: Duration = Duration::from_millis(8);
/// How often the place of the recorded window is read: it can be dragged.
const WINDOW_PERIOD: Duration = Duration::from_millis(16);
/// Displays move rarely.
const DISPLAY_PERIOD: Duration = Duration::from_secs(1);
/// macOS does not tell when the pointer changes.
const CURSOR_PERIOD: Duration = Duration::from_millis(33);
/// One notch of a wheel, in the unit of `input.bin`.
const NOTCH: f64 = 120.0;

const MOUSE_EVENTS: [CGEventType; 11] = [
    CGEventType::MouseMoved,
    CGEventType::LeftMouseDragged,
    CGEventType::RightMouseDragged,
    CGEventType::OtherMouseDragged,
    CGEventType::LeftMouseDown,
    CGEventType::LeftMouseUp,
    CGEventType::RightMouseDown,
    CGEventType::RightMouseUp,
    CGEventType::OtherMouseDown,
    CGEventType::OtherMouseUp,
    CGEventType::ScrollWheel,
];
const KEY_EVENTS: [CGEventType; 3] = [CGEventType::KeyDown, CGEventType::KeyUp, CGEventType::FlagsChanged];

/// Everything the input thread keeps.
struct Listener {
    desktop: Desktop,
    ring: rtrb::Producer<RawEvent>,
    dropped: Arc<AtomicU64>,
    shapes: Sender<Shape>,
    cursors: Cursors,
    cursor: Option<usize>,
    modifiers: ModifierState,
    at: CGPoint,
    /// Key of the shortcut being held, to ignore keyboard auto-repeat.
    held_shortcut: Option<i64>,
    geometry: Option<(PhysicalRect, ScaleFactor)>,
    /// Set by the system when it stops a tap that was slow.
    stopped_tap: bool,
    /// Without a tap for the mouse, its buttons are read instead.
    polled_buttons: Option<[bool; 3]>,
    /// Without the events of the keyboard, only Ctrl, Alt and the like are
    /// read, for what the mouse does with them.
    polls_modifiers: bool,
    /// Set when a key is pressed, and nothing more: see [`crate::caret`].
    typed: Arc<AtomicBool>,
    /// Keys pressed since the session began. Needs no permission.
    presses: u32,
}

/// A tap listens as long as this exists.
struct Tap(CFRetained<CFMachPort>);

impl Drop for Tap {
    fn drop(&mut self) {
        self.0.invalidate();
    }
}

/// # Safety
///
/// `listener` must be valid while the tap exists, and only used by this
/// thread, outside of its run loop.
unsafe fn listen(events: &[CGEventType], listener: *mut Listener) -> Option<Tap> {
    let mask = events.iter().fold(0, |mask, e| mask | 1u64 << e.0);
    // SAFETY: the callback has the right signature, and gets the listener.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::TailAppendEventTap,
            CGEventTapOptions::ListenOnly,
            mask,
            Some(on_event),
            listener.cast(),
        )
    }?;
    let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
    // SAFETY: a constant of the system.
    CFRunLoop::current()?.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
    Some(Tap(port))
}

unsafe extern "C-unwind" fn on_event(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    listener: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: the pointer given to `listen`; the run loop calls this on the
    // thread that owns the listener, which does not use it meanwhile.
    let listener = unsafe { &mut *listener.cast::<Listener>() };
    // SAFETY: valid during the call.
    listener.handle(kind, unsafe { event.as_ref() });
    event.as_ptr()
}

pub(crate) fn run(
    ring: rtrb::Producer<RawEvent>,
    dropped: Arc<AtomicU64>,
    geometry: Option<&GeometrySource>,
    shapes: Sender<Shape>,
    typed: Arc<AtomicBool>,
    ready: &SyncSender<Result<ScaleFactor, String>>,
    stop: &AtomicBool,
) {
    let desktop = match Desktop::now() {
        Ok(d) => d,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    let mut listener = Box::new(Listener {
        cursors: Cursors::default(),
        desktop,
        ring,
        dropped,
        shapes,
        cursor: None,
        modifiers: ModifierState::default(),
        at: CGPoint::ZERO,
        held_shortcut: None,
        geometry: None,
        stopped_tap: false,
        polled_buttons: None,
        polls_modifiers: false,
        typed,
        presses: presses(),
    });
    listener.locate();
    listener.push(SystemClock.now(), RawKind::Move);
    let scale = listener.scale();
    let listener: *mut Listener = Box::into_raw(listener);
    // SAFETY: freed at the end, after the taps; used outside the run loop only.
    let taps = unsafe { open_taps(listener) };
    let _ = ready.send(Ok(scale));
    let period = match geometry {
        Some(GeometrySource::Window(_)) => WINDOW_PERIOD,
        _ => DISPLAY_PERIOD,
    };
    let start = Instant::now();
    let (mut look, mut displays, mut shape) = (start, start + DISPLAY_PERIOD, start);
    while !stop.load(Ordering::Acquire) {
        // The callbacks run in here.
        // SAFETY: a constant of the system.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, TURN.as_secs_f64(), true);
        let now = Instant::now();
        // SAFETY: the run loop is not running: nothing else uses it.
        let listener = unsafe { &mut *listener };
        autoreleasepool(|_| {
            if now >= displays {
                displays = now + DISPLAY_PERIOD;
                if let Ok(desktop) = Desktop::now() {
                    listener.desktop = desktop;
                }
            }
            if now >= look {
                look = now + period;
                listener.follow(geometry);
            }
            if now >= shape {
                shape = now + CURSOR_PERIOD;
                listener.look_at_cursor();
                let before = std::mem::replace(&mut listener.presses, presses());
                if before != listener.presses {
                    listener.typed.store(true, Ordering::Release);
                }
            }
            listener.poll();
        });
        if std::mem::take(&mut listener.stopped_tap) {
            for tap in &taps {
                CGEvent::tap_enable(&tap.0, true);
            }
        }
    }
    drop(taps);
    // SAFETY: made by `Box::into_raw`; the taps that knew it are gone.
    drop(unsafe { Box::from_raw(listener) });
}

/// # Safety
///
/// As for [`listen`].
unsafe fn open_taps(listener: *mut Listener) -> Vec<Tap> {
    // SAFETY: as promised by the caller.
    let mouse = unsafe { listen(&MOUSE_EVENTS, listener) };
    if mouse.is_none() {
        tracing::warn!("macOS refused to give the events of the mouse: its buttons are read 120 times a second");
        // SAFETY: as promised by the caller, and the run loop is not running.
        unsafe { (*listener).polled_buttons = Some([false; 3]) };
    }
    let keyboard = if CGPreflightListenEventAccess() || CGRequestListenEventAccess() {
        // SAFETY: as promised by the caller.
        unsafe { listen(&KEY_EVENTS, listener) }
    } else {
        None
    };
    if keyboard.is_none() {
        tracing::warn!(
            "shortcuts are not recorded: allow Better Record in System Settings > Privacy & Security > Input Monitoring"
        );
        // SAFETY: as promised by the caller, and the run loop is not running.
        unsafe { (*listener).polls_modifiers = true };
    }
    mouse.into_iter().chain(keyboard).collect()
}

fn presses() -> u32 {
    CGEventSource::counter_for_event_type(CGEventSourceStateID::CombinedSessionState, CGEventType::KeyDown)
}

/// The time of an event: nanoseconds on the clock of everything else. One that
/// is not close to `now` is in another unit, or missing.
fn event_time(stamp: u64, now: MonoTime) -> MonoTime {
    let recent = now.as_nanos().saturating_sub(2_000_000_000)..=now.as_nanos();
    if recent.contains(&stamp) {
        MonoTime::from_nanos(stamp)
    } else {
        now
    }
}

impl Listener {
    /// A full ring drops the event and counts it.
    fn push(&mut self, time: MonoTime, kind: RawKind) {
        let at = self.desktop.point(self.at);
        let event = RawEvent {
            time,
            x: at.x,
            y: at.y,
            modifiers: self.modifiers.modifiers().0,
            kind,
        };
        if self.ring.push(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Reads where the pointer is. Whether it moved.
    fn locate(&mut self) -> bool {
        let Some(event) = CGEvent::new(None) else {
            return false;
        };
        let at = CGEvent::location(Some(&event));
        std::mem::replace(&mut self.at, at) != at
    }

    fn scale(&self) -> ScaleFactor {
        let here = objc2_core_foundation::CGRect::new(self.at, objc2_core_foundation::CGSize::new(1.0, 1.0));
        self.desktop.rect(here).1
    }

    /// What no event told: programs can move the pointer.
    fn poll(&mut self) {
        let now = SystemClock.now();
        let drawing = self.modifiers.draws();
        if self.polls_modifiers {
            for (code, key) in keymap::MODIFIERS {
                let held = CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, code);
                self.modifiers.update(key, held);
            }
        }
        if self.locate() || drawing != self.modifiers.draws() {
            self.push(now, RawKind::PolledMove);
        }
        if let Some(before) = self.polled_buttons {
            let held = [CGMouseButton::Left, CGMouseButton::Right, CGMouseButton::Center]
                .map(|b| CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, b));
            let buttons = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
            for (button, (was, down)) in buttons.into_iter().zip(before.into_iter().zip(held)) {
                if was != down {
                    self.push(now, RawKind::Button { button, down });
                }
            }
            self.polled_buttons = Some(held);
        }
    }

    fn handle(&mut self, kind: CGEventType, event: &CGEvent) {
        if matches!(
            kind,
            CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
        ) {
            self.stopped_tap = true;
            return;
        }
        let time = event_time(CGEvent::timestamp(Some(event)), SystemClock.now());
        let field = |f| CGEvent::integer_value_field(Some(event), f);
        match kind {
            CGEventType::KeyDown => self.key(time, event, field(CGEventField::KeyboardEventKeycode), true),
            CGEventType::KeyUp => self.key(time, event, field(CGEventField::KeyboardEventKeycode), false),
            CGEventType::FlagsChanged => {
                let flags = CGEvent::flags(Some(event)).0;
                if let Some((key, bit)) = keymap::modifier(field(CGEventField::KeyboardEventKeycode)) {
                    let drawing = self.modifiers.draws();
                    self.modifiers.update(key, flags & bit != 0);
                    // A line ends when the keys go up, not at the next move.
                    if drawing != self.modifiers.draws() {
                        self.push(time, RawKind::Move);
                    }
                }
            }
            _ => {
                let at = CGEvent::location(Some(event));
                let moved = std::mem::replace(&mut self.at, at) != at;
                let button = |down| RawKind::Button {
                    button: match kind {
                        CGEventType::LeftMouseDown | CGEventType::LeftMouseUp => MouseButton::Left,
                        CGEventType::RightMouseDown | CGEventType::RightMouseUp => MouseButton::Right,
                        _ => match field(CGEventField::MouseEventButtonNumber) {
                            3 => MouseButton::Back,
                            4 => MouseButton::Forward,
                            _ => MouseButton::Middle,
                        },
                    },
                    down,
                };
                match kind {
                    CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::OtherMouseDown => {
                        self.push(time, button(true));
                    }
                    CGEventType::LeftMouseUp | CGEventType::RightMouseUp | CGEventType::OtherMouseUp => {
                        self.push(time, button(false));
                    }
                    CGEventType::ScrollWheel => self.wheel(time, event),
                    _ if moved => self.push(time, RawKind::Move),
                    _ => {}
                }
            }
        }
    }

    fn wheel(&mut self, time: MonoTime, event: &CGEvent) {
        // Lines, with fractions for a trackpad.
        for (field, horizontal, sign) in [
            (CGEventField::ScrollWheelEventFixedPtDeltaAxis1, false, 1.0),
            // Positive to the left on macOS.
            (CGEventField::ScrollWheelEventFixedPtDeltaAxis2, true, -1.0),
        ] {
            let lines = CGEvent::double_value_field(Some(event), field) * sign;
            #[expect(clippy::cast_possible_truncation, reason = "saturates, which is meant")]
            let delta = (lines * NOTCH).round() as i16;
            if delta != 0 {
                self.push(time, RawKind::Wheel { delta, horizontal });
            }
        }
    }

    fn key(&mut self, time: MonoTime, event: &CGEvent, code: i64, down: bool) {
        if !down {
            if self.held_shortcut == Some(code) {
                self.held_shortcut = None;
            }
            return;
        }
        const COMMAND: u16 =
            Modifiers::LEFT_CTRL | Modifiers::RIGHT_CTRL | Modifiers::LEFT_META | Modifiers::RIGHT_META;
        let command = self.modifiers.modifiers().0 & COMMAND != 0;
        // Typed text stops here: its characters are not even read.
        let key = keymap::special(code).or_else(|| command.then(|| keymap::character(event)).flatten());
        let Some(key) = key.filter(|&k| command || k == vk::ESCAPE || (vk::F1..=vk::F24).contains(&k)) else {
            return;
        };
        if is_shortcut(self.modifiers, key) && self.held_shortcut != Some(code) {
            self.held_shortcut = Some(code);
            self.push(time, RawKind::Shortcut { key: hid_usage(key) });
        }
    }

    fn look_at_cursor(&mut self) {
        let now = SystemClock.now();
        let scale = self.scale();
        let handle = match self.cursors.current(scale) {
            Some((handle, new)) => {
                if let Some((kind, image)) = new {
                    // The writer is over only when this thread is.
                    let _ = self.shapes.send(Shape {
                        serial: handle,
                        kind,
                        image,
                    });
                }
                handle
            }
            // The system does not say: an arrow, until it does.
            None => self.cursor.unwrap_or(cursor::UNKNOWN),
        };
        if self.cursor != Some(handle) {
            self.cursor = Some(handle);
            self.push(now, RawKind::Cursor { handle, visible: true });
        }
    }

    /// The place of what is recorded, with the pointer at the same moment.
    fn follow(&mut self, source: Option<&GeometrySource>) {
        self.locate();
        let now = SystemClock.now();
        let current = match source {
            Some(GeometrySource::Window(id)) => self.desktop.window_geometry(*id),
            Some(GeometrySource::Display(id)) => self.desktop.display_geometry(id),
            Some(GeometrySource::Stage(_)) | None => None,
        };
        // A minimized window has no geometry: it keeps its last one.
        if let Some((rect, scale)) = current
            && self.geometry != Some((rect, scale))
        {
            self.geometry = Some((rect, scale));
            self.push(now, RawKind::Geometry { rect, scale });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_in_another_unit_is_not_used() {
        let now = MonoTime::from_nanos(100_000_000_000);
        let recent = 99_990_000_000;
        assert_eq!(event_time(recent, now).as_nanos(), recent);
        // Ticks of 41.67 ns, as Apple's chips count.
        assert_eq!(event_time(recent * 3 / 125, now), now);
        assert_eq!(event_time(0, now), now);
    }
}
