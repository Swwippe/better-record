//! Runs against the real OS of the host (and of each CI runner).

use std::time::{Duration, Instant};

use br_core::MonotonicClock;
use br_platform::{SystemClock, clock_info};

#[test]
fn clock_is_monotonic_with_sub_microsecond_steps() {
    let clock = SystemClock;
    let mut prev = clock.now();
    let mut smallest_step = u64::MAX;
    for _ in 0..200_000 {
        let now = clock.now();
        assert!(now >= prev, "clock went backwards: {prev:?} -> {now:?}");
        let step = now.as_nanos() - prev.as_nanos();
        if step > 0 {
            smallest_step = smallest_step.min(step);
        }
        prev = now;
    }
    assert!(
        smallest_step < 1_000,
        "clock resolution is too coarse: {smallest_step} ns"
    );
    assert!(clock_info().frequency_hz >= 1_000_000);
}

#[test]
fn clock_agrees_with_std_instant() {
    let clock = SystemClock;
    let (c0, i0) = (clock.now(), Instant::now());
    std::thread::sleep(Duration::from_millis(50));
    let (c1, i1) = (clock.now(), Instant::now());
    let ours = c1.saturating_duration_since(c0);
    let std = i1 - i0;
    let diff = ours.abs_diff(std);
    assert!(
        diff < Duration::from_millis(2),
        "clock disagrees with Instant by {diff:?}"
    );
}

#[cfg(windows)]
mod windows {
    use std::collections::HashSet;

    use super::*;
    use br_platform::{DpiAwareness, list_displays, list_windows, qpc};

    #[test]
    fn qpc_conversions_match_the_system_clock() {
        let a = SystemClock.now();
        let b = qpc::ticks_to_mono(qpc::ticks());
        let c = SystemClock.now();
        assert!(a <= b && b <= c);
        // WGC SystemRelativeTime is QPC expressed in 100 ns units.
        assert_eq!(qpc::hundred_nanos_to_mono(12_345).as_nanos(), 1_234_500);
        assert_eq!(qpc::hundred_nanos_to_mono(-1).as_nanos(), 0);
        assert_eq!(qpc::ticks_to_mono(-5).as_nanos(), 0);
    }

    #[test]
    fn dpi_awareness_can_be_made_per_monitor_v2() {
        let status = br_platform::ensure_dpi_awareness().expect("per-monitor v2 is available on Windows 10 1703+");
        assert_eq!(status.awareness, DpiAwareness::PerMonitorV2);
        // Idempotent: a second call finds it already set.
        let again = br_platform::ensure_dpi_awareness().unwrap();
        assert!(!again.changed_at_runtime);
    }

    #[test]
    fn displays_are_consistent() {
        let displays = list_displays().unwrap();
        // CI runners have at least a virtual display, but do not depend on it.
        if displays.is_empty() {
            return;
        }
        assert_eq!(displays.iter().filter(|d| d.is_primary).count(), 1, "{displays:#?}");
        assert!(displays[0].is_primary, "primary display must come first");

        let mut ids = HashSet::new();
        for d in &displays {
            assert!(ids.insert(d.id.clone()), "duplicate display id {}", d.id);
            assert!(!d.bounds.is_empty());
            assert!(d.bounds.contains_rect(d.work_area), "work area outside bounds: {d:#?}");
            assert!(d.scale.get() >= 1.0, "unexpected scale {:?}", d.scale);
            assert!(!d.name.is_empty());
            if let Some(hz) = d.refresh_hz {
                assert!((1.0..=1_000.0).contains(&hz), "implausible refresh rate {hz}");
            }
            if d.is_primary {
                // The primary display defines the origin of the virtual desktop.
                assert_eq!((d.bounds.x, d.bounds.y), (0, 0));
            }
        }
        for (i, a) in displays.iter().enumerate() {
            for b in &displays[i + 1..] {
                assert!(
                    a.bounds.intersection(b.bounds).is_none(),
                    "overlapping displays {a:#?} {b:#?}"
                );
            }
        }
    }

    #[test]
    fn windows_are_filtered_and_unique() {
        let windows = list_windows().unwrap();
        let displays: HashSet<_> = list_displays().unwrap().into_iter().map(|d| d.id).collect();
        let own = std::process::id();
        let mut ids = HashSet::new();
        for w in &windows {
            assert!(ids.insert(w.id), "duplicate window {}", w.id);
            assert!(!w.title.trim().is_empty());
            match w.bounds {
                Some(b) => assert!(!w.is_minimized && !b.is_empty(), "{w:#?}"),
                None => assert!(w.is_minimized, "visible window without bounds: {w:#?}"),
            }
            assert_ne!(w.process_id, own, "own window listed: {w:#?}");
            if let Some(display) = &w.display {
                assert!(displays.contains(display), "unknown display {display}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn without_an_x_server_enumeration_is_unsupported() {
    if std::env::var_os("DISPLAY").is_some() {
        return;
    }
    let err = br_platform::list_displays().unwrap_err();
    assert_eq!(err.code(), br_core::ErrorCode::Unsupported);
    let err = br_platform::list_windows().unwrap_err();
    assert_eq!(err.code(), br_core::ErrorCode::Unsupported);
}

/// Draws on the screen for a moment: only when asked for.
#[cfg(windows)]
#[test]
fn lines_are_on_the_screen_but_not_in_captures_and_go() {
    use std::time::Duration;

    use ::windows::Win32::Foundation::POINT;
    use ::windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WindowFromPoint,
    };
    use ::windows::core::w;
    use br_platform::ink::{Ink, InkStyle, Stroke};

    if std::env::var_os("BR_TEST_SHOW_INK").is_none() {
        return;
    }
    // SAFETY: plain query.
    let window = || unsafe { FindWindowW(w!("STATIC"), w!("Better Record ink")) }.ok();
    let ink = Ink::start(InkStyle {
        color: [0x8B, 0x6B, 0xFF],
        width: 5.0,
        stays: Duration::from_millis(600),
        goes: Duration::from_millis(300),
    })
    .unwrap();
    assert!(window().is_none(), "nothing before the first line");
    let area = br_platform::list_displays().unwrap()[0].bounds;
    for i in 0..100 {
        ink.send(Stroke::To(area.x + 300 + i * 4, area.y + 300 + (i % 20)));
        std::thread::sleep(Duration::from_millis(4));
    }
    let shown = window().expect("a window");
    let mut affinity = 0;
    // SAFETY: valid out-pointer.
    unsafe { GetWindowDisplayAffinity(shown, &mut affinity) }.unwrap();
    assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);
    // Clicks go through it.
    // SAFETY: plain query.
    let under = unsafe {
        WindowFromPoint(POINT {
            x: area.x + 400,
            y: area.y + 305,
        })
    };
    assert_ne!(under, shown);
    ink.send(Stroke::Lift);
    std::thread::sleep(Duration::from_millis(400));
    assert!(window().is_some());
    std::thread::sleep(Duration::from_millis(900));
    assert!(window().is_none());
    ink.send(Stroke::To(area.x + 300, area.y + 300));
    ink.send(Stroke::Cancel);
    std::thread::sleep(Duration::from_millis(100));
    assert!(window().is_none());
}
