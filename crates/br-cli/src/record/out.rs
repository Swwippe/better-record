//! `br record --out`: a recording into a `.brec` bundle.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use br_capture::CaptureTarget;
use br_capture::EndReason;
use br_codec::EncoderPreference;
use br_core::MediaTime;
use br_engine::EngineError;
use br_engine::session::{MicrophoneChoice, Progress, RecordingConfig, RecordingSession, SessionSummary, SoundConfig};
use br_platform::list_displays;
use serde::Serialize;

use super::RecordArgs;
use super::target::resolve_target;

/// How often the stop conditions are checked.
const POLL: Duration = Duration::from_millis(50);

/// What ended the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum StoppedBy {
    Duration,
    Interrupt,
    SourceLost,
    PipelineError,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    stopped_by: StoppedBy,
    #[serde(flatten)]
    summary: &'a SessionSummary,
}

pub(crate) fn run_out(args: &RecordArgs, out: &Path) -> ExitCode {
    if let Err(e) = br_platform::ensure_dpi_awareness() {
        eprintln!("br: {e}");
    }
    let interrupted = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupted);
    // Kept for the whole process: a second Ctrl+C while finalizing must not
    // kill it halfway through writing the bundle.
    if let Err(e) = ctrlc::set_handler(move || flag.store(true, Ordering::Release)) {
        eprintln!("br: cannot handle Ctrl+C: {e}");
        return ExitCode::FAILURE;
    }

    let session = match start(args, out) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("br: {e} [{}]", e.code());
            return ExitCode::FAILURE;
        }
    };
    if !args.json {
        print_header(&session, args.duration);
    }

    // On the session clock, so that the recording lasts what was asked for
    // from its start gate.
    let deadline = args.duration.map(|d| MediaTime::from_nanos((d * 1e9).round() as i64));
    let mut next_tick = Instant::now() + Duration::from_secs(1);
    let stopped_by = loop {
        let progress = session.progress();
        if progress.failed {
            break StoppedBy::PipelineError;
        }
        if progress.source_lost {
            break StoppedBy::SourceLost;
        }
        if interrupted.load(Ordering::Acquire) {
            break StoppedBy::Interrupt;
        }
        if deadline.is_some_and(|d| session.elapsed() >= d) {
            break StoppedBy::Duration;
        }
        let now = Instant::now();
        if now >= next_tick {
            if !args.json {
                print_progress(&session, &progress);
            }
            next_tick += Duration::from_secs(1);
        }
        std::thread::sleep(POLL);
    };

    if !args.json {
        println!();
        println!("Stopping ({})...", stopped_by_text(stopped_by));
    }
    match session.stop() {
        Ok(summary) => {
            if args.json {
                let report = Report {
                    stopped_by,
                    summary: &summary,
                };
                match serde_json::to_string_pretty(&report) {
                    Ok(s) => println!("{s}"),
                    Err(e) => eprintln!("br: could not serialize the report: {e}"),
                }
            } else {
                print_summary(&summary, stopped_by);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("br: {e} [{}]", e.code());
            eprintln!(
                "br: what reached the disk was kept; {} is marked recovered",
                out.display()
            );
            ExitCode::FAILURE
        }
    }
}

fn target(args: &RecordArgs) -> Result<CaptureTarget, EngineError> {
    #[cfg(target_os = "linux")]
    if let Some(asked) = args.ask {
        use br_capture::portal::{What, pick};
        let picked = pick(match asked {
            super::Asked::Display => What::Display,
            super::Asked::Window => What::Window,
        })?;
        return Ok(CaptureTarget::Picked(picked));
    }
    Ok(resolve_target(args, &list_displays()?)?.0)
}

