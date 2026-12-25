//! Fragmented MP4 writer for one H.264 video track.
//!
//! ```text
//! ftyp moov                       written once, before the first fragment
//! moof mdat  moof mdat  ...       one fragment per GOP (keyframe to keyframe)
//! ```
//!
//! Each fragment is built in memory and handed to the sink in one write,
//! then flushed and synced. After a crash at most the last fragment is
//! incomplete, and [`crate::reader::recover`] drops it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use br_core::{MediaTime, PhysicalSize};

use crate::boxes::{u16_be, u32_be, u64_be, write_box, write_full_box};
use crate::h264::{self, nal};
use crate::timing::to_ticks;
use crate::{MuxError, Nclx};

/// Where fragments go. `sync` makes written data durable.
pub trait Sink: Write {
    fn sync(&mut self) -> io::Result<()>;
}

impl Sink for File {
    fn sync(&mut self) -> io::Result<()> {
        self.sync_data()
    }
}

impl Sink for Vec<u8> {
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoTrackConfig {
    /// `AVCDecoderConfigurationRecord` from the encoder. Its SPS gives the
    /// coded size written in the sample entry.
    pub avcc: Vec<u8>,
    /// Written as an `nclx` `colr` box in every case: encoders do not
    /// reliably signal colour in the bitstream.
    pub colour: Nclx,
    /// Duration given to the very last sample, which has no successor.
    pub nominal_fps: u32,
    /// Track time units per second; see [`crate::timing`] for the choice.
    pub timescale: u32,
}

impl VideoTrackConfig {
    /// A recorded track: BT.709 limited colour (what `br-codec` produces) and
    /// the 100 ns timescale of capture times.
    pub fn new(avcc: Vec<u8>, nominal_fps: u32) -> Self {
        Self {
            avcc,
            colour: Nclx::BT709_LIMITED,
            nominal_fps,
            timescale: crate::timing::CAPTURE_TIMESCALE,
        }
    }
}

/// One access unit, as produced by the encoder.
#[derive(Debug, Clone, Copy)]
pub struct VideoSample<'a> {
    pub pts: MediaTime,
    pub dts: MediaTime,
    pub keyframe: bool,
    /// Annex B. In-band SPS/PPS are checked against `avcC` and removed.
    pub annex_b: &'a [u8],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MuxStats {
    pub samples: u64,
    pub fragments: u32,
    pub bytes: u64,
    /// Samples whose distinct times rounded to the same tick and were moved
    /// one tick later to keep decode times strictly increasing.
    pub tick_adjustments: u64,
}

struct Pending {
    ticks: u64,
    keyframe: bool,
    /// Length-prefixed NAL units.
    data: Vec<u8>,
}

pub struct Mp4Writer<S: Sink> {
    sink: S,
    size: PhysicalSize,
    sets: ParameterSets,
    nominal_duration: u32,
    timescale: u32,
    pending: Vec<Pending>,
    sequence: u32,
    last_time: Option<MediaTime>,
    last_ticks: Option<u64>,
    last_duration: Option<u32>,
    stats: MuxStats,
}

impl<S: Sink> std::fmt::Debug for Mp4Writer<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mp4Writer")
            .field("size", &self.size)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Mp4Writer<File> {
    /// Creates the file (never overwrites one) and writes the init segment.
    pub fn create(path: &Path, track: &VideoTrackConfig) -> Result<Self, MuxError> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        Self::new(file, track)
    }
}

impl<S: Sink> Mp4Writer<S> {
    pub fn new(mut sink: S, track: &VideoTrackConfig) -> Result<Self, MuxError> {
        let (sets, size) = ParameterSets::of(&track.avcc)?;
        let mut init = Vec::with_capacity(1024);
        write_init(&mut init, track, size)?;
        sink.write_all(&init)?;
        sink.flush()?;
        sink.sync()?;
        if track.timescale == 0 {
            return Err(MuxError::InvalidTrack("timescale must not be zero"));
        }
        let nominal_duration = track.timescale / track.nominal_fps.clamp(1, track.timescale);
        Ok(Self {
            sink,
            size,
            sets,
            nominal_duration,
            timescale: track.timescale,
            pending: Vec::new(),
            sequence: 1,
            last_time: None,
            last_ticks: None,
            last_duration: None,
            stats: MuxStats {
                bytes: init.len() as u64,
                ..MuxStats::default()
            },
        })
    }

