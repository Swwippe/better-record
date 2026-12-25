//! Displays and windows, as Core Graphics lists them.

use br_core::{DisplayId, PhysicalPoint, PhysicalRect, ScaleFactor, WindowId};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin, CGDisplayMode,
    CGDisplayModelNumber, CGDisplaySerialNumber, CGDisplayUnitNumber, CGDisplayVendorNumber, CGError,
    CGGetActiveDisplayList, CGMainDisplayID, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName, kCGWindowNumber,
    kCGWindowOwnerName, kCGWindowOwnerPID,
};

use crate::layout::{Layout, PointRect, Screen};
use crate::{DisplayInfo, PlatformError, WindowInfo};

const MAX_DISPLAYS: usize = 32;
/// Smaller windows are parts of menus and tool tips.
const SMALLEST: f64 = 40.0;

type Entry = CFDictionary<CFString, CFType>;

fn points(r: CGRect) -> PointRect {
    PointRect {
        x: r.origin.x,
        y: r.origin.y,
        width: r.size.width,
        height: r.size.height,
    }
}

/// The active displays, the main one first.
fn numbers() -> Result<Vec<CGDirectDisplayID>, PlatformError> {
    let mut list = [0; MAX_DISPLAYS];
    let mut count = 0;
    // SAFETY: room for `MAX_DISPLAYS` numbers, and a writable count.
    let status = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS as u32, list.as_mut_ptr(), &raw mut count) };
    if status != CGError::Success {
        return Err(PlatformError::System {
            operation: "CGGetActiveDisplayList",
            detail: format!("{status:?}"),
        });
    }
    let mut list = list[..MAX_DISPLAYS.min(count as usize)].to_vec();
    let main = CGMainDisplayID();
    list.sort_by_key(|&n| {
        let at = CGDisplayBounds(n).origin;
        #[expect(clippy::cast_possible_truncation, reason = "whole points")]
        let order = (n != main, at.x as i64, at.y as i64);
        order
    });
    Ok(list)
}

/// The same after a restart, unlike the number.
fn display_id(number: CGDirectDisplayID) -> DisplayId {
    DisplayId::new(format!(
        "{:x}-{:x}-{:x}-{}",
        CGDisplayVendorNumber(number),
        CGDisplayModelNumber(number),
        CGDisplaySerialNumber(number),
        CGDisplayUnitNumber(number)
    ))
}

/// The number that Core Graphics gives now to the display `id`.
pub(super) fn display_number(id: &DisplayId) -> Option<u32> {
    numbers().ok()?.into_iter().find(|&n| display_id(n) == *id)
}

fn scale(mode: Option<&CGDisplayMode>) -> f64 {
    let (pixels, points) = (CGDisplayMode::pixel_width(mode), CGDisplayMode::width(mode));
    if points == 0 || pixels == 0 {
        1.0
    } else {
        pixels as f64 / points as f64
    }
}

/// The displays at one moment, to place things on them.
#[derive(Debug, Clone, PartialEq)]
pub struct Desktop {
    layout: Layout,
    numbers: Vec<CGDirectDisplayID>,
}

impl Desktop {
    pub fn now() -> Result<Self, PlatformError> {
        let numbers = numbers()?;
        let screens = numbers
            .iter()
            .map(|&n| Screen {
                points: points(CGDisplayBounds(n)),
                scale: scale(CGDisplayCopyDisplayMode(n).as_deref()),
            })
            .collect();
        Ok(Self {
            layout: Layout::new(screens),
            numbers,
        })
    }

    pub fn point(&self, at: CGPoint) -> PhysicalPoint {
        self.layout.point(at.x, at.y)
    }

    pub fn rect(&self, r: CGRect) -> (PhysicalRect, ScaleFactor) {
        self.layout.rect(&points(r))
    }

    /// The display under `at`: its pixels, its points, and the height of the
    /// main display in points.
    pub(crate) fn screen_at(&self, at: PhysicalPoint) -> Option<(PhysicalRect, CGRect, f64)> {
        let main_height = CGDisplayBounds(CGMainDisplayID()).size.height;
        self.numbers.iter().find_map(|&n| {
            let points = CGDisplayBounds(n);
            let (pixels, _) = self.rect(points);
            crate::ink::inside(&pixels, at.x, at.y).then_some((pixels, points, main_height))
        })
    }

    pub fn display_geometry(&self, id: &DisplayId) -> Option<(PhysicalRect, ScaleFactor)> {
        let number = self.numbers.iter().copied().find(|&n| display_id(n) == *id)?;
        Some(self.rect(CGDisplayBounds(number)))
    }

    /// Whether the window still exists, shown or not.
    pub fn window_exists(id: WindowId) -> bool {
        u32::try_from(id.as_raw()).is_ok_and(|n| window(n).is_some())
    }