fn start(args: &RecordArgs, out: &Path) -> Result<RecordingSession, EngineError> {
    let target = target(args)?;
    RecordingSession::start(&RecordingConfig {
        replay_minutes: 0,
        clips_only: None,
        follow_pointer: args.follow_pointer,
        drawing: args.drawing,
        bundle: out.to_path_buf(),
        target,
        fps: args.fps,
        encoder: if args.software_encoder {
            EncoderPreference::SoftwareOnly
        } else {
            EncoderPreference::HardwareFirst
        },
        webcam: None,
        adapter: None,
        sound: SoundConfig {
            system: args.system_audio,
            microphone: args.microphone.then_some(MicrophoneChoice::Default),
        },
        own_shortcut: None,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

fn stopped_by_text(s: StoppedBy) -> &'static str {
    match s {
        StoppedBy::Duration => "duration reached",
        StoppedBy::Interrupt => "interrupted",
        StoppedBy::SourceLost => "the source went away",
        StoppedBy::PipelineError => "pipeline error",
    }
}

fn print_header(session: &RecordingSession, duration: Option<f64>) {
    let i = session.info();
    let e = &i.encoder;
    println!("Bundle     {}", i.bundle.display());
    println!(
        "Source     {} ({} x {}), one frame every {:.2} ms at most",
        i.capture.source_name, i.capture.initial_size.width, i.capture.initial_size.height, i.frame_interval_ms
    );
    println!(
        "Encoder    {} ({}), {} x {}, GOP {} frames",
        e.name,
        if e.hardware { "hardware" } else { "software" },
        e.encoded_size.width,
        e.encoded_size.height,
        e.gop_frames,
    );
    match duration {
        Some(d) => println!("Recording  for {d} s (Ctrl+C stops earlier)"),
        None => println!("Recording  until Ctrl+C"),
    }
    println!();
}

fn print_progress(session: &RecordingSession, p: &Progress) {
    println!(
        "  {:>6.1} s  {:>6} frames  {:>6} written  {:>8.1} MB",
        seconds(session.elapsed().as_nanos()),
        p.frames,
        p.packets,
        mb(p.bytes),
    );
}

fn print_summary(s: &SessionSummary, stopped_by: StoppedBy) {
    let c = &s.capture;
    let e = &s.encoder;
    let m = &s.mux;
    let i = &s.input;
    let duration = seconds(s.duration.as_nanos());
    println!();
    println!("Recorded         {}", s.info.bundle.display());
    println!(
        "                 {duration:.2} s, complete, stopped: {}",
        stopped_by_text(stopped_by)
    );
    let kbps = if duration > 0.0 {
        m.bytes as f64 * 8.0 / duration / 1e3
    } else {
        0.0
    };
    println!(
        "Video            {} frames captured, {} encoded, {} written ({:.1} MB, {kbps:.0} kbit/s)",
        c.delivered,
        e.packets,
        m.samples,
        mb(m.bytes)
    );
    println!(
        "  fragments      {:>5}  one per keyframe ({} forced by time while frames were sparse)",
        m.fragments, e.forced_keyframes
    );
    println!(
        "  first frame    {:.1} ms after the start gate (video start offset on the input timeline)",
        s.video_start_offset.as_nanos() as f64 / 1e6
    );
    println!("Drops");
    println!(
        "  capture        {:>5}  consumer behind, frame returned to the pool",
        c.dropped_backpressure
    );
    println!(
        "  pool starved   {:>5}  every capture buffer held at once",
        c.pool_starvations
    );
    println!(
        "  encoder        {:>5}  no free NV12 surface, the encoder was behind",
        e.dropped_no_slot
    );
    println!(
        "  before start   {:>5}  frames timed before the start gate",
        e.skipped_before_origin
    );
    println!(
        "  before IDR     {:>5}  packets before the first keyframe",
        s.packets_before_keyframe
    );
    println!(
        "  input ring     {:>5}  input events lost to a full ring",
        i.ring_overflows
    );
    println!(
        "Input            {} events written, {} cursor shapes ({} images), {} geometry changes",
        i.events_written, i.cursor_shapes, i.cursor_images, i.geometry_changes
    );
    println!(
        "  late events    {:>5}  arrived after later ones were written, moved forward",
        i.late_events
    );
    println!(
        "  polled moves   {:>5}  positions only the cursor poll saw (the start position, or an elevated window in focus)",
        i.polled_moves
    );
    if e.timestamp_adjustments > 0 || m.tick_adjustments > 0 {
        println!(
            "Timestamps       {} encoder and {} muxer adjustments",
            e.timestamp_adjustments, m.tick_adjustments
        );
    }
    if s.end_reason == Some(EndReason::SourceLost) {
        println!("Source           went away during the recording");
    }
    if e.surfaces_leaked > 0 || c.callback_errors > 0 {
        println!(
            "Warnings         {} NV12 surfaces leaked, {} capture callback errors (see log)",
            e.surfaces_leaked, c.callback_errors
        );
    }
}

#[expect(clippy::cast_precision_loss, reason = "display only")]
fn seconds(ns: i64) -> f64 {
    ns as f64 / 1e9
}

#[expect(clippy::cast_precision_loss, reason = "display only")]
fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1e6
}
