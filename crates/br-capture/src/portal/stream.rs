//! The pictures of a PipeWire stream, on their own thread.

use std::cell::RefCell;
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel};
use std::time::{Duration, Instant};

use br_core::{MonoTime, MonotonicClock, PhysicalRect, PhysicalSize};
use br_platform::{PlatformError, PointerNews, PointerShape, SystemClock};
use pipewire as pw;
use pw::buffer::Buffer;
use pw::loop_::Timeout;
use pw::properties::properties;
use pw::spa;
use pw::stream::{Stream, StreamFlags, StreamState};
use spa::buffer::meta::{MetaBitmap, MetaCursor, MetaHeader, MetaHeaderFlags, MetaVideoCrop};
use spa::buffer::{ChunkFlags, DataType};
use spa::param::ParamType;
use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use spa::param::video::{VideoFormat, VideoInfoRaw};
use spa::pod::serialize::PodSerializer;
use spa::pod::{ChoiceValue, Object, Pod, Property, Value};
use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle, SpaTypes};

use crate::cadence::FrameTiming;
use crate::linux::{Frame, Shared, lock};
use crate::{CaptureError, EndReason};

/// The longest wait before the thread looks whether it must stop.
const TURN: Duration = Duration::from_millis(50);
/// The same before the first frame: the recording has begun, and waits for it.
const EAGER_TURN: Duration = Duration::from_millis(4);
/// A picture says when it was made, on the clock of the recording. Older than
/// this, that is another clock.
const PLAUSIBLE_AGE: Duration = Duration::from_millis(500);
/// The widest pointer accepted. Desktops keep room for large ones (384 pixels in
/// GNOME), and send none when it is refused.
const MAX_POINTER: u32 = 1024;

pub(super) struct Task {
    pub(super) remote: OwnedFd,
    pub(super) node: u32,
    pub(super) interval: Duration,
    pub(super) shared: Arc<Shared>,
    pub(super) begun: Arc<AtomicBool>,
    pub(super) sender: SyncSender<Frame>,
    pub(super) news: Sender<PointerNews>,
    /// Told the size of the first picture, or why there is none.
    pub(super) ready: Option<SyncSender<Result<PhysicalSize, CaptureError>>>,
}

fn failed(operation: &'static str) -> impl FnOnce(pw::Error) -> CaptureError {
    move |e| {
        CaptureError::Platform(PlatformError::System {
            operation,
            detail: e.to_string(),
        })
    }
}

pub(super) fn run(mut task: Task) {
    let ready = task.ready.take();
    let shared = Arc::clone(&task.shared);
    if let Err(e) = receive(task, ready.clone()) {
        lock(&shared.end).get_or_insert(EndReason::SourceLost);
        match ready {
            // Full once the first picture came.
            Some(ready) => drop(ready.try_send(Err(e))),
            None => tracing::warn!("the screen stream ended: {e}"),
        }
    }
}

