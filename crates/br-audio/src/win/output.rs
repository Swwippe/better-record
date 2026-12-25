//! Playing on the default sound output.

use br_core::MonotonicClock;
use br_platform::SystemClock;
use windows::Win32::Media::Audio::{IAudioClient, IAudioClock, IAudioRenderClient, eRender};

use super::{Com, default_device, device_id, enumerator, open_client, win32};
use crate::{AudioError, SAMPLE_RATE};

const BUFFER_MS: i64 = 200;

/// Opens the speakers, from the thread it is made on.
pub(crate) struct Speakers {
    _com: Com,
}

/// The speakers, playing.
pub(crate) struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    id: String,
    /// What has left the device, and when.
    clock: IAudioClock,
    /// Units of `clock` per second.
    frequency: f64,
    /// Samples per channel written.
    written: u64,
}

impl Speakers {
    pub(crate) fn new() -> Self {
        Self { _com: Com::new() }
    }

    #[expect(clippy::unused_self, reason = "COM must be there")]
    pub(crate) fn open(&self) -> Result<Output, AudioError> {
        let device = default_device(&enumerator()?, eRender)?.ok_or(AudioError::NoDevice("sound output"))?;
        let client = open_client(&device, 2, 0, BUFFER_MS)?;
        // SAFETY: the client is initialized for playback.
        let render = unsafe { client.GetService() }.map_err(win32("IAudioRenderClient"))?;
        // SAFETY: an initialized client.
        let clock: IAudioClock = unsafe { client.GetService() }.map_err(win32("IAudioClock"))?;
        // SAFETY: plain getter.
        let frequency = unsafe { clock.GetFrequency() }.map_err(win32("IAudioClock::GetFrequency"))?;
        // SAFETY: initialized and not started.
        unsafe { client.Start() }.map_err(win32("IAudioClient::Start"))?;
        Ok(Output {
            client,
            render,
            id: device_id(&device)?,
            clock,
            frequency: frequency.max(1) as f64,
            written: 0,
        })
    }
}

impl Output {
    pub(crate) fn is_default(&self) -> bool {
        enumerator()
            .and_then(|e| default_device(&e, eRender))
            .and_then(|d| d.map(|d| device_id(&d)).transpose())
            .is_ok_and(|id| id.as_ref() == Some(&self.id))
    }

    /// Samples written and not played yet.
    pub(crate) fn queued(&self) -> Result<u32, AudioError> {
        // SAFETY: an initialized client.
        unsafe { self.client.GetCurrentPadding() }.map_err(win32("GetCurrentPadding"))
    }

    /// Seconds until a sample written now is heard, once the device plays.
    pub(crate) fn ahead(&self) -> Result<Option<f64>, AudioError> {
        let (mut position, mut time) = (0, 0);
        // SAFETY: valid out-pointers.
        unsafe { self.clock.GetPosition(&mut position, Some(&mut time)) }.map_err(win32("IAudioClock::GetPosition"))?;
        if position == 0 {
            return Ok(None);
        }
        // `time` is in units of 100 ns, on the performance counter.
        let age = SystemClock.now().as_nanos() as f64 / 1e9 - time as f64 / 1e7;
        let ahead = self.written as f64 / f64::from(SAMPLE_RATE) - position as f64 / self.frequency - age;
        Ok(Some(ahead.clamp(0.0, 2.0)))
    }

    pub(crate) fn write(&mut self, samples: &[f32]) -> Result<(), AudioError> {
        let frames =
            u32::try_from(samples.len() / 2).map_err(|_| AudioError::Internal("too much sound at once".into()))?;
        // SAFETY: a started client; released below.
        let data = unsafe { self.render.GetBuffer(frames) }.map_err(win32("IAudioRenderClient::GetBuffer"))?;
        // SAFETY: the buffer holds `frames` stereo float samples.
        unsafe { std::ptr::copy_nonoverlapping(samples.as_ptr(), data.cast::<f32>(), samples.len()) };
        // SAFETY: gives back exactly what GetBuffer returned.
        unsafe { self.render.ReleaseBuffer(frames, 0) }.map_err(win32("IAudioRenderClient::ReleaseBuffer"))?;
        self.written += u64::from(frames);
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: stopping a client is always allowed.
        let _ = unsafe { self.client.Stop() };
    }
}
