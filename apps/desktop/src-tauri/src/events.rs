//! The recording's clicks and shortcuts, as the timeline and the events
//! panel show them.

use br_core::MediaTime;
use br_project::input_log::{InputEvent, InputKind};
use br_render::keys::shortcut_label;

use crate::dto::{TimelineEvent, TimelineEventKind, ms};

/// Presses and shortcuts of `events`, in time order. Presses for which
/// `in_picture` is false (outside the recorded window, so not visible in the
/// video) are left out.
pub fn timeline(events: &[InputEvent], in_picture: impl Fn(&InputEvent) -> bool) -> Vec<TimelineEvent> {
    events
        .iter()
        .filter_map(|e| match e.kind {
            InputKind::Press if in_picture(e) => Some(TimelineEvent {
                time_ms: ms(e.time),
                kind: TimelineEventKind::Click,
                label: button_name(e.data).to_owned(),
            }),
            InputKind::Shortcut => Some(TimelineEvent {
                time_ms: ms(e.time),
                kind: TimelineEventKind::Shortcut,
                label: shortcut_label(e.modifiers, e.data),
            }),
            _ => None,
        })
        .collect()
}

/// `events` (in time order) with the texts typed in `typing`.
pub fn with_typing(mut events: Vec<TimelineEvent>, typing: &[(MediaTime, MediaTime)]) -> Vec<TimelineEvent> {
    events.extend(typing.iter().map(|(start, _)| TimelineEvent {
        time_ms: ms(*start),
        kind: TimelineEventKind::Typing,
        label: "Typing".to_owned(),
    }));
    events.sort_by_key(|e| e.time_ms);
    events
}

fn button_name(code: i32) -> &'static str {
    match code {
        0 => "Left click",
        1 => "Right click",
        2 => "Middle click",
        3 => "Back button",
        4 => "Forward button",
        _ => "Click",
    }
}

#[cfg(test)]
mod tests {
    use br_core::MediaTime;
    use br_project::input_log::{Buttons, Modifiers};

    use super::*;

    #[test]
    fn only_presses_and_shortcuts_reach_the_timeline() {
        let event = |ms_: i64, kind, data| InputEvent {
            time: MediaTime::from_nanos(ms_ * 1_000_000),
            kind,
            buttons: Buttons::default(),
            modifiers: Modifiers(Modifiers::LEFT_CTRL),
            cursor_id: 0,
            x: 0.0,
            y: 0.0,
            data,
        };
        let events = [
            event(10, InputKind::Move, 0),
            event(20, InputKind::Press, 1),
            event(25, InputKind::Release, 1),
            event(30, InputKind::Press, 0),
            event(40, InputKind::Shortcut, 0x1D),
        ];
        // The press at 30 ms is outside the recorded window.
        let t = timeline(&events, |e| e.time.as_nanos() != 30_000_000);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].time_ms, t[0].label.as_str()), (20, "Right click"));
        assert_eq!((t[1].time_ms, t[1].label.as_str()), (40, "Ctrl+Z"));
    }
}