    /// Coded size written in the sample entry (from the SPS).
    pub fn size(&self) -> PhysicalSize {
        self.size
    }

    pub fn stats(&self) -> MuxStats {
        self.stats
    }

    /// Adds one access unit. A keyframe closes the current fragment and
    /// writes it out.
    pub fn write(&mut self, sample: &VideoSample<'_>) -> Result<(), MuxError> {
        if sample.pts != sample.dts {
            return Err(MuxError::PtsDtsMismatch {
                pts: sample.pts,
                dts: sample.dts,
            });
        }
        if self.last_time.is_none() && !sample.keyframe {
            return Err(MuxError::NotStartingWithKeyframe);
        }
        if self.last_time.is_some_and(|last| sample.pts <= last) {
            return Err(MuxError::OutOfOrder {
                previous: self.last_time.unwrap_or_default(),
                next: sample.pts,
            });
        }
        let mut ticks = to_ticks(sample.pts, self.timescale).ok_or(MuxError::NegativeTime(sample.pts))?;
        if let Some(last) = self.last_ticks
            && ticks <= last
        {
            // Two distinct times within one tick: keep decode order valid.
            ticks = last + 1;
            self.stats.tick_adjustments += 1;
        }
        let data = self.sets.length_prefixed(sample.annex_b)?;

        if sample.keyframe && !self.pending.is_empty() {
            self.write_fragment(Some(ticks))?;
        }
        self.pending.push(Pending {
            ticks,
            keyframe: sample.keyframe,
            data,
        });
        self.last_time = Some(sample.pts);
        self.last_ticks = Some(ticks);
        Ok(())
    }

    /// Writes the last fragment and makes the file durable.
    pub fn finish(self) -> Result<MuxStats, MuxError> {
        self.finish_into_sink().map(|(_, stats)| stats)
    }

    /// Like [`finish`](Self::finish), and hands the sink back (in-memory output).
    pub fn finish_into_sink(mut self) -> Result<(S, MuxStats), MuxError> {
        if !self.pending.is_empty() {
            self.write_fragment(None)?;
        }
        self.sink.flush()?;
        self.sink.sync()?;
        Ok((self.sink, self.stats))
    }

    /// `next_ticks` is the time of the sample that follows the fragment, if
    /// known; it gives the last sample its exact duration.
    fn write_fragment(&mut self, next_ticks: Option<u64>) -> Result<(), MuxError> {
        let samples = std::mem::take(&mut self.pending);
        let mut durations = Vec::with_capacity(samples.len());
        for (i, s) in samples.iter().enumerate() {
            let next = samples.get(i + 1).map(|n| n.ticks).or(next_ticks);
            let duration = match next {
                Some(n) => {
                    u32::try_from(n - s.ticks).map_err(|_| MuxError::InvalidTrack("sample longer than 13 hours"))?
                }
                // The very last sample: repeat the previous sample's duration.
                None => durations
                    .last()
                    .copied()
                    .or(self.last_duration)
                    .unwrap_or(self.nominal_duration),
            };
            durations.push(duration);
        }
        self.last_duration = durations.last().copied();

        let mut fragment = Vec::with_capacity(samples.iter().map(|s| s.data.len()).sum::<usize>() + 256);
        let data_offset_at = write_moof(&mut fragment, self.sequence, &samples, &durations)?;
        let moof_len = fragment.len();
        // Offset from the start of moof to the first sample byte (after the mdat header).
        let data_offset = u32::try_from(moof_len + 8).map_err(|_| MuxError::BoxTooLarge(*b"moof"))?;
        fragment[data_offset_at..data_offset_at + 4].copy_from_slice(&data_offset.to_be_bytes());
        write_box(&mut fragment, b"mdat", |out| {
            for s in &samples {
                out.extend_from_slice(&s.data);
            }
            Ok(())
        })?;

        self.sink.write_all(&fragment)?;
        self.sink.flush()?;
        self.sink.sync()?;
        self.sequence += 1;
        self.stats.samples += samples.len() as u64;
        self.stats.fragments += 1;
        self.stats.bytes += fragment.len() as u64;
        Ok(())
    }
}