fn receive(task: Task, ready: Option<SyncSender<Result<PhysicalSize, CaptureError>>>) -> Result<(), CaptureError> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None).map_err(failed("starting PipeWire"))?;
    let context = pw::context::ContextRc::new(&main, None).map_err(failed("starting PipeWire"))?;
    let core = context
        .connect_fd_rc(task.remote, None)
        .map_err(failed("connecting to PipeWire"))?;
    let stream = pw::stream::StreamBox::new(
        &core,
        "better-record",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(failed("opening the screen stream"))?;

    let (recycle, recycled) = channel();
    let state = Rc::new(RefCell::new(Received {
        format: VideoInfoRaw::default(),
        latest: None,
        pointer: Pointer::default(),
        size: None,
        ready,
        news: task.news,
        recycle,
        recycled,
        lost: false,
    }));
    let _listener = stream
        .add_local_listener_with_user_data(Rc::clone(&state))
        .state_changed(|_, state, old, new| {
            tracing::debug!("screen stream: {old:?}, then {new:?}");
            let gone = matches!(new, StreamState::Error(_)) || (new == StreamState::Unconnected && old != new);
            state.borrow_mut().lost |= gone;
        })
        .param_changed(|stream, state, id, param| {
            if id == ParamType::Format.as_raw()
                && let Some(param) = param
                && let Err(e) = state.borrow_mut().negotiated(stream, param)
            {
                tracing::warn!("the format of the screen stream: {e}");
            }
        })
        .process(|stream, state| {
            let mut state = state.borrow_mut();
            while let Some(mut buffer) = stream.dequeue_buffer() {
                state.take(&mut buffer);
            }
        })
        .register()
        .map_err(failed("opening the screen stream"))?;

    let format = serialize(formats(task.interval))?;
    let mut params = [pod(&format)?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(task.node),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(failed("opening the screen stream"))?;

    let mut next = Instant::now();
    let mut begun_at = None;
    while !task.shared.stop.load(Ordering::Acquire) {
        if begun_at.is_none() && task.begun.load(Ordering::Acquire) {
            begun_at = Some(SystemClock.now());
        }
        let now = Instant::now();
        let mut wait = if begun_at.is_some() { TURN } else { EAGER_TURN };
        {
            let mut state = state.borrow_mut();
            if state.lost {
                return Err(CaptureError::SourceLost);
            }
            if let Some(begun_at) = begun_at
                && state.latest.is_some()
            {
                if now >= next {
                    next = (next + task.interval).max(now);
                    if let Some(mut frame) = state.latest.take() {
                        frame.timing.pts = frame.timing.pts.max(begun_at);
                        task.shared.send(&task.sender, frame);
                    }
                } else {
                    wait = wait.min(next - now);
                }
            }
        }
        // Rounded up to a millisecond: zero would only turn in circles.
        let wait = Duration::from_millis(u64::try_from(wait.as_millis()).unwrap_or(1).max(1));
        main.loop_().iterate(Timeout::Finite(wait));
    }
    Ok(())
}

/// What the callbacks of the stream fill.
struct Received {
    format: VideoInfoRaw,
    /// Waits for its turn. A newer one takes its place.
    latest: Option<Frame>,
    pointer: Pointer,
    size: Option<PhysicalSize>,
    ready: Option<SyncSender<Result<PhysicalSize, CaptureError>>>,
    news: Sender<PointerNews>,
    recycle: Sender<Vec<u8>>,
    recycled: Receiver<Vec<u8>>,
    lost: bool,
}

#[derive(Default)]
struct Pointer {
    at: Option<(i32, i32)>,
    shape: Option<PointerShape>,
    /// Over the picture.
    here: bool,
}

impl Received {
    fn negotiated(&mut self, stream: &Stream, param: &Pod) -> Result<(), CaptureError> {
        self.format
            .parse(param)
            .map_err(|_| CaptureError::Unsupported("the format of the screen stream"))?;
        tracing::info!(
            "screen stream: {:?}, {} x {}",
            self.format.format(),
            self.format.size().width,
            self.format.size().height
        );
        let params = [
            buffers(),
            meta(spa::sys::SPA_META_Header, fixed(size_of::<spa::sys::spa_meta_header>())),
            meta(
                spa::sys::SPA_META_VideoCrop,
                fixed(size_of::<spa::sys::spa_meta_region>()),
            ),
            meta(
                spa::sys::SPA_META_Cursor,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: pointer_bytes(64),
                        min: pointer_bytes(1),
                        max: pointer_bytes(MAX_POINTER),
                    },
                ))),
            ),
        ]
        .into_iter()
        .map(serialize)
        .collect::<Result<Vec<_>, _>>()?;
        let mut params = params.iter().map(|p| pod(p)).collect::<Result<Vec<_>, _>>()?;
        stream
            .update_params(&mut params)
            .map_err(failed("setting the screen stream up"))
    }

    fn take(&mut self, buffer: &mut Buffer<'_>) {
        let arrival = SystemClock.now();
        let header = buffer.find_meta::<MetaHeader>();
        let made = header
            .and_then(|h| u64::try_from(h.pts()).ok())
            .map(MonoTime::from_nanos);
        let pts = made
            .filter(|pts| *pts <= arrival && arrival.saturating_duration_since(*pts) < PLAUSIBLE_AGE)
            .unwrap_or(arrival);
        // The pointer moved over a picture that did not change.
        let pointer_only = header.is_some_and(|h| h.flags().contains(MetaHeaderFlags::CORRUPTED));
        if let Some(cursor) = buffer.find_meta::<MetaCursor>() {
            self.point(cursor, pts);
        }
        if pointer_only {
            return;
        }
        let whole = PhysicalRect::new(0, 0, self.format.size().width, self.format.size().height);
        // A window is sent in a corner of a larger picture.
        let crop = buffer
            .find_meta::<MetaVideoCrop>()
            .map(MetaVideoCrop::meta_region)
            .filter(|r| r.is_valid())
            .and_then(|r| {
                let (at, size) = (r.position(), r.size());
                PhysicalRect::new(at.x, at.y, size.width, size.height).intersection(whole)
            })
            .unwrap_or(whole);
        let mut pixels = self.recycled.try_recv().unwrap_or_default();
        if !copy(buffer, self.format.format(), crop, &mut pixels) {
            let _ = self.recycle.send(pixels);
            return;
        }
        let size = crop.size();
        if self.size.replace(size) != Some(size) {
            let _ = self.news.send(PointerNews::Resized { time: pts, size });
        }
        if let Some(ready) = self.ready.take() {
            let _ = ready.try_send(Ok(size));
        }
        self.latest = Some(Frame {
            timing: FrameTiming {
                pts,
                arrival,
                after_pool_starvation: false,
            },
            content_size: size,
            pixels,
            recycle: self.recycle.clone(),
        });
    }

    fn point(&mut self, cursor: &MetaCursor, time: MonoTime) {
        let p = &mut self.pointer;
        if !cursor.is_valid() {
            if std::mem::take(&mut p.here) {
                let _ = self.news.send(PointerNews::Hidden { time });
            }
            return;
        }
        let at = (cursor.position().x, cursor.position().y);
        if p.at.replace(at) != Some(at) {
            let _ = self.news.send(PointerNews::Moved { time, x: at.0, y: at.1 });
        }
        // Only sent when it changes.
        let shape = cursor.bitmap().map(|bitmap| shape_of(bitmap, cursor));
        let back = !std::mem::replace(&mut p.here, true);
        match shape {
            // An empty picture: the program under the pointer hides it.
            Some(None) => {
                p.shape = None;
                let _ = self.news.send(PointerNews::Hidden { time });
            }
            Some(Some(shape)) if back || p.shape.as_ref() != Some(&shape) => {
                p.shape = Some(shape.clone());
                let _ = self.news.send(PointerNews::Shaped { time, shape });
            }
            None if back => {
                if let Some(shape) = p.shape.clone() {
                    let _ = self.news.send(PointerNews::Shaped { time, shape });
                }
            }
            _ => {}
        }
    }
}

