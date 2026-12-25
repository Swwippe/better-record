//! `br record`.
//!
//! - `--out PATH`: records a `.brec` bundle (video, input, cursors) until the
//!   duration ends, Ctrl+C, or the source goes away, then reports what was
//!   written and everything that was dropped.
//! - `--dry`: captures, measures the frame cadence and the capture latency,
//!   and discards the frames.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;

/// What the dialog of the desktop offers.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Asked {
    Display,
    Window,
}

#[derive(Debug, Args)]
pub(crate) struct RecordArgs {
    /// The `.brec` bundle to record into. It must not exist.
    #[arg(long, required_unless_present = "dry", conflicts_with = "dry")]
    out: Option<PathBuf>,
    /// Capture and measure without writing anything to disk.
    #[arg(long)]
    dry: bool,
    /// Display to capture: its number in `br probe`, its id, or its name.
    /// Defaults to the primary display.
    #[arg(long, conflicts_with = "window")]
    display: Option<String>,
    /// With several displays, goes to the one where the pointer is.
    #[arg(long, conflicts_with_all = ["window", "dry"])]
    follow_pointer: bool,
    /// The mouse draws while Ctrl and Alt are held.
    #[arg(long, conflicts_with = "dry")]
    drawing: bool,
    /// Window to capture, by the id shown in `br probe` (e.g. 0x1a2b3c).
    #[arg(long)]
    window: Option<String>,
    /// Lets the desktop ask what to record: the only way under Wayland.
    #[cfg(target_os = "linux")]
    #[arg(long, value_name = "WHAT", conflicts_with_all = ["window", "display"])]
    ask: Option<Asked>,
    /// Length of the capture, in seconds. Defaults to 10 for `--dry`; a
    /// recording runs until Ctrl+C if it is not given.
    #[arg(long)]
    duration: Option<f64>,
    /// Frame rate to guarantee while content moves. Capture runs at the
    /// nearest whole number of display refreshes at or above it.
    #[arg(long, default_value_t = 60)]
    fps: u32,
    /// Capture every display refresh instead (overrides --fps).
    #[arg(long, requires = "dry")]
    every_vsync: bool,
    /// Also encode to H.264 in memory (nothing is written) and report the encoder.
    #[arg(long, requires = "dry")]
    encode: bool,
    /// Use the software H.264 encoder even if a hardware one is available.
    #[arg(long)]
    software_encoder: bool,
    /// Also record what the computer plays, on its own track.
    #[arg(long, requires = "out")]
    system_audio: bool,
    /// Also record the default microphone, on its own track.
    #[arg(long, requires = "out")]
    microphone: bool,
    /// Print the final report as JSON.
    #[arg(long)]
    json: bool,
}

