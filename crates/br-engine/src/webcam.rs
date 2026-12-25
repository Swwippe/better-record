//! The webcam of a recording: its own video track, on the same clock as the
//! screen. It has its own thread, graphics device and encoder; when it fails
//! during a recording, what it filmed is kept and the screen goes on.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel, sync_channel};
use std::time::Duration;

pub use br_codec::webcam::WebcamInfo;
use br_codec::webcam::{Device, PictureSource, ask_permission, open_webcam};
use br_codec::{EncoderConfig, EncoderPreference};
use br_core::{MonoTime, PhysicalSize};

use crate::EngineError;
use crate::backend::{avcc, encode_image, webcam_device, webcam_encoder};
use crate::video_file::VideoFile;

/// Webcams can take seconds to turn on.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// A webcam that stopped answering is left behind after this.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// The webcams plugged in and the virtual cameras. Does not turn them on.
pub fn webcams() -> Result<Vec<WebcamInfo>, EngineError> {
    Ok(br_codec::webcam::webcams()?)
}

/// What the project says of the track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebcamTrack {
    pub size: PhysicalSize,
    pub fps: u32,
}

#[derive(Debug, Default)]
struct Flags {
    stop: AtomicBool,
    lost: AtomicBool,
    paused: AtomicBool,
}

#[derive(Debug)]
pub struct WebcamRecorder {
    origin: Sender<MonoTime>,
    flags: Arc<Flags>,
    done: Receiver<Result<(), EngineError>>,
}

impl WebcamRecorder {
    /// Turns on the webcam `id` and gets everything ready to record it into
    /// the MP4 at `path`.
    pub fn prepare(id: &str, path: PathBuf) -> Result<(Self, WebcamTrack), EngineError> {
        ask_permission()?;
        let id = id.to_owned();
        Self::prepare_source(move |device| Ok(open_webcam(&id, device)?), path)
    }

    /// Records what `open` gives (it is called on the recording thread).
    pub fn prepare_source<S: PictureSource>(
        open: impl FnOnce(Device) -> Result<S, EngineError> + Send + 'static,
        path: PathBuf,
    ) -> Result<(Self, WebcamTrack), EngineError> {
        let (origin, origin_rx) = channel();
        let (ready_tx, ready) = sync_channel(1);
        let (done_tx, done) = sync_channel(1);
        let flags = Arc::new(Flags::default());
        std::thread::Builder::new()
            .name("webcam".into())
            .spawn({
                let flags = Arc::clone(&flags);
                move || {
                    let result = record(open, path, &origin_rx, &ready_tx, &flags);
                    if let Err(e) = &result {
                        tracing::warn!("webcam: {e}");
                        flags.lost.store(true, Ordering::Release);
                    }
                    // Before it is ready, that is who waits.
                    if let Err(failed) = done_tx.send(result) {
                        drop(failed);
                    }
                }
            })
            .map_err(|e| EngineError::Internal(e.to_string()))?;
        match ready.recv_timeout(OPEN_TIMEOUT) {
            Ok(track) => Ok((Self { origin, flags, done }, track)),
            Err(_) => {
                flags.stop.store(true, Ordering::Release);
                // Ended without being ready: why.
                match done.try_recv() {
                    Ok(Err(e)) => Err(e),
                    _ => Err(EngineError::Internal("the webcam does not answer".into())),
                }
            }
        }
    }

    /// Starts recording: pictures taken from `origin` on are kept.
    pub fn begin(&self, origin: MonoTime) {
        // The thread is gone only after a failure, which `stop` reports.
        let _ = self.origin.send(origin);
    }

    /// Its pictures are not kept while `paused`.
    pub fn set_paused(&self, paused: bool) {
        self.flags.paused.store(paused, Ordering::Release);
    }

    /// It failed or was unplugged; the track ends there.
    pub fn is_lost(&self) -> bool {
        self.flags.lost.load(Ordering::Acquire)
    }

    /// Ends and syncs the file.
    pub fn stop(self) -> Result<(), EngineError> {
        self.flags.stop.store(true, Ordering::Release);
        self.done
            .recv_timeout(STOP_TIMEOUT)
            .unwrap_or_else(|_| Err(EngineError::Internal("the webcam did not stop in time".into())))
    }
}

impl Drop for WebcamRecorder {
    fn drop(&mut self) {
        self.flags.stop.store(true, Ordering::Release);
    }
}

fn record<S: PictureSource>(
    open: impl FnOnce(Device) -> Result<S, EngineError>,
    path: PathBuf,
    origin: &Receiver<MonoTime>,
    ready: &SyncSender<WebcamTrack>,
    flags: &Flags,
) -> Result<(), EngineError> {
    let device = webcam_device()?;
    let mut source = open(device.clone())?;
    let (size, fps) = (source.size(), source.fps().clamp(1, 60));
    let mut encoder = webcam_encoder(
        device,
        &EncoderConfig {
            preference: EncoderPreference::HardwareFirst,
            ..EncoderConfig::new(size, fps)
        },
    )?;
    let mut file = VideoFile::new(path, fps);
    let _ = ready.send(WebcamTrack {
        size: encoder.info().encoded_size,
        fps,
    });

    // The webcam runs before the recording does: it needs time to adapt to
    // the light.
    let mut begun = false;
    // Virtual cameras may give far more pictures than they should.
    let shortest = 750_000_000 / u64::from(fps);
    let mut last: Option<MonoTime> = None;
    let mut outcome = Ok(());
    while !flags.stop.load(Ordering::Acquire) {
        if !begun {
            match origin.try_recv() {
                Ok(origin) => {
                    encoder.set_origin(origin)?;
                    begun = true;
                }
                Err(TryRecvError::Empty) => {}
                // The recording did not start.
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        match source.next_picture() {
            Ok(Some((image, time)))
                if begun
                    && !flags.paused.load(Ordering::Acquire)
                    && last.is_none_or(|l| time.as_nanos() >= l.as_nanos() + shortest) =>
            {
                last = Some(time);
                encode_image(&mut encoder, image, size, time)?;
            }
            Ok(_) => {}
            Err(e) => {
                outcome = Err(e.into());
                break;
            }
        }
        let packets: Vec<_> = encoder.packets().collect();
        for p in &packets {
            file.write(p, || avcc(&encoder))?;
        }
    }
    // Off as soon as it is not used.
    drop(source);
    let avcc = avcc(&encoder);
    let (rest, _) = encoder.finish()?;
    for p in &rest {
        file.write(p, || avcc.clone())?;
    }
    file.finish()?;
    outcome
}