fn shape_of(bitmap: &MetaBitmap, cursor: &MetaCursor) -> Option<PointerShape> {
    let (width, height) = (bitmap.size().width, bitmap.size().height);
    if width == 0 || height == 0 || width > MAX_POINTER || height > MAX_POINTER {
        return None;
    }
    let stride = usize::try_from(bitmap.stride()).ok()?;
    let row = width as usize * 4;
    if stride < row {
        return None;
    }
    let blue_first = match bitmap.format() {
        VideoFormat::BGRA => true,
        VideoFormat::RGBA => false,
        _ => return None,
    };
    let mut rgba = Vec::with_capacity(row * height as usize);
    for line in bitmap.bitmap_data()?.chunks_exact(stride) {
        rgba.extend_from_slice(&line[..row]);
    }
    if blue_first {
        rgba.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    }
    if rgba.chunks_exact(4).all(|p| p[3] == 0) {
        return None;
    }
    let within = |v: i32, length: u32| u32::try_from(v).unwrap_or(0).min(length - 1);
    Some(PointerShape {
        width,
        height,
        hotspot: [within(cursor.hotspot().x, width), within(cursor.hotspot().y, height)],
        rgba,
    })
}

/// The part `crop` of a picture, as BGRX. `false` when there is none in `buffer`.
fn copy(buffer: &mut Buffer<'_>, format: VideoFormat, crop: PhysicalRect, pixels: &mut Vec<u8>) -> bool {
    let Some(data) = buffer.datas_mut().first_mut() else {
        return false;
    };
    let chunk = data.chunk();
    if chunk.size() == 0 || chunk.flags().contains(ChunkFlags::CORRUPTED) || crop.width == 0 || crop.height == 0 {
        return false;
    }
    let offset = chunk.offset() as usize;
    let Ok(stride) = usize::try_from(chunk.stride()) else {
        return false;
    };
    let (Ok(x), Ok(y)) = (usize::try_from(crop.x), usize::try_from(crop.y)) else {
        return false;
    };
    let row = crop.width as usize * 4;
    let Some(bytes) = data.data() else { return false };
    let start = offset + y * stride + x * 4;
    let end = start + (crop.height as usize - 1) * stride + row;
    if stride < x * 4 + row || end > bytes.len() {
        return false;
    }
    pixels.clear();
    pixels.reserve(row * crop.height as usize);
    for line in bytes[start..end].chunks(stride) {
        pixels.extend_from_slice(&line[..row]);
    }
    if matches!(format, VideoFormat::RGBx | VideoFormat::RGBA) {
        pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    }
    true
}

