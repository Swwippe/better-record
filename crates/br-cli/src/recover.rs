//! `br recover`: repairs a bundle left `recording` by a crash or a kill.

use std::path::PathBuf;
use std::process::ExitCode;

use br_engine::{RecoveryReport, recover};
use br_project::schema::RecordingStatus;
use clap::Args;

#[derive(Debug, Args)]
pub(crate) struct RecoverArgs {
    /// The `.brec` bundle.
    path: PathBuf,
    /// Print the report as JSON.
    #[arg(long)]
    json: bool,
}

pub(crate) fn run(args: &RecoverArgs) -> ExitCode {
    match recover(&args.path) {
        Ok(report) => {
            if args.json {
                match serde_json::to_string_pretty(&report) {
                    Ok(s) => println!("{s}"),
                    Err(e) => eprintln!("br: could not serialize the report: {e}"),
                }
            } else {
                print_report(&args.path, &report);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("br: {e} [{}]", e.code());
            ExitCode::FAILURE
        }
    }
}

fn status(s: RecordingStatus) -> &'static str {
    match s {
        RecordingStatus::Recording => "recording",
        RecordingStatus::Complete => "complete",
        RecordingStatus::Recovered => "recovered",
    }
}

#[expect(clippy::cast_precision_loss, reason = "display only")]
fn print_report(path: &std::path::Path, r: &RecoveryReport) {
    if let Some(owner) = &r.orphaned_lock {
        match owner {
            Some(o) => println!(
                "Lock       left by process {} (since {}), which ended without releasing it",
                o.pid, o.since
            ),
            None => println!("Lock       left by a process that ended without releasing it"),
        }
    }
    if !r.changed {
        println!("Nothing to do: {} is {}", path.display(), status(r.previous_status));
        return;
    }
    println!("Recovered  {}", path.display());
    for s in &r.segments {
        if s.removed {
            println!("  {}  removed from the project: no complete video fragment", s.id);
            continue;
        }
        println!(
            "  {}  {:.2} s, video from {:.1} ms: {} frames kept ({} bytes cut), {} input events kept ({} bytes cut)",
            s.id,
            s.duration.as_nanos() as f64 / 1e9,
            s.start_offset.as_nanos() as f64 / 1e6,
            s.video_samples,
            s.video_trimmed_bytes,
            s.input_events,
            s.input_trimmed_bytes,
        );
    }
}
