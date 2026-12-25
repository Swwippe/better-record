//! Playing on the default sound output, which an audio queue follows by
//! itself when it changes.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use objc2_audio_toolbox::{
    AudioQueueAllocateBuffer, AudioQueueBufferRef, AudioQueueDispose, AudioQueueEnqueueBuffer, AudioQueueNewOutput,
    AudioQueueRef, AudioQueueStart,
};
use objc2_core_audio::{
    kAudioDevicePropertyLatency, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeOutput,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};

use super::{SYSTEM, address, check, has_output, number};
use crate::{AudioError, SAMPLE_RATE};

/// Bytes of a sample of both channels.
const FRAME: u32 = 8;
/// Pieces of 5 ms at most, enough of them for 200 ms.
const PIECE: u32 = SAMPLE_RATE / 200;
const PIECES: usize = 40;

/// Opens the speakers.
pub(crate) struct Speakers;

impl Speakers {
    pub(crate) fn new() -> Self {
        Self
    }

    #[expect(clippy::unused_self, reason = "the same call for every system")]
    pub(crate) fn open(&self) -> Result<Output, AudioError> {
        Output::open()
    }
}

/// What the queue's thread says.
struct Played {
    /// Samples per channel in the queue.
    queued: AtomicU32,
    free: Sender<Piece>,
}

/// A buffer of the queue, which lives as long as it.
struct Piece(NonNull<objc2_audio_toolbox::AudioQueueBuffer>);

// SAFETY: plain memory, used by one side at a time.
unsafe impl Send for Piece {}

/// The speakers, playing.
pub(crate) struct Output {
    queue: AudioQueueRef,
    /// Freed after the queue.
    played: *mut Played,
    free: Receiver<Piece>,
    /// Seconds from the queue to the ear.
    latency: f64,
}

/// Called by the queue when it has finished with a piece.
///
/// # Safety
///
/// `played` must be the [`Played`] of the queue, and `buffer` one of its pieces.
unsafe extern "C-unwind" fn on_played(played: *mut c_void, _queue: AudioQueueRef, buffer: AudioQueueBufferRef) {
    // SAFETY: it lives until the queue is disposed of.
    let Some(played) = (unsafe { played.cast::<Played>().as_ref() }) else {
        return;
    };
    let Some(piece) = NonNull::new(buffer) else { return };
    // SAFETY: a piece that the queue gives back.
    let bytes = unsafe { piece.as_ref() }.mAudioDataByteSize;
    played.queued.fetch_sub(bytes / FRAME, Ordering::AcqRel);
    let _ = played.free.send(Piece(piece));
}

impl Output {
    fn open() -> Result<Self, AudioError> {
        if !has_output() {
            return Err(AudioError::NoDevice("sound output"));
        }
        let mut format = AudioStreamBasicDescription {
            mSampleRate: f64::from(SAMPLE_RATE),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: FRAME,
            mFramesPerPacket: 1,
            mBytesPerFrame: FRAME,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let (sender, free) = channel();
        let played = Box::into_raw(Box::new(Played {
            queued: AtomicU32::new(0),
            free: sender.clone(),
        }));
        let mut queue: AudioQueueRef = std::ptr::null_mut();
        // SAFETY: a valid format and place for the queue; `played` is freed
        // after the queue.
        let status = unsafe {
            AudioQueueNewOutput(
                NonNull::from(&mut format),
                Some(on_played),
                played.cast(),
                None,
                None,
                0,
                NonNull::from(&mut queue),
            )
        };
        // From here on, dropping it frees both.
        let this = Self {
            queue,
            played,
            free,
            latency: device_latency(),
        };
        check("AudioQueueNewOutput", status)?;
        for _ in 0..PIECES {
            let mut buffer: AudioQueueBufferRef = std::ptr::null_mut();
            // SAFETY: a valid queue, and a place for the buffer.
            check("AudioQueueAllocateBuffer", unsafe {
                AudioQueueAllocateBuffer(queue, PIECE * FRAME, NonNull::from(&mut buffer))
            })?;
            if let Some(buffer) = NonNull::new(buffer) {
                let _ = sender.send(Piece(buffer));
            }
        }
        // SAFETY: a valid queue; it plays what comes as soon as it comes.
        check("AudioQueueStart", unsafe { AudioQueueStart(queue, std::ptr::null()) })?;
        Ok(this)
    }

    /// The queue goes to the new default output by itself.
    #[expect(clippy::unused_self, reason = "the same call for every system")]
    pub(crate) fn is_default(&self) -> bool {
        true
    }

    /// Samples written and not played yet.
    pub(crate) fn queued(&mut self) -> Result<u32, AudioError> {
        // SAFETY: it lives as long as this.
        let played = unsafe { &*self.played };
        Ok(played.queued.load(Ordering::Acquire))
    }

    /// Seconds until a sample written now is heard, once the device plays.
    pub(crate) fn ahead(&mut self) -> Result<Option<f64>, AudioError> {
        Ok(Some(f64::from(self.queued()?) / f64::from(SAMPLE_RATE) + self.latency))
    }

    pub(crate) fn write(&mut self, samples: &[f32]) -> Result<(), AudioError> {
        for samples in samples.chunks(PIECE as usize * 2) {
            // More than the queue holds: the rest is written later.
            let Ok(Piece(mut buffer)) = self.free.try_recv() else {
                break;
            };
            // SAFETY: a free piece, that nobody else uses.
            let piece = unsafe { buffer.as_mut() };
            // SAFETY: the piece holds `PIECE` samples of both channels.
            unsafe {
                std::ptr::copy_nonoverlapping(samples.as_ptr(), piece.mAudioData.cast().as_ptr(), samples.len());
            }
            let count = u32::try_from(samples.len() / 2).unwrap_or(0);
            piece.mAudioDataByteSize = count * FRAME;
            // SAFETY: it lives as long as this.
            let played = unsafe { &*self.played };
            played.queued.fetch_add(count, Ordering::AcqRel);
            // SAFETY: a valid queue, and one of its pieces, filled.
            let status = unsafe { AudioQueueEnqueueBuffer(self.queue, buffer.as_ptr(), 0, std::ptr::null()) };
            check("AudioQueueEnqueueBuffer", status)?;
        }
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.queue.is_null() {
            // SAFETY: a valid queue, not used again; its pieces go with it, and
            // `on_played` is not called after this returns.
            let _ = unsafe { AudioQueueDispose(self.queue, true) };
        }
        // SAFETY: made by `Box::into_raw`, and nobody uses it any more.
        drop(unsafe { Box::from_raw(self.played) });
    }
}

/// What the device says of itself, in seconds.
fn device_latency() -> f64 {
    number(
        SYSTEM,
        address(
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        ),
    )
    .and_then(|device| {
        number(
            device,
            address(kAudioDevicePropertyLatency, kAudioObjectPropertyScopeOutput),
        )
    })
    .map_or(0.0, |frames| (f64::from(frames) / f64::from(SAMPLE_RATE)).min(1.0))
}
