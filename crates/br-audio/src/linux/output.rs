//! Playing on the default sound output, through the sound server.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use pollster::block_on;
use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{ChannelMap, ChannelVolume, DEFAULT_SINK, PlaybackStreamParams, SampleFormat, SampleSpec};
use pulseaudio::{Client, PlaybackSource, PlaybackStream};

use super::NAME;
use crate::{AudioError, SAMPLE_RATE};

/// Bytes of a sample of both channels.
const FRAME: usize = 8;
/// What the server keeps of its own, and has before it begins: 50 and 20 ms.
const SERVER: u32 = SAMPLE_RATE / 20 * FRAME as u32;
const BEFORE: u32 = SAMPLE_RATE / 50 * FRAME as u32;
/// How often the server is asked where it is.
const MEASURE_PERIOD: Duration = Duration::from_millis(100);

/// Samples that the server did not take yet.
#[derive(Default)]
struct Waiting {
    bytes: VecDeque<u8>,
    server: Option<Waker>,
}

fn lock(waiting: &Mutex<Waiting>) -> MutexGuard<'_, Waiting> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Source(Arc<Mutex<Waiting>>);

impl PlaybackSource for Source {
    fn poll_read(self: Pin<&mut Self>, context: &mut Context<'_>, buffer: &mut [u8]) -> Poll<usize> {
        let mut waiting = lock(&self.0);
        let length = buffer.len().min(waiting.bytes.len()) / FRAME * FRAME;
        if length == 0 {
            waiting.server = Some(context.waker().clone());
            return Poll::Pending;
        }
        for (to, from) in buffer.iter_mut().zip(waiting.bytes.drain(..length)) {
            *to = from;
        }
        Poll::Ready(length)
    }
}

/// Opens the speakers.
pub(crate) struct Speakers;

impl Speakers {
    pub(crate) fn new() -> Self {
        Self
    }

    #[expect(clippy::unused_self, reason = "the same call for every system")]
    pub(crate) fn open(&self) -> Result<Output, AudioError> {
        // A connection of its own: the server may have been restarted.
        let client = Client::from_env(NAME)?;
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        let params = PlaybackStreamParams {
            sample_spec: SampleSpec {
                format: SampleFormat::Float32Le,
                channels: 2,
                sample_rate: SAMPLE_RATE,
            },
            channel_map: ChannelMap::stereo(),
            sink_name: Some(DEFAULT_SINK.to_owned()),
            buffer_attr: BufferAttr {
                target_length: SERVER,
                pre_buffering: BEFORE,
                ..BufferAttr::default()
            },
            flags: StreamFlags {
                adjust_latency: true,
                ..StreamFlags::default()
            },
            cvolume: Some(ChannelVolume::norm(2)),
            ..PlaybackStreamParams::default()
        };
        let stream = block_on(client.create_playback_stream(params, Source(Arc::clone(&waiting))))?;
        Ok(Output {
            client,
            stream,
            waiting,
            written: 0,
            measure: None,
        })
    }
}

/// Where the server was.
#[derive(Clone, Copy)]
struct Measure {
    at: Instant,
    playing: bool,
    /// Samples, of those written, that had left its buffer.
    played: f64,
    /// Seconds from there to the ear.
    latency: f64,
}

/// The speakers, playing.
pub(crate) struct Output {
    client: Client,
    stream: PlaybackStream,
    waiting: Arc<Mutex<Waiting>>,
    /// Samples per channel written.
    written: u64,
    measure: Option<Measure>,
}

impl Output {
    pub(crate) fn is_default(&self) -> bool {
        block_on(self.client.sink_info_by_name(DEFAULT_SINK.to_owned())).is_ok_and(|s| s.index == self.stream.sink())
    }

    fn measure(&mut self) -> Result<Measure, AudioError> {
        if let Some(m) = self.measure
            && m.playing
            && m.at.elapsed() < MEASURE_PERIOD
        {
            return Ok(m);
        }
        let asked = Instant::now();
        let t = block_on(self.stream.timing_info())?;
        // Taken by the server meanwhile at worst: counted once all the same.
        let waiting = lock(&self.waiting).bytes.len() / FRAME;
        let inside = (t.write_offset - t.read_offset).max(0) as f64 / FRAME as f64;
        let measure = Measure {
            at: asked + asked.elapsed() / 2,
            playing: t.playing,
            played: (self.written as f64 - waiting as f64 - inside).max(0.0),
            latency: t.sink_usec as f64 / 1e6,
        };
        self.measure = Some(measure);
        Ok(measure)
    }

    /// Samples written that have not left the server's buffer, and seconds
    /// from there to the ear.
    fn state(&mut self) -> Result<(f64, f64, bool), AudioError> {
        let m = self.measure()?;
        let since = if m.playing { m.at.elapsed().as_secs_f64() } else { 0.0 };
        let played = m.played + since * f64::from(SAMPLE_RATE);
        Ok(((self.written as f64 - played).max(0.0), m.latency, m.playing))
    }

    /// Samples written and not played yet.
    pub(crate) fn queued(&mut self) -> Result<u32, AudioError> {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a second, positive"
        )]
        let queued = self.state()?.0 as u32;
        Ok(queued)
    }

    /// Seconds until a sample written now is heard, once the device plays.
    pub(crate) fn ahead(&mut self) -> Result<Option<f64>, AudioError> {
        let (queued, latency, playing) = self.state()?;
        Ok(playing.then(|| (queued / f64::from(SAMPLE_RATE) + latency).clamp(0.0, 2.0)))
    }

    pub(crate) fn write(&mut self, samples: &[f32]) -> Result<(), AudioError> {
        let server = {
            let mut waiting = lock(&self.waiting);
            waiting.bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
            waiting.server.take()
        };
        self.written += samples.len() as u64 / 2;
        if let Some(server) = server {
            server.wake();
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // Silence at once. The server may already be gone.
        let _ = block_on(self.stream.clone().delete());
    }
}
