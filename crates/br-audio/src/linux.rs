//! Recording devices through the PulseAudio protocol, which PipeWire speaks
//! too. The server converts between the device's format and ours.

pub(crate) mod output;

use std::ffi::{CStr, CString};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use br_core::{MonoTime, MonotonicClock};
use br_platform::SystemClock;
use pollster::block_on;
use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{
    ChannelMap, ChannelVolume, DEFAULT_SINK, DEFAULT_SOURCE, RecordStreamParams, SampleFormat, SampleSpec,
};
use pulseaudio::{Client, RecordStream};

use crate::recorder::{Devices, Input, Packets};
use crate::{AudioError, Microphone, SAMPLE_RATE};

/// How the app is named in the volume settings.
const NAME: &CStr = c"Better Record";
/// Sound comes in pieces this long.
const PIECES_PER_SECOND: u32 = 100;
const RATE: f64 = SAMPLE_RATE as f64;
/// The server went quiet for longer than this: a new flow of sound begins.
const PAUSE: f64 = 0.2;
/// How long an early packet counts for the time of the others.
const MEMORY: f64 = 1.0;

fn text(name: &CStr) -> String {
    name.to_string_lossy().into_owned()
}

/// The microphones plugged in, the default one first.
pub fn microphones() -> Result<Vec<Microphone>, AudioError> {
    let client = Client::from_env(NAME)?;
    let default = block_on(client.server_info())?.default_source_name;
    let mut list: Vec<_> = block_on(client.list_sources())?
        .into_iter()
        // What the computer plays can be recorded as well: not a microphone.
        .filter(|s| s.monitor_of_sink_index.is_none())
        .map(|s| Microphone {
            id: text(&s.name),
            name: text(s.description.as_ref().unwrap_or(&s.name)),
            default: default.as_ref() == Some(&s.name),
        })
        .collect();
    list.sort_by_key(|m| !m.default);
    Ok(list)
}

/// Whether there is something to record the computer's sound from.
pub fn has_output() -> bool {
    Client::from_env(NAME).is_ok_and(|client| output_monitor(&client).is_ok())
}

/// The source that gives what the default output plays.
fn output_monitor(client: &Client) -> Result<CString, AudioError> {
    block_on(client.sink_info_by_name(DEFAULT_SINK.to_owned()))
        .ok()
        .and_then(|sink| sink.monitor_source_name)
        .ok_or(AudioError::NoDevice("sound output"))
}

/// The source that `input` stands for now.
fn source_name(client: &Client, input: &Input) -> Result<CString, AudioError> {
    match input {
        Input::System => output_monitor(client),
        Input::Microphone(None) => {
            let source = block_on(client.source_info_by_name(DEFAULT_SOURCE.to_owned()))
                .map_err(|_| AudioError::NoDevice("microphone"))?;
            // Without a microphone, the default is what the computer plays.
            if source.monitor_of_sink_index.is_some() {
                return Err(AudioError::NoDevice("microphone"));
            }
            Ok(source.name)
        }
        Input::Microphone(Some(id)) => CString::new(id.as_str())
            .ok()
            .and_then(|name| block_on(client.source_info_by_name(name)).ok())
            .map(|s| s.name)
            .ok_or(AudioError::NoDevice("such microphone")),
    }
}

pub(crate) struct Pulse;

impl Devices for Pulse {
    type Device = Device;

    fn new() -> Result<Self, AudioError> {
        Ok(Self)
    }

    fn open(&self, input: &Input) -> Result<Device, AudioError> {
        // A connection of its own: the server may have been restarted.
        let client = Client::from_env(NAME)?;
        let source = source_name(&client, input)?;
        let channels = input.channels();
        let frame = u32::from(channels) * 4;
        let count = u8::try_from(channels).unwrap_or(1);
        let params = RecordStreamParams {
            sample_spec: SampleSpec {
                format: SampleFormat::Float32Le,
                channels: count,
                sample_rate: SAMPLE_RATE,
            },
            channel_map: if channels == 2 {
                ChannelMap::stereo()
            } else {
                ChannelMap::mono()
            },
            source_name: Some(source.clone()),
            buffer_attr: BufferAttr {
                fragment_size: SAMPLE_RATE / PIECES_PER_SECOND * frame,
                ..BufferAttr::default()
            },
            flags: StreamFlags {
                adjust_latency: true,
                ..StreamFlags::default()
            },
            cvolume: Some(ChannelVolume::norm(count)),
            ..RecordStreamParams::default()
        };
        let (sender, packets) = channel();
        let stream = block_on(client.create_record_stream(params, move |bytes: &[u8]| {
            // The device is closed: the server stops soon.
            let _ = sender.send((SystemClock.now(), bytes.to_vec()));
        }))?;
        let latency = block_on(stream.timing_info()).map_or(0, |t| t.source_usec);
        Ok(Device {
            client,
            stream,
            source,
            packets,
            flow: Flow::new(latency as f64 / 1e6),
        })
    }

