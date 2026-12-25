//! `input.bin`: the append-only log of pointer and shortcut events of a segment.
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! header, 64 bytes
//!   0  magic          [u8; 8]  "BRINPUT\0"
//!   8  version        u16      1
//!  10  record_size    u16      32
//!  12  header_size    u16      64
//!  14  flags          u16      0
//!  16  clock          u8       ClockKind of the recording machine
//!  17  reserved       [u8; 7]
//!  24  origin_mono_ns u64      MonoTime of the segment origin (t = 0)
//!  32  reserved       [u8; 32]
//! records, 32 bytes each
//!   0  t_ns           i64      MediaTime, never negative, non-decreasing
//!   8  kind           u8       InputKind
//!   9  buttons        u8       Buttons held after the event
//!  10  modifiers      u16      Modifiers held after the event
//!  12  cursor_id      u16      key into cursors/index.json
//!  14  reserved       u16
//!  16  x              f32      physical px, virtual desktop
//!  20  y              f32
//!  24  data           i32      button / wheel delta / HID key usage
//!  28  reserved       u32
//! ```
//!
//! A crash can leave a partial record at the end of the file. Readers drop it
//! and report how many bytes were ignored.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use br_core::{MediaTime, MonoTime};

pub const MAGIC: [u8; 8] = *b"BRINPUT\0";
pub const VERSION: u16 = 1;
pub const HEADER_SIZE: usize = 64;
pub const RECORD_SIZE: usize = 32;

/// Clock the timestamps were taken on. Informational: times in the log are
/// already relative to the segment origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ClockKind {
    QueryPerformanceCounter = 1,
    UptimeRaw = 2,
    Monotonic = 3,
}

impl ClockKind {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::QueryPerformanceCounter),
            2 => Some(Self::UptimeRaw),
            3 => Some(Self::Monotonic),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub clock: ClockKind,
    pub origin: MonoTime,
}

