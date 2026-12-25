use std::collections::HashMap;

use br_core::{DisplayId, PhysicalPoint, PhysicalRect, ScaleFactor};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW,
    MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;

use super::dpi::ThreadDpiScope;
use super::{from_wide, win32};
use crate::{DisplayInfo, PlatformError};

const MAX_CONFIG_RETRIES: usize = 4;

pub(crate) fn list() -> Result<Vec<DisplayInfo>, PlatformError> {
    let _dpi = ThreadDpiScope::per_monitor_v2();

    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `monitors`, which outlives the call.
    unsafe { EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&raw mut monitors as isize)) }
        .ok()
        .map_err(win32("EnumDisplayMonitors"))?;

    // Names and refresh rates are best effort: a failure here must not hide the displays.
    let details = path_details().unwrap_or_default();

    let mut displays = Vec::with_capacity(monitors.len());
    for monitor in monitors {
        // A monitor can disappear between enumeration and query: skip it.
        if let Some(info) = describe(monitor, &details)? {
            displays.push(info);
        }
    }
    displays.sort_by_key(|d| (!d.is_primary, d.bounds.x, d.bounds.y));
    Ok(displays)
}

/// The monitor handle of a display, for APIs that take an `HMONITOR`
/// (capture items, DXGI outputs). Handles are only valid until the display
/// configuration changes; resolve them right before use.
pub fn monitor_handle(id: &DisplayId) -> Result<HMONITOR, PlatformError> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `monitors`, which outlives the call.
    unsafe { EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&raw mut monitors as isize)) }
        .ok()
        .map_err(win32("EnumDisplayMonitors"))?;
    for monitor in monitors {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a MONITORINFOEXW whose cbSize tells the OS it may write the extended fields.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) }.as_bool()
            && from_wide(&info.szDevice) == id.as_str()
        {
            return Ok(monitor);
        }
    }
    Err(PlatformError::DisplayNotFound(id.clone()))
}

/// Physical bounds and scale of a connected display, or `None` if it is gone.
pub fn display_geometry(id: &DisplayId) -> Option<(PhysicalRect, ScaleFactor)> {
    let _dpi = ThreadDpiScope::per_monitor_v2();
    let monitor = monitor_handle(id).ok()?;
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is a MONITORINFOEXW whose cbSize tells the OS it may write the extended fields.
    if !unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) }.as_bool() {
        return None;
    }
    let r = info.monitorInfo.rcMonitor;
    Some((
        PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom)?,
        monitor_scale(monitor),
    ))
}

/// Scale of the display under a desktop point (the nearest one if the point
/// is between displays).
pub fn scale_at(point: PhysicalPoint) -> ScaleFactor {
    let _dpi = ThreadDpiScope::per_monitor_v2();
    // SAFETY: plain query; never returns null with MONITOR_DEFAULTTONEAREST.
    let monitor = unsafe { MonitorFromPoint(POINT { x: point.x, y: point.y }, MONITOR_DEFAULTTONEAREST) };
    monitor_scale(monitor)
}

fn monitor_scale(monitor: HMONITOR) -> ScaleFactor {
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: both out-pointers are valid, writable u32s.
    let ok = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_ok();
    ok.then(|| ScaleFactor::from_dpi(x))
        .flatten()
        .unwrap_or(ScaleFactor::IDENTITY)
}

unsafe extern "system" fn collect_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `&mut Vec<HMONITOR>` passed by `list`, valid for the whole enumeration.
    let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    true.into()
}

fn describe(monitor: HMONITOR, details: &HashMap<String, PathDetails>) -> Result<Option<DisplayInfo>, PlatformError> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is a MONITORINFOEXW whose cbSize tells the OS it may write the extended fields.
    if !unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) }.as_bool() {
        return Ok(None);
    }
    let device = from_wide(&info.szDevice);
    let rect = |r: RECT| PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom);
    let (Some(bounds), Some(work_area)) = (rect(info.monitorInfo.rcMonitor), rect(info.monitorInfo.rcWork)) else {
        return Ok(None);
    };

    let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
    // SAFETY: both out-pointers are valid, writable u32s.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .map_err(win32("GetDpiForMonitor"))?;
    let scale = ScaleFactor::from_dpi(dpi_x).unwrap_or(ScaleFactor::IDENTITY);

    let path = details.get(&device);
    let is_internal = path.is_some_and(|p| p.is_internal);
    let name = match path.map(|p| p.friendly_name.as_str()) {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ if is_internal => "Built-in display".to_owned(),
        _ => device.clone(),
    };

    Ok(Some(DisplayInfo {
        id: DisplayId::new(device),
        name,
        bounds,
        work_area,
        scale,
        refresh_hz: path.and_then(|p| p.refresh_hz),
        is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        is_internal,
    }))
}

#[derive(Debug, Default)]
struct PathDetails {
    friendly_name: String,
    is_internal: bool,
    refresh_hz: Option<f64>,
}

/// Monitor names, connection type and exact refresh rates from the
/// DisplayConfig API, keyed by GDI device name (`\\.\DISPLAY1`).
fn path_details() -> Result<HashMap<String, PathDetails>, PlatformError> {
    let paths = active_paths()?;
    let mut out = HashMap::with_capacity(paths.len());
    for path in &paths {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: the header describes `source`, a correctly sized SOURCE_DEVICE_NAME packet.
        if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0 {
            continue;
        }

        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: the header describes `target`, a correctly sized TARGET_DEVICE_NAME packet.
        let friendly_name = if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0 {
            from_wide(&target.monitorFriendlyDeviceName)
        } else {
            String::new()
        };

        let tech = path.targetInfo.outputTechnology;
        let rate = path.targetInfo.refreshRate;
        let details = PathDetails {
            friendly_name,
            is_internal: tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
            refresh_hz: (rate.Denominator != 0 && rate.Numerator != 0)
                .then(|| f64::from(rate.Numerator) / f64::from(rate.Denominator)),
        };
        // In clone mode several targets share one source: keep the first.
        out.entry(from_wide(&source.viewGdiDeviceName)).or_insert(details);
    }
    Ok(out)
}

fn active_paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>, PlatformError> {
    // The topology can change between the size query and the data query.
    for _ in 0..MAX_CONFIG_RETRIES {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        // SAFETY: both out-pointers are valid, writable u32s.
        unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) }
            .ok()
            .map_err(win32("GetDisplayConfigBufferSizes"))?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: the arrays hold exactly `path_count` / `mode_count` elements, as declared.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        status.ok().map_err(win32("QueryDisplayConfig"))?;
        paths.truncate(path_count as usize);
        return Ok(paths);
    }
    Err(PlatformError::Win32 {
        operation: "QueryDisplayConfig",
        source: ERROR_INSUFFICIENT_BUFFER.to_hresult().into(),
    })
}
