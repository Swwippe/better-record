//! What the command line asks to record.

use br_capture::{CaptureError, CaptureTarget};
use br_core::{DisplayId, WindowId};
use br_platform::{DisplayInfo, list_windows};

use super::RecordArgs;

/// The capture target and the display it is shown on (for refresh rate and adapter).
pub(super) fn resolve_target<'a>(
    args: &RecordArgs,
    displays: &'a [DisplayInfo],
) -> Result<(CaptureTarget, Option<&'a DisplayInfo>), CaptureError> {
    if let Some(raw) = &args.window {
        let id =
            parse_window_id(raw).ok_or_else(|| CaptureError::TargetNotFound(format!("invalid window id {raw:?}")))?;
        let window = list_windows()?.into_iter().find(|w| w.id == id);
        let display = window
            .and_then(|w| w.display)
            .and_then(|d| displays.iter().find(|x| x.id == d));
        return Ok((CaptureTarget::Window(id), display));
    }
    let display = match &args.display {
        None => displays.iter().find(|d| d.is_primary),
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) => n.checked_sub(1).and_then(|i| displays.get(i)),
            Err(_) => displays
                .iter()
                .find(|d| d.id == DisplayId::new(raw.as_str()) || d.name.eq_ignore_ascii_case(raw)),
        },
    };
    let display = display.ok_or_else(|| {
        CaptureError::TargetNotFound(format!("display {}", args.display.as_deref().unwrap_or("primary")))
    })?;
    Ok((CaptureTarget::Display(display.id.clone()), Some(display)))
}

fn parse_window_id(raw: &str) -> Option<WindowId> {
    let raw = raw.trim();
    let value = match raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok()?,
        None => raw.parse().ok()?,
    };
    Some(WindowId::from_raw(value))
}