/// The parameter sets of a track, which its `avcC` holds.
#[derive(Debug)]
pub(crate) struct ParameterSets {
    sps: Vec<u8>,
    pps: Vec<u8>,
}

impl ParameterSets {
    /// Those of an `avcC` record, and the coded size they give.
    pub(crate) fn of(avcc: &[u8]) -> Result<(Self, PhysicalSize), MuxError> {
        let (sps, pps) = parse_avcc(avcc)?;
        let info = h264::parse_sps(&sps)?;
        let size = PhysicalSize::new(info.width, info.height);
        if size.is_empty() || info.width % 2 != 0 || info.height % 2 != 0 {
            return Err(MuxError::InvalidTrack("coded size must be non-empty and even"));
        }
        Ok((Self { sps, pps }, size))
    }

    /// Annex B to 4-byte length-prefixed NAL units, without access unit
    /// delimiters and with parameter sets checked against `avcC` and dropped
    /// (the `avc1` sample entry carries them).
    pub(crate) fn length_prefixed(&self, annex_b: &[u8]) -> Result<Vec<u8>, MuxError> {
        let mut out = Vec::with_capacity(annex_b.len() + 16);
        for unit in h264::nal_units(annex_b) {
            match h264::nal_type(unit) {
                Some(nal::AUD) => {}
                Some(nal::SPS) if unit == self.sps.as_slice() => {}
                Some(nal::PPS) if unit == self.pps.as_slice() => {}
                Some(nal::SPS | nal::PPS) => return Err(MuxError::ParameterSetsChanged),
                _ => {
                    let len = u32::try_from(unit.len()).map_err(|_| MuxError::BoxTooLarge(*b"mdat"))?;
                    out.extend_from_slice(&len.to_be_bytes());
                    out.extend_from_slice(unit);
                }
            }
        }
        if out.is_empty() {
            return Err(MuxError::EmptySample);
        }
        Ok(out)
    }
}

/// Splits an `avcC` record into its (single) SPS and PPS.
fn parse_avcc(avcc: &[u8]) -> Result<(Vec<u8>, Vec<u8>), MuxError> {
    let bad = MuxError::InvalidTrack("malformed avcC");
    let mut c = crate::boxes::Cursor::new(avcc);
    if c.u8() != Some(1) {
        return Err(bad);
    }
    c.skip(3).ok_or(MuxError::InvalidTrack("malformed avcC"))?;
    if c.u8().map(|b| b & 3) != Some(3) {
        return Err(MuxError::InvalidTrack("avcC must use 4-byte NAL lengths"));
    }
    let take_one = |c: &mut crate::boxes::Cursor<'_>| -> Option<Vec<u8>> {
        let len = c.u16()? as usize;
        c.bytes(len).map(<[u8]>::to_vec)
    };
    if c.u8().map(|b| b & 0x1F) != Some(1) {
        return Err(MuxError::InvalidTrack("avcC must hold exactly one SPS"));
    }
    let sps = take_one(&mut c).ok_or(MuxError::InvalidTrack("malformed avcC"))?;
    if c.u8() != Some(1) {
        return Err(MuxError::InvalidTrack("avcC must hold exactly one PPS"));
    }
    let pps = take_one(&mut c).ok_or(bad)?;
    Ok((sps, pps))
}

fn write_init(out: &mut Vec<u8>, track: &VideoTrackConfig, size: PhysicalSize) -> Result<(), MuxError> {
    write_box(out, b"ftyp", |o| {
        o.extend_from_slice(b"iso6");
        u32_be(o, 0);
        for brand in [b"iso6", b"iso5", b"mp41", b"avc1", b"cmfc"] {
            o.extend_from_slice(brand);
        }
        Ok(())
    })?;
    write_moov(out, track, size, 0, &Tables::Fragments, None)
}

/// Where a file's samples are described.
pub(crate) enum Tables<'a> {
    /// In fragments: the index is empty.
    Fragments,
    /// In the index; writes the sample tables after `stsd`.
    Samples(&'a dyn Fn(&mut Vec<u8>) -> Result<(), MuxError>),
}