    fn is_right(&self, input: &Input, device: &Device) -> bool {
        source_name(&device.client, input).is_ok_and(|now| now == device.source)
    }
}

pub(crate) struct Device {
    client: Client,
    stream: RecordStream,
    source: CString,
    packets: Receiver<(MonoTime, Vec<u8>)>,
    flow: Flow,
}

impl Packets for Device {
    fn packet(&mut self, channels: usize, out: &mut Vec<f32>) -> Result<Option<Option<MonoTime>>, AudioError> {
        let (arrival, bytes) = match self.packets.try_recv() {
            Ok(p) => p,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => return Err(AudioError::NoDevice("sound server any more")),
        };
        out.clear();
        out.extend(
            bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        );
        let start = self
            .flow
            .place(arrival.as_nanos() as f64 / 1e9, out.len() / channels.max(1));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a time since the computer started"
        )]
        let time = MonoTime::from_nanos((start.max(0.0) * 1e9) as u64);
        Ok(Some(Some(time)))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // The server may already be gone.
        let _ = block_on(self.stream.clone().delete());
    }
}

/// When the sound of each packet was made. The protocol only tells when it
/// arrives, which is late by a varying time, and never early: over a second,
/// the least late packet gives the time of all.
struct Flow {
    latency: f64,
    /// Samples since the flow began.
    samples: f64,
    /// Arrival of the last packet.
    last: f64,
    /// The earliest start of the flow that packets tell, in this period of
    /// [`MEMORY`] and the one before, and when this one ends.
    earliest: f64,
    before: f64,
    until: f64,
}

impl Flow {
    fn new(latency: f64) -> Self {
        Self {
            latency,
            samples: 0.0,
            last: f64::NEG_INFINITY,
            earliest: f64::INFINITY,
            before: f64::INFINITY,
            until: 0.0,
        }
    }

    /// The time, in seconds, of the first of `samples` that arrived together.
    fn place(&mut self, arrival: f64, samples: usize) -> f64 {
        let length = samples as f64 / RATE;
        if arrival - self.last > PAUSE + length {
            (self.samples, self.earliest, self.before) = (0.0, f64::INFINITY, f64::INFINITY);
            self.until = arrival + MEMORY;
        } else if arrival >= self.until {
            (self.before, self.earliest) = (self.earliest, f64::INFINITY);
            self.until = arrival + MEMORY;
        }
        self.last = arrival;
        let offset = self.samples / RATE;
        self.samples += samples as f64;
        self.earliest = self.earliest.min(arrival - length - offset);
        self.earliest.min(self.before) + offset - self.latency
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_packets_do_not_move_the_sound() {
        let mut flow = Flow::new(0.005);
        // Packets of 10 ms, up to 40 ms late, the third one on time.
        let late = [0.012, 0.03, 0.0, 0.04, 0.001, 0.02];
        for n in 0..500u16 {
            let made = 100.0 + f64::from(n) * 0.01;
            let at = flow.place(made + 0.01 + late[usize::from(n) % late.len()], 480);
            if n > 2 {
                assert!((at - (made - 0.005)).abs() < 1e-6, "{n}: {}", at - made);
            }
        }
    }

    #[test]
    fn a_pause_starts_again() {
        let mut flow = Flow::new(0.0);
        assert!((flow.place(10.01, 480) - 10.0).abs() < 1e-9);
        assert!((flow.place(10.02, 480) - 10.01).abs() < 1e-9);
        assert!((flow.place(20.01, 480) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn a_slow_device_is_followed() {
        // 100 parts in a million: 6 ms per minute.
        let mut flow = Flow::new(0.0);
        let mut arrival = 0.0;
        for _ in 0..12_000 {
            arrival += 0.01 * 1.0001;
            let at = flow.place(arrival, 480);
            assert!((arrival - 0.01 - at).abs() < 0.001);
        }
    }
}