    pub fn window_geometry(&self, id: WindowId) -> Option<(PhysicalRect, ScaleFactor)> {
        let number = u32::try_from(id.as_raw()).ok()?;
        let entry = window(number)?;
        // SAFETY: a constant of the system.
        let shown = entry.get(unsafe { kCGWindowIsOnscreen }).is_some();
        shown.then(|| bounds(&entry).map(|r| self.rect(r)))?
    }
}

fn number_key() -> &'static CFString {
    // SAFETY: a constant of the system.
    unsafe { kCGWindowNumber }
}

fn window_list(option: CGWindowListOption, relative_to: u32) -> Vec<CFRetained<Entry>> {
    let Some(list) = CGWindowListCopyWindowInfo(option, relative_to) else {
        return Vec::new();
    };
    // SAFETY: documented as an array of dictionaries whose keys are strings.
    let list = unsafe { list.cast_unchecked::<Entry>() };
    list.iter().collect()
}

fn window(number: u32) -> Option<CFRetained<Entry>> {
    window_list(CGWindowListOption::OptionIncludingWindow, number)
        .into_iter()
        .find(|e| integer(e, number_key()) == Some(i64::from(number)))
}

fn integer(entry: &Entry, key: &CFString) -> Option<i64> {
    entry.get(key)?.downcast_ref::<CFNumber>()?.as_i64()
}

fn text(entry: &Entry, key: &CFString) -> Option<String> {
    let text = entry.get(key)?.downcast_ref::<CFString>()?.to_string();
    (!text.trim().is_empty()).then_some(text)
}

fn bounds(entry: &Entry) -> Option<CGRect> {
    // SAFETY: a constant of the system.
    let value = entry.get(unsafe { kCGWindowBounds })?;
    rect_of(&value)
}

/// Reads the way that the system writes rectangles in dictionaries.
pub fn rect_of(value: &CFType) -> Option<CGRect> {
    let mut rect = CGRect::default();
    // SAFETY: a dictionary, checked here, and a writable rectangle.
    let read = unsafe { CGRectMakeWithDictionaryRepresentation(value.downcast_ref::<CFDictionary>(), &raw mut rect) };
    read.then_some(rect)
}

pub(crate) fn displays() -> Result<Vec<DisplayInfo>, PlatformError> {
    let desktop = Desktop::now()?;
    let main = CGMainDisplayID();
    Ok(desktop
        .numbers
        .iter()
        .enumerate()
        .map(|(i, &n)| {
            let (bounds, scale) = desktop.rect(CGDisplayBounds(n));
            let mode = CGDisplayCopyDisplayMode(n);
            let refresh = CGDisplayMode::refresh_rate(mode.as_deref());
            let is_internal = CGDisplayIsBuiltin(n);
            DisplayInfo {
                id: display_id(n),
                name: if is_internal {
                    "Built-in display".into()
                } else {
                    format!("Display {}", i + 1)
                },
                bounds,
                // The menu bar and the Dock are only known to AppKit.
                work_area: bounds,
                scale,
                // The built-in displays say 0.
                refresh_hz: (refresh > 0.0).then_some(refresh),
                is_primary: n == main,
                is_internal,
            }
        })
        .collect())
}

pub(crate) fn windows() -> Result<Vec<WindowInfo>, PlatformError> {
    let desktop = Desktop::now()?;
    let option = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    Ok(window_list(option, 0)
        .iter()
        .filter_map(|e| window_info(&desktop, e))
        .collect())
}

fn window_info(desktop: &Desktop, entry: &Entry) -> Option<WindowInfo> {
    // SAFETY: constants of the system.
    let (layer, pid, name, owner) = unsafe { (kCGWindowLayer, kCGWindowOwnerPID, kCGWindowName, kCGWindowOwnerName) };
    // Everything above the ordinary windows: menu bar, Dock, notifications.
    if integer(entry, layer)? != 0 {
        return None;
    }
    let process_id = u32::try_from(integer(entry, pid)?).ok()?;
    let rect = bounds(entry)?;
    if process_id == std::process::id() || rect.size.width < SMALLEST || rect.size.height < SMALLEST {
        return None;
    }
    let application = text(entry, owner);
    Some(WindowInfo {
        id: WindowId::from_raw(u64::try_from(integer(entry, number_key())?).ok()?),
        // Without the permission to record the screen, titles are hidden.
        title: text(entry, name).or_else(|| application.clone())?,
        process_id,
        executable: application,
        bounds: Some(desktop.rect(rect).0),
        display: desktop
            .layout
            .screen_of(&points(rect))
            .and_then(|i| desktop.numbers.get(i))
            .map(|&n| display_id(n)),
        is_minimized: false,
    })
}