/// Another track (number 2), written by its owner.
pub(crate) struct SecondTrack<'a> {
    /// Milliseconds.
    pub(crate) duration: u32,
    pub(crate) write: &'a dyn Fn(&mut Vec<u8>) -> Result<(), MuxError>,
}

/// `duration` is in units of the track's timescale; 0 when unknown.
pub(crate) fn write_moov(
    out: &mut Vec<u8>,
    track: &VideoTrackConfig,
    size: PhysicalSize,
    duration: u64,
    tables: &Tables<'_>,
    second: Option<&SecondTrack<'_>>,
) -> Result<(), MuxError> {
    let too_long = |_| MuxError::InvalidTrack("the video is too long");
    let movie_duration =
        u32::try_from((duration * 1_000).div_ceil(u64::from(track.timescale.max(1)))).map_err(too_long)?;
    let media_duration = u32::try_from(duration).map_err(too_long)?;
    let (w, h) = (
        u16::try_from(size.width).map_err(|_| MuxError::InvalidTrack("width over 65535"))?,
        u16::try_from(size.height).map_err(|_| MuxError::InvalidTrack("height over 65535"))?,
    );
    write_box(out, b"moov", |o| {
        write_full_box(o, b"mvhd", 0, 0, |o| {
            u32_be(o, 0); // creation_time
            u32_be(o, 0); // modification_time
            u32_be(o, 1_000); // timescale
            u32_be(o, movie_duration.max(second.map_or(0, |s| s.duration)));
            u32_be(o, 0x0001_0000); // rate 1.0
            u16_be(o, 0x0100); // volume 1.0
            o.extend_from_slice(&[0; 10]);
            write_identity_matrix(o);
            o.extend_from_slice(&[0; 24]); // pre_defined
            u32_be(o, if second.is_some() { 3 } else { 2 }); // next_track_ID
            Ok(())
        })?;
        write_box(o, b"trak", |o| {
            write_full_box(o, b"tkhd", 0, 0x3, |o| {
                u32_be(o, 0);
                u32_be(o, 0);
                u32_be(o, 1); // track_ID
                u32_be(o, 0);
                u32_be(o, movie_duration);
                o.extend_from_slice(&[0; 8]);
                u16_be(o, 0); // layer
                u16_be(o, 0); // alternate_group
                u16_be(o, 0); // volume (video)
                u16_be(o, 0);
                write_identity_matrix(o);
                u32_be(o, u32::from(w) << 16); // width, 16.16
                u32_be(o, u32::from(h) << 16);
                Ok(())
            })?;
            write_box(o, b"mdia", |o| {
                write_full_box(o, b"mdhd", 0, 0, |o| {
                    u32_be(o, 0);
                    u32_be(o, 0);
                    u32_be(o, track.timescale);
                    u32_be(o, media_duration);
                    u16_be(o, 0x55C4); // language "und"
                    u16_be(o, 0);
                    Ok(())
                })?;
                write_full_box(o, b"hdlr", 0, 0, |o| {
                    u32_be(o, 0);
                    o.extend_from_slice(b"vide");
                    o.extend_from_slice(&[0; 12]);
                    o.extend_from_slice(b"Better Record video\0");
                    Ok(())
                })?;
                write_box(o, b"minf", |o| {
                    write_full_box(o, b"vmhd", 0, 1, |o| {
                        o.extend_from_slice(&[0; 8]);
                        Ok(())
                    })?;
                    write_box(o, b"dinf", |o| {
                        write_full_box(o, b"dref", 0, 0, |o| {
                            u32_be(o, 1);
                            write_full_box(o, b"url ", 0, 1, |_| Ok(()))
                        })
                    })?;
                    write_box(o, b"stbl", |o| {
                        write_full_box(o, b"stsd", 0, 0, |o| {
                            u32_be(o, 1);
                            write_avc1(o, track, w, h)
                        })?;
                        if let Tables::Samples(write) = tables {
                            return write(o);
                        }
                        // Empty: samples live in fragments.
                        for kind in [b"stts", b"stsc", b"stco"] {
                            write_full_box(o, kind, 0, 0, |o| {
                                u32_be(o, 0);
                                Ok(())
                            })?;
                        }
                        write_full_box(o, b"stsz", 0, 0, |o| {
                            u32_be(o, 0);
                            u32_be(o, 0);
                            Ok(())
                        })
                    })
                })
            })
        })?;
        if let Some(second) = second {
            (second.write)(o)?;
        }
        if matches!(tables, Tables::Samples(_)) {
            return Ok(());
        }
        write_box(o, b"mvex", |o| {
            write_full_box(o, b"trex", 0, 0, |o| {
                u32_be(o, 1); // track_ID
                u32_be(o, 1); // default_sample_description_index
                u32_be(o, 0);
                u32_be(o, 0);
                u32_be(o, 0);
                Ok(())
            })
        })
    })
}