impl Header {
    fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        b[0..8].copy_from_slice(&MAGIC);
        b[8..10].copy_from_slice(&VERSION.to_le_bytes());
        b[10..12].copy_from_slice(&(RECORD_SIZE as u16).to_le_bytes());
        b[12..14].copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
        b[16] = self.clock as u8;
        b[24..32].copy_from_slice(&self.origin.as_nanos().to_le_bytes());
        b
    }

    fn decode(b: &[u8; HEADER_SIZE]) -> Result<Self, InputLogError> {
        if b[0..8] != MAGIC {
            return Err(InputLogError::BadMagic);
        }
        let version = u16::from_le_bytes([b[8], b[9]]);
        if version != VERSION {
            return Err(InputLogError::UnsupportedVersion(version));
        }
        let record_size = u16::from_le_bytes([b[10], b[11]]);
        let header_size = u16::from_le_bytes([b[12], b[13]]);
        if usize::from(record_size) != RECORD_SIZE || usize::from(header_size) != HEADER_SIZE {
            return Err(InputLogError::BadLayout {
                record_size,
                header_size,
            });
        }
        let clock = ClockKind::from_u8(b[16]).ok_or(InputLogError::BadClock(b[16]))?;
        let origin = MonoTime::from_nanos(u64::from_le_bytes(le8(&b[24..32])));
        Ok(Self { clock, origin })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InputKind {
    Move = 1,
    /// `data` is a [`MouseButton`].
    Press = 2,
    /// `data` is a [`MouseButton`].
    Release = 3,
    /// `data` is the delta; 120 is one wheel notch, positive away from the user.
    Wheel = 4,
    /// `data` is the delta; positive to the right.
    HorizontalWheel = 5,
    /// A key pressed with at least one modifier, or a special key (Enter,
    /// Escape, F-keys...). `data` is the USB HID usage (page 0x07). Plain
    /// text typing is never recorded.
    Shortcut = 6,
    /// The cursor shape changed to `cursor_id`.
    CursorShape = 7,
    /// The text caret moved while typing: its centre is `x`, `y`. Sampled a
    /// few times a second; says nothing of what was typed.
    Caret = 8,
}

impl InputKind {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::Move,
            2 => Self::Press,
            3 => Self::Release,
            4 => Self::Wheel,
            5 => Self::HorizontalWheel,
            6 => Self::Shortcut,
            7 => Self::CursorShape,
            8 => Self::Caret,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum MouseButton {
    Left = 0,
    Right = 1,
    Middle = 2,
    Back = 3,
    Forward = 4,
}

/// Bit `n` set when [`MouseButton`] `n` is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Buttons(pub u8);

impl Buttons {
    pub const fn is_held(self, b: MouseButton) -> bool {
        self.0 & (1 << b as u8) != 0
    }
}

/// Modifier keys held, left and right sides distinguished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers(pub u16);

impl Modifiers {
    pub const LEFT_CTRL: u16 = 1 << 0;
    pub const LEFT_SHIFT: u16 = 1 << 1;
    pub const LEFT_ALT: u16 = 1 << 2;
    pub const LEFT_META: u16 = 1 << 3;
    pub const RIGHT_CTRL: u16 = 1 << 4;
    pub const RIGHT_SHIFT: u16 = 1 << 5;
    pub const RIGHT_ALT: u16 = 1 << 6;
    pub const RIGHT_META: u16 = 1 << 7;
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputEvent {
    pub time: MediaTime,
    pub kind: InputKind,
    pub buttons: Buttons,
    pub modifiers: Modifiers,
    pub cursor_id: u16,
    pub x: f32,
    pub y: f32,
    pub data: i32,
}

impl InputEvent {
    fn encode(&self) -> [u8; RECORD_SIZE] {
        let mut b = [0u8; RECORD_SIZE];
        b[0..8].copy_from_slice(&self.time.as_nanos().to_le_bytes());
        b[8] = self.kind as u8;
        b[9] = self.buttons.0;
        b[10..12].copy_from_slice(&self.modifiers.0.to_le_bytes());
        b[12..14].copy_from_slice(&self.cursor_id.to_le_bytes());
        b[16..20].copy_from_slice(&self.x.to_le_bytes());
        b[20..24].copy_from_slice(&self.y.to_le_bytes());
        b[24..28].copy_from_slice(&self.data.to_le_bytes());
        b
    }

    fn decode(b: &[u8], index: u64) -> Result<Self, InputLogError> {
        let bad = |reason| InputLogError::BadRecord { index, reason };
        let kind = InputKind::from_u8(b[8]).ok_or_else(|| bad("unknown kind"))?;
        let x = f32::from_le_bytes(le4(&b[16..20]));
        let y = f32::from_le_bytes(le4(&b[20..24]));
        if !x.is_finite() || !y.is_finite() {
            return Err(bad("non-finite position"));
        }
        Ok(Self {
            time: MediaTime::from_nanos(i64::from_le_bytes(le8(&b[0..8]))),
            kind,
            buttons: Buttons(b[9]),
            modifiers: Modifiers(u16::from_le_bytes([b[10], b[11]])),
            cursor_id: u16::from_le_bytes([b[12], b[13]]),
            x,
            y,
            data: i32::from_le_bytes(le4(&b[24..28])),
        })
    }
}

fn le8(s: &[u8]) -> [u8; 8] {
    let mut a = [0u8; 8];
    a.copy_from_slice(s);
    a
}

fn le4(s: &[u8]) -> [u8; 4] {
    let mut a = [0u8; 4];
    a.copy_from_slice(s);
    a
}

/// What [`InputLogWriter::append`] did with an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appended {
    Written,
    /// The event precedes the segment origin (it was in flight when the start
    /// gate opened) and is not part of the recording.
    SkippedBeforeOrigin,
}

/// Streams events to `input.bin`. Call [`flush`](Self::flush) periodically:
/// whatever reached the OS survives a crash of the process.
#[derive(Debug)]
pub struct InputLogWriter<W: Write> {
    out: W,
    last_time: MediaTime,
    written: u64,
    skipped: u64,
}

impl InputLogWriter<BufWriter<File>> {
    /// Creates the file. Fails if it already exists: a log is never overwritten.
    pub fn create(path: &Path, header: Header) -> Result<Self, InputLogError> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        Self::new(BufWriter::new(file), header)
    }

    /// Flushes and asks the OS to persist the data to disk.
    pub fn sync(&mut self) -> Result<(), InputLogError> {
        self.out.flush()?;
        self.out.get_ref().sync_data()?;
        Ok(())
    }
}

impl<W: Write> InputLogWriter<W> {
    pub fn new(mut out: W, header: Header) -> Result<Self, InputLogError> {
        out.write_all(&header.encode())?;
        Ok(Self {
            out,
            last_time: MediaTime::ZERO,
            written: 0,
            skipped: 0,
        })
    }

    /// Appends one event. Events before the origin are skipped; events must
    /// otherwise arrive in non-decreasing time order.
    pub fn append(&mut self, event: &InputEvent) -> Result<Appended, InputLogError> {
        if event.time.is_negative() {
            self.skipped += 1;
            return Ok(Appended::SkippedBeforeOrigin);
        }
        if event.time < self.last_time {
            return Err(InputLogError::OutOfOrder {
                previous: self.last_time,
                next: event.time,
            });
        }
        if !event.x.is_finite() || !event.y.is_finite() {
            return Err(InputLogError::BadRecord {
                index: self.written,
                reason: "non-finite position",
            });
        }
        self.out.write_all(&event.encode())?;
        self.last_time = event.time;
        self.written += 1;
        Ok(Appended::Written)
    }

    pub fn flush(&mut self) -> Result<(), InputLogError> {
        self.out.flush()?;
        Ok(())
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn skipped_before_origin(&self) -> u64 {
        self.skipped
    }

    pub fn into_inner(mut self) -> Result<W, InputLogError> {
        self.out.flush()?;
        Ok(self.out)
    }
}

/// A fully read log.
#[derive(Debug, Clone, PartialEq)]
pub struct InputLog {
    pub header: Header,
    pub events: Vec<InputEvent>,
    /// Bytes of a partial last record that were ignored (a crash during write).
    pub truncated_bytes: usize,
}

impl InputLog {
    pub fn open(path: &Path) -> Result<Self, InputLogError> {
        Self::read_from(File::open(path)?)
    }

    pub fn read_from(mut input: impl Read) -> Result<Self, InputLogError> {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes)?;
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, InputLogError> {
        let (head, body) = bytes
            .split_at_checked(HEADER_SIZE)
            .ok_or(InputLogError::TruncatedHeader)?;
        let mut header_bytes = [0u8; HEADER_SIZE];
        header_bytes.copy_from_slice(head);
        let header = Header::decode(&header_bytes)?;

        let records = body.chunks_exact(RECORD_SIZE);
        let truncated_bytes = records.remainder().len();
        let mut events = Vec::with_capacity(body.len() / RECORD_SIZE);
        let mut last = MediaTime::ZERO;
        for (index, chunk) in (0u64..).zip(records) {
            let event = InputEvent::decode(chunk, index)?;
            if event.time.is_negative() || event.time < last {
                return Err(InputLogError::BadRecord {
                    index,
                    reason: "time before origin or out of order",
                });
            }
            last = event.time;
            events.push(event);
        }
        Ok(Self {
            header,
            events,
            truncated_bytes,
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InputLogError {
    #[error("input log I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("input log is shorter than its header")]
    TruncatedHeader,
    #[error("not an input log (bad magic)")]
    BadMagic,
    #[error("input log version {0} is not supported")]
    UnsupportedVersion(u16),
    #[error("unexpected input log layout (record {record_size} B, header {header_size} B)")]
    BadLayout { record_size: u16, header_size: u16 },
    #[error("unknown clock kind {0}")]
    BadClock(u8),
    #[error("invalid input record #{index}: {reason}")]
    BadRecord { index: u64, reason: &'static str },
    #[error("input event at {next} precedes the previous one at {previous}")]
    OutOfOrder { previous: MediaTime, next: MediaTime },
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: Header = Header {
        clock: ClockKind::QueryPerformanceCounter,
        origin: MonoTime::from_nanos(8_412_930_012_400),
    };

    fn event(t: i64, kind: InputKind) -> InputEvent {
        InputEvent {
            time: MediaTime::from_nanos(t),
            kind,
            buttons: Buttons(0b1),
            modifiers: Modifiers(Modifiers::LEFT_CTRL | Modifiers::RIGHT_SHIFT),
            cursor_id: 3,
            x: -1280.5,
            y: 720.25,
            data: -120,
        }
    }

    fn write(events: &[InputEvent]) -> Vec<u8> {
        let mut w = InputLogWriter::new(Vec::new(), HEADER).unwrap();
        for e in events {
            w.append(e).unwrap();
        }
        w.into_inner().unwrap()
    }

    #[test]
    fn round_trip_preserves_every_field() {
        let events = [
            event(0, InputKind::Move),
            event(8_333_333, InputKind::Press),
            event(i64::MAX, InputKind::Wheel),
        ];
        let bytes = write(&events);
        assert_eq!(bytes.len(), HEADER_SIZE + 3 * RECORD_SIZE);
        let log = InputLog::parse(&bytes).unwrap();
        assert_eq!(log.header, HEADER);
        assert_eq!(log.events, events);
        assert_eq!(log.truncated_bytes, 0);
    }

    #[test]
    fn layout_is_little_endian_and_stable() {
        let bytes = write(&[event(0x0102_0304_0506_0708, InputKind::Shortcut)]);
        assert_eq!(&bytes[0..8], b"BRINPUT\0");
        assert_eq!(&bytes[8..10], &[1, 0]); // version
        assert_eq!(&bytes[10..12], &[32, 0]); // record size
        let r = &bytes[HEADER_SIZE..];
        assert_eq!(&r[0..8], &[8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(r[8], 6);
        assert_eq!(&r[24..28], &(-120i32).to_le_bytes());
        assert_eq!(&r[14..16], &[0, 0]);
        assert_eq!(&r[28..32], &[0, 0, 0, 0]);
    }

    #[test]
    fn events_before_origin_are_skipped_not_wrapped() {
        let mut w = InputLogWriter::new(Vec::new(), HEADER).unwrap();
        assert_eq!(
            w.append(&event(-1, InputKind::Move)).unwrap(),
            Appended::SkippedBeforeOrigin
        );
        assert_eq!(
            w.append(&event(i64::MIN, InputKind::Move)).unwrap(),
            Appended::SkippedBeforeOrigin
        );
        assert_eq!(w.append(&event(0, InputKind::Move)).unwrap(), Appended::Written);
        assert_eq!((w.written(), w.skipped_before_origin()), (1, 2));
        let log = InputLog::parse(&w.into_inner().unwrap()).unwrap();
        assert_eq!(log.events.len(), 1);
    }

    #[test]
    fn out_of_order_and_non_finite_are_rejected() {
        let mut w = InputLogWriter::new(Vec::new(), HEADER).unwrap();
        w.append(&event(100, InputKind::Move)).unwrap();
        w.append(&event(100, InputKind::Press)).unwrap(); // equal times are allowed
        assert!(matches!(
            w.append(&event(99, InputKind::Move)),
            Err(InputLogError::OutOfOrder { .. })
        ));
        let mut nan = event(200, InputKind::Move);
        nan.x = f32::NAN;
        assert!(matches!(w.append(&nan), Err(InputLogError::BadRecord { .. })));
        assert_eq!(w.written(), 2);
    }

    #[test]
    fn partial_last_record_is_ignored() {
        let full = write(&[event(1, InputKind::Move), event(2, InputKind::Move)]);
        for cut in 1..RECORD_SIZE {
            let log = InputLog::parse(&full[..full.len() - cut]).unwrap();
            assert_eq!(log.events.len(), 1, "cut {cut}");
            assert_eq!(log.truncated_bytes, RECORD_SIZE - cut);
        }
        // Header only: a crash right after creation.
        let log = InputLog::parse(&full[..HEADER_SIZE]).unwrap();
        assert!(log.events.is_empty());
        assert!(matches!(
            InputLog::parse(&full[..HEADER_SIZE - 1]),
            Err(InputLogError::TruncatedHeader)
        ));
    }

    #[test]
    fn corrupt_input_is_reported() {
        let good = write(&[event(5, InputKind::Move)]);

        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(matches!(InputLog::parse(&bad), Err(InputLogError::BadMagic)));

        let mut bad = good.clone();
        bad[8] = 2;
        assert!(matches!(
            InputLog::parse(&bad),
            Err(InputLogError::UnsupportedVersion(2))
        ));

        let mut bad = good.clone();
        bad[HEADER_SIZE + 8] = 99;
        assert!(matches!(
            InputLog::parse(&bad),
            Err(InputLogError::BadRecord { index: 0, .. })
        ));

        let mut bad = good;
        bad[HEADER_SIZE + 7] = 0x80; // negative time on disk
        assert!(matches!(InputLog::parse(&bad), Err(InputLogError::BadRecord { .. })));
    }
}
