use std::process::ExitCode;

use br_core::ErrorCode;
use br_platform::{ClockInfo, DisplayInfo, DpiAwareness, DpiStatus, PlatformError, WindowInfo};
use serde::Serialize;

const TITLE_WIDTH: usize = 60;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    clock: ClockInfo,
    dpi: Section<DpiStatus>,
    displays: Section<Vec<DisplayInfo>>,
    windows: Section<Vec<WindowInfo>>,
}

/// One part of the report: its data, or why it could not be collected.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Section<T> {
    Ok(T),
    Err { error: ErrorReport },
}

#[derive(Debug, Serialize)]
struct ErrorReport {
    code: ErrorCode,
    message: String,
}

impl<T> From<Result<T, PlatformError>> for Section<T> {
    fn from(r: Result<T, PlatformError>) -> Self {
        match r {
            Ok(v) => Self::Ok(v),
            Err(e) => Self::Err {
                error: ErrorReport {
                    code: e.code(),
                    message: e.to_string(),
                },
            },
        }
    }
}

impl<T> Section<T> {
    /// Unsupported sections are expected on some OSes and do not fail the command.
    fn is_failure(&self) -> bool {
        matches!(self, Self::Err { error } if error.code != ErrorCode::Unsupported)
    }
}

pub(crate) fn run(json: bool) -> ExitCode {
    // First, so that the rest of the report reflects the awareness `br` runs with.
    let dpi = br_platform::ensure_dpi_awareness().into();
    let report = Report {
        clock: br_platform::clock_info(),
        dpi,
        displays: br_platform::list_displays().into(),
        windows: br_platform::list_windows().into(),
    };

    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("br: could not serialize the report: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print_table(&report);
    }

    let failed = report.dpi.is_failure() || report.displays.is_failure() || report.windows.is_failure();
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn print_table(r: &Report) {
    println!(
        "Clock     {}, {:.3} MHz",
        r.clock.source,
        r.clock.frequency_hz as f64 / 1e6
    );
    match &r.dpi {
        Section::Ok(s) => {
            let origin = if s.changed_at_runtime {
                "set at runtime"
            } else {
                "from manifest"
            };
            match s.awareness {
                DpiAwareness::NotApplicable => println!("DPI       not applicable on this OS"),
                a => println!("DPI       {a:?} ({origin})"),
            }
        }
        Section::Err { error } => println!("DPI       error: {}", error.message),
    }

    println!();
    match &r.displays {
        Section::Ok(displays) => {
            println!("Displays ({})", displays.len());
            for d in displays {
                let refresh = d
                    .refresh_hz
                    .map_or_else(|| "    ? Hz".to_owned(), |hz| format!("{hz:>6.2} Hz"));
                println!(
                    "  {} {:<14} {:<22} {:>5} x {:<5} at ({}, {})  {:>4.0} %  {}  work area {} x {}",
                    if d.is_primary { "*" } else { " " },
                    d.id,
                    truncate(&d.name, 22),
                    d.bounds.width,
                    d.bounds.height,
                    d.bounds.x,
                    d.bounds.y,
                    d.scale.get() * 100.0,
                    refresh,
                    d.work_area.width,
                    d.work_area.height,
                );
            }
        }
        Section::Err { error } => println!("Displays  {}", error.message),
    }

    println!();
    match &r.windows {
        Section::Ok(windows) => {
            println!("Windows ({})", windows.len());
            for w in windows {
                let geometry = w.bounds.map_or_else(
                    || "minimized".to_owned(),
                    |b| format!("{:>5} x {:<5} at ({}, {})", b.width, b.height, b.x, b.y),
                );
                println!(
                    "  {:<10} {:<24} {:<30} {}",
                    w.id.to_string(),
                    truncate(w.executable.as_deref().unwrap_or("?"), 24),
                    geometry,
                    truncate(&w.title, TITLE_WIDTH),
                );
            }
        }
        Section::Err { error } => println!("Windows   {}", error.message),
    }
}

/// Shortens to `max` characters (not bytes), marking the cut with an ellipsis.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn truncate_counts_characters() {
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abcd", 3), "ab\u{2026}");
        assert_eq!(truncate("éèêë", 3), "éè\u{2026}");
    }
}