fn write_avc1(o: &mut Vec<u8>, track: &VideoTrackConfig, w: u16, h: u16) -> Result<(), MuxError> {
    write_box(o, b"avc1", |o| {
        o.extend_from_slice(&[0; 6]);
        u16_be(o, 1); // data_reference_index
        o.extend_from_slice(&[0; 16]);
        u16_be(o, w);
        u16_be(o, h);
        u32_be(o, 0x0048_0000); // 72 dpi
        u32_be(o, 0x0048_0000);
        u32_be(o, 0);
        u16_be(o, 1); // frame_count
        let mut name = [0u8; 32];
        let label = b"Better Record H.264";
        name[0] = label.len() as u8;
        name[1..=label.len()].copy_from_slice(label);
        o.extend_from_slice(&name);
        u16_be(o, 0x0018); // depth
        u16_be(o, 0xFFFF); // pre_defined = -1
        write_box(o, b"avcC", |o| {
            o.extend_from_slice(&track.avcc);
            Ok(())
        })?;
        write_box(o, b"colr", |o| {
            o.extend_from_slice(b"nclx");
            u16_be(o, track.colour.primaries);
            u16_be(o, track.colour.transfer);
            u16_be(o, track.colour.matrix);
            o.push(if track.colour.full_range { 0x80 } else { 0 });
            Ok(())
        })?;
        write_box(o, b"pasp", |o| {
            u32_be(o, 1);
            u32_be(o, 1);
            Ok(())
        })
    })
}

pub(crate) fn write_identity_matrix(o: &mut Vec<u8>) {
    for v in [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000_u32] {
        u32_be(o, v);
    }
}

/// trun flags: data offset, then per sample duration, size and flags.
const TRUN_FLAGS: u32 = 0x000001 | 0x000100 | 0x000200 | 0x000400;
/// Sample depends on no other sample (IDR).
const SYNC_SAMPLE: u32 = 0x0200_0000;
/// Sample depends on others and is not a sync sample.
const NON_SYNC_SAMPLE: u32 = 0x0101_0000;

/// Writes `moof` and returns the buffer position of the trun data offset,
/// to be patched once the moof size is known.
fn write_moof(out: &mut Vec<u8>, sequence: u32, samples: &[Pending], durations: &[u32]) -> Result<usize, MuxError> {
    let mut data_offset_at = 0;
    write_box(out, b"moof", |o| {
        write_full_box(o, b"mfhd", 0, 0, |o| {
            u32_be(o, sequence);
            Ok(())
        })?;
        write_box(o, b"traf", |o| {
            // default-base-is-moof: data offsets are relative to this moof.
            write_full_box(o, b"tfhd", 0, 0x02_0000, |o| {
                u32_be(o, 1);
                Ok(())
            })?;
            write_full_box(o, b"tfdt", 1, 0, |o| {
                u64_be(o, samples.first().map_or(0, |s| s.ticks));
                Ok(())
            })?;
            write_full_box(o, b"trun", 0, TRUN_FLAGS, |o| {
                u32_be(
                    o,
                    u32::try_from(samples.len()).map_err(|_| MuxError::BoxTooLarge(*b"trun"))?,
                );
                data_offset_at = o.len();
                u32_be(o, 0);
                for (s, d) in samples.iter().zip(durations) {
                    u32_be(o, *d);
                    u32_be(
                        o,
                        u32::try_from(s.data.len()).map_err(|_| MuxError::BoxTooLarge(*b"trun"))?,
                    );
                    u32_be(o, if s.keyframe { SYNC_SAMPLE } else { NON_SYNC_SAMPLE });
                }
                Ok(())
            })
        })
    })?;
    Ok(data_offset_at)
}
