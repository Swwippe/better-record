//! Recording devices through WASAPI. A device has room for a second of sound.

use br_core::MonoTime;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient,
    IAudioClient, IMMDeviceEnumerator, eCapture, eRender,
};

use super::{Com, default_device, device_by_id, device_id, enumerator, open_client, win32};
use crate::AudioError;
use crate::recorder::{Devices, Input, Packets};

const BUFFER_MS: i64 = 1000;

pub(crate) struct Wasapi {
    enumerator: IMMDeviceEnumerator,
    /// Dropped last.
    _com: Com,
}

impl Devices for Wasapi {
    type Device = Device;

    fn new() -> Result<Self, AudioError> {
        let com = Com::new();
        Ok(Self {
            enumerator: enumerator()?,
            _com: com,
        })
    }

    fn open(&self, input: &Input) -> Result<Device, AudioError> {
        Device::open(&self.enumerator, input)
    }

    fn is_right(&self, input: &Input, device: &Device) -> bool {
        let flow = match input {
            Input::System => eRender,
            Input::Microphone(None) => eCapture,
            Input::Microphone(Some(_)) => return true,
        };
        let now = default_device(&self.enumerator, flow)
            .ok()
            .flatten()
            .and_then(|d| device_id(&d).ok());
        now.is_none_or(|id| id == device.id)
    }
}

pub(crate) struct Device {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

impl Device {
    fn open(enumerator: &IMMDeviceEnumerator, input: &Input) -> Result<Self, AudioError> {
        let (device, flags) = match input {
            Input::System => (
                default_device(enumerator, eRender)?.ok_or(AudioError::NoDevice("sound output"))?,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
            ),
            Input::Microphone(None) => (
                default_device(enumerator, eCapture)?.ok_or(AudioError::NoDevice("microphone"))?,
                0,
            ),
            Input::Microphone(Some(id)) => (device_by_id(enumerator, id)?, 0),
        };
        let client = open_client(&device, input.channels(), flags, BUFFER_MS)?;
        // SAFETY: the client is initialized for capture.
        let capture = unsafe { client.GetService() }.map_err(win32("IAudioCaptureClient"))?;
        // SAFETY: initialized and not started.
        unsafe { client.Start() }.map_err(win32("IAudioClient::Start"))?;
        Ok(Self {
            client,
            capture,
            id: device_id(&device)?,
        })
    }
}

impl Packets for Device {
    fn packet(&mut self, channels: usize, out: &mut Vec<f32>) -> Result<Option<Option<MonoTime>>, AudioError> {
        // SAFETY: a started capture client.
        if unsafe { self.capture.GetNextPacketSize() }.map_err(win32("GetNextPacketSize"))? == 0 {
            return Ok(None);
        }
        let (mut data, mut frames, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
        // SAFETY: valid out-pointers; released below.
        unsafe {
            self.capture
                .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut time))
        }
        .map_err(win32("IAudioCaptureClient::GetBuffer"))?;
        let count = frames as usize * channels;
        let flag = |f: i32| flags & f.cast_unsigned() != 0;
        out.clear();
        if data.is_null() || count == 0 || flag(AUDCLNT_BUFFERFLAGS_SILENT.0) {
            out.resize(count, 0.0);
        } else {
            // SAFETY: the packet holds `frames` frames of `channels` floats,
            // valid until it is released.
            out.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast::<f32>(), count) });
        }
        // SAFETY: gives back exactly what GetBuffer returned.
        unsafe { self.capture.ReleaseBuffer(frames) }.map_err(win32("IAudioCaptureClient::ReleaseBuffer"))?;
        // In units of 100 ns, on the performance counter like `SystemClock`.
        let known = time != 0 && !flag(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0);
        Ok(Some(known.then(|| MonoTime::from_nanos(time * 100))))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: stopping a client is always allowed.
        let _ = unsafe { self.client.Stop() };
    }
}