/// Formats we can read, for pictures in memory of any size.
fn formats(interval: Duration) -> Object {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a frame rate, clamped"
    )]
    let fps = (1.0 / interval.as_secs_f64()).ceil().clamp(1.0, 1000.0) as u32;
    let rate = |num| Fraction { num, denom: 1 };
    spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle { width: 1, height: 1 },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        // Pictures come when something changes, and at most so often.
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            rate(0),
            rate(0),
            rate(1000)
        ),
        spa::pod::property!(
            FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            rate(fps),
            rate(1),
            rate(fps)
        ),
    )
}

/// Pictures in memory, never on the graphics card.
fn buffers() -> Object {
    let types = (1 << DataType::MemFd.as_raw()) | (1 << DataType::MemPtr.as_raw());
    Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![
            Property::new(
                spa::sys::SPA_PARAM_BUFFERS_buffers,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: 4,
                        min: 2,
                        max: 8,
                    },
                ))),
            ),
            Property::new(
                spa::sys::SPA_PARAM_BUFFERS_dataType,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Flags {
                        default: types,
                        flags: Vec::new(),
                    },
                ))),
            ),
        ],
    }
}

fn meta(kind: u32, size: Value) -> Object {
    Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(spa::sys::SPA_PARAM_META_type, Value::Id(Id(kind))),
            Property::new(spa::sys::SPA_PARAM_META_size, size),
        ],
    }
}

fn fixed(size: usize) -> Value {
    Value::Int(i32::try_from(size).unwrap_or(i32::MAX))
}

/// Of the information about a pointer `side` pixels wide and high.
fn pointer_bytes(side: u32) -> i32 {
    let header = size_of::<spa::sys::spa_meta_cursor>() + size_of::<spa::sys::spa_meta_bitmap>();
    i32::try_from(header + (side * side * 4) as usize).unwrap_or(i32::MAX)
}

fn serialize(object: Object) -> Result<Vec<u8>, CaptureError> {
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|_| CaptureError::Unsupported("describing the screen stream"))
}

fn pod(bytes: &[u8]) -> Result<&Pod, CaptureError> {
    Pod::from_bytes(bytes).ok_or(CaptureError::Unsupported("describing the screen stream"))
}