pub(crate) fn run(args: &RecordArgs) -> ExitCode {
    if let Some(d) = args.duration
        && !(d.is_finite() && d > 0.0 && d <= 86_400.0)
    {
        eprintln!("br: --duration must be between 0 and 86400 seconds");
        return ExitCode::from(2);
    }
    match &args.out {
        Some(out) if !args.dry => imp::run_out(args, out),
        _ => imp::run_dry(args, args.duration.unwrap_or(10.0)),
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{ExitCode, RecordArgs};

    pub(super) use super::out::run_out;

    pub(super) fn run_dry(_: &RecordArgs, _: f64) -> ExitCode {
        eprintln!("br: measuring the capture is not supported on this OS yet [unsupported]");
        ExitCode::FAILURE
    }
}

mod out;
mod target;

#[cfg(windows)]
mod imp {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use br_capture::wgc::{AdapterSelection, CaptureInfo, D3D11Device, WgcCapture};
    use br_capture::{
        CadenceAnalyzer, CadenceReport, CaptureError, CaptureOptions, CaptureStats, EndReason, frame_interval,
    };
    use br_codec::mf::MfH264Encoder;
    use br_codec::{CodecError, EncoderConfig, EncoderInfo, EncoderStats};
    use br_core::{ErrorCode, MonotonicClock, PhysicalSize};
    use br_platform::{SystemClock, list_displays};
    use serde::Serialize;
    use std::sync::mpsc::RecvTimeoutError;

    use super::target::resolve_target;
    use super::{ExitCode, RecordArgs};

    pub(super) use super::out::run_out;

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct DryRunReport {
        info: CaptureInfo,
        stats: CaptureStats,
        cadence: CadenceReport,
        content_sizes: Vec<PhysicalSize>,
        end_reason: Option<EndReason>,
        encoding: Option<EncodeReport>,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct EncodeReport {
        info: EncoderInfo,
        stats: EncoderStats,
        average_kbps: f64,
    }

    /// Failures of a dry run, with the stable code shown to the user.
    #[derive(Debug, thiserror::Error)]
    enum DryRunError {
        #[error(transparent)]
        Capture(#[from] CaptureError),
        #[error(transparent)]
        Codec(#[from] CodecError),
    }

    impl DryRunError {
        fn code(&self) -> ErrorCode {
            match self {
                Self::Capture(e) => e.code(),
                Self::Codec(e) => e.code(),
            }
        }
    }

    pub(super) fn run_dry(args: &RecordArgs, duration: f64) -> ExitCode {
        if let Err(e) = br_platform::ensure_dpi_awareness() {
            eprintln!("br: {e}");
        }
        match capture(args, duration) {
            Ok(report) => {
                if args.json {
                    match serde_json::to_string_pretty(&report) {
                        Ok(s) => println!("{s}"),
                        Err(e) => eprintln!("br: could not serialize the report: {e}"),
                    }
                } else {
                    print_summary(&report);
                }
                if report.end_reason == Some(EndReason::SourceLost) {
                    let e = CaptureError::SourceLost;
                    eprintln!("br: {e} [{}]", e.code());
                    return ExitCode::FAILURE;
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("br: {e} [{}]", e.code());
                ExitCode::FAILURE
            }
        }
    }

    fn capture(args: &RecordArgs, duration: f64) -> Result<DryRunReport, DryRunError> {
        let displays = list_displays().map_err(CaptureError::from)?;
        let (target, display) = resolve_target(args, &displays)?;
        let selection = display.map_or(AdapterSelection::Default, |d| {
            AdapterSelection::ForDisplay(d.id.clone())
        });
        let device = D3D11Device::create(&selection).or_else(|_| D3D11Device::create(&AdapterSelection::Default))?;

        let refresh_hz = display.and_then(|d| d.refresh_hz);
        let target_fps = (!args.every_vsync).then_some(args.fps);
        let options = CaptureOptions {
            target,
            frame_interval: frame_interval(refresh_hz, target_fps),
        };
        // Frame times are relative to this instant, the segment origin of a real recording.
        let origin = SystemClock.now();
        let capture = WgcCapture::prepare(Arc::clone(&device), &options)?;
        // Without pacing control the OS default applies: assume every vsync,
        // and let long intervals show up in the report.
        let nominal = if capture.info().frame_interval_applied {
            options.frame_interval
        } else {
            frame_interval(refresh_hz, None)
        };
        if !args.json {
            print_header(capture.info(), refresh_hz, nominal);
        }

        let mut encoder = if args.encode {
            let config = EncoderConfig::new(capture.info().initial_size, args.fps);
            let encoder = MfH264Encoder::new(Arc::clone(&device), &config, origin)?;
            if !args.json {
                print_encoder(encoder.info());
            }
            Some(encoder)
        } else {
            None
        };

        // The encoder is ready before the first frame: none is lost to its start-up.
        capture.begin()?;
        let mut cadence = CadenceAnalyzer::new(nominal);
        let mut sizes = BTreeSet::new();
        let start = Instant::now();
        let deadline = start + Duration::from_secs_f64(duration);
        let mut tick = Tick::new(start);
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let wait = deadline.min(tick.next).saturating_duration_since(now);
            match capture.frames().recv_timeout(wait) {
                Ok(frame) => {
                    cadence.record(frame.timing);
                    tick.frames += 1;
                    sizes.insert((frame.content_size.width, frame.content_size.height));
                    if let Some(encoder) = &mut encoder {
                        let texture = frame.texture()?;
                        encoder.encode(&texture, frame.valid_size(), frame.timing.pts)?;
                        // Packets are only counted: nothing is written in a dry run.
                        encoder.packets().for_each(drop);
                    }
                    // Dropping the frame returns its buffer.
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if Instant::now() >= tick.next && !args.json {
                tick.print(&capture.stats(), start);
            }
        }

        let span_s = (Instant::now() - start).as_secs_f64();
        let encoding = match encoder {
            Some(encoder) => {
                let info = encoder.info().clone();
                let (_, stats) = encoder.finish()?;
                let average_kbps = if span_s > 0.0 {
                    stats.bytes as f64 * 8.0 / span_s / 1e3
                } else {
                    0.0
                };
                Some(EncodeReport {
                    info,
                    stats,
                    average_kbps,
                })
            }
            None => None,
        };

        Ok(DryRunReport {
            encoding,
            info: capture.info().clone(),
            end_reason: capture.end_reason(),
            stats: capture.stop(),
            cadence: cadence.report(),
            content_sizes: sizes.into_iter().map(|(w, h)| PhysicalSize::new(w, h)).collect(),
        })
    }

    /// Once-per-second progress line.
    struct Tick {
        next: Instant,
        frames: u64,
        last_dropped: u64,
    }

    impl Tick {
        fn new(start: Instant) -> Self {
            Self {
                next: start + Duration::from_secs(1),
                frames: 0,
                last_dropped: 0,
            }
        }

        fn print(&mut self, stats: &CaptureStats, start: Instant) {
            let dropped = stats.dropped_backpressure - self.last_dropped;
            println!(
                "  {:>4.0} s  {:>5} frames  {:>4} dropped  {} x {}",
                (Instant::now() - start).as_secs_f64(),
                self.frames,
                dropped,
                stats.last_content_size.width,
                stats.last_content_size.height,
            );
            self.last_dropped = stats.dropped_backpressure;
            self.frames = 0;
            self.next += Duration::from_secs(1);
        }
    }

    fn print_header(info: &CaptureInfo, refresh_hz: Option<f64>, nominal: Duration) {
        let a = &info.adapter;
        println!(
            "Source     {} ({} x {})",
            info.source_name, info.initial_size.width, info.initial_size.height
        );
        println!(
            "Adapter    {}  LUID {}  video support: {}",
            a.name,
            a.luid,
            if a.video_support { "yes" } else { "no" }
        );
        println!(
            "Cursor     {}   Border {:?}",
            if info.cursor_excluded {
                "excluded"
            } else {
                "INCLUDED (Windows too old)"
            },
            info.border,
        );
        let refresh = refresh_hz.map_or_else(|| "unknown refresh".to_owned(), |hz| format!("{hz:.2} Hz display"));
        if info.frame_interval_applied {
            println!(
                "Pacing     one frame every {:.2} ms at most ({:.1} fps, {refresh})",
                info.frame_interval_ms,
                1e3 / info.frame_interval_ms
            );
        } else {
            println!(
                "Pacing     NOT APPLIED (needs Windows 11 24H2): OS default, expecting {:.2} ms ({refresh})",
                nominal.as_secs_f64() * 1e3
            );
        }
        println!();
    }

    fn print_encoder(i: &EncoderInfo) {
        println!(
            "Encoder    {} ({}{}), {} input via {:?}, {} x {}, {:?}, GOP {} frames",
            i.name,
            if i.hardware { "hardware" } else { "software" },
            i.adapter_luid
                .as_deref()
                .map(|l| format!(" on {l}"))
                .unwrap_or_default(),
            if i.gpu_input { "GPU" } else { "CPU" },
            i.converter,
            i.encoded_size.width,
            i.encoded_size.height,
            i.rate_control,
            i.gop_frames,
        );
        println!();
    }

    fn print_summary(r: &DryRunReport) {
        let c = &r.cadence;
        let s = &r.stats;
        println!();
        println!(
            "Delivered        {} frames over {:.2} s ({:.1} fps average)",
            c.frames,
            c.span_ms / 1e3,
            c.average_fps
        );
        if let Some(i) = c.interval_ms {
            println!(
                "Intervals        p50 {:.2}  p95 {:.2}  p99 {:.2}  max {:.2} ms",
                i.p50, i.p95, i.p99, i.max
            );
        }
        println!(
            "Idle gaps        {:>4}  static content, not a problem ({:.0} ms in total, longest {:.0} ms)",
            c.idle_gaps.count, c.idle_gaps.total_ms, c.idle_gaps.longest_ms
        );
        println!(
            "Pipeline stalls  {:>4}  frames held up ({:.0} ms lost, longest {:.0} ms)",
            c.stalls.count, c.stalls.total_ms, c.stalls.longest_ms
        );
        println!(
            "  late frames    {:>4}  (arrived more than {:.1} ms after composition)",
            c.late_frames, c.late_threshold_ms
        );
        println!(
            "  dropped        {:>4}  (consumer behind, frame returned to the pool)",
            s.dropped_backpressure
        );
        println!(
            "  starvations    {:>4}  (every pool buffer held at once)",
            s.pool_starvations
        );
        if let Some(l) = c.latency_ms {
            println!(
                "Latency          min {:.3}  p50 {:.3}  p99 {:.3}  max {:.3} ms   (arrival - pts)",
                l.min, l.p50, l.p99, l.max
            );
        }
        let clocks_ok = c.clock_mismatches == 0 && c.out_of_order == 0;
        println!(
            "Clock check      {}  ({} mismatches, {} out-of-order pts; {} frames arrived ahead of their vsync pts, expected)",
            if clocks_ok {
                "OK, capture timestamps share our clock"
            } else {
                "MISMATCH"
            },
            c.clock_mismatches,
            c.out_of_order,
            c.ahead_of_pts
        );
        let sizes: Vec<String> = r
            .content_sizes
            .iter()
            .map(|z| format!("{} x {}", z.width, z.height))
            .collect();
        println!("Resizes          {:>4}  sizes seen: {}", s.resizes, sizes.join(", "));
        if let Some(e) = &r.encoding {
            let st = &e.stats;
            println!();
            println!(
                "Encoded          {} packets ({} keyframes), {:.0} kbit/s average, {} stream change(s)",
                st.packets, st.keyframes, e.average_kbps, st.stream_changes
            );
            println!(
                "  dropped        {:>4}  (no free NV12 surface: the encoder was behind)",
                st.dropped_no_slot
            );
            println!("  leaked         {:>4}  NV12 surfaces after drain", st.surfaces_leaked);
        }
        if s.callback_errors > 0 {
            println!("Callback errors  {:>4}  (see log)", s.callback_errors);
        }
    }
}
