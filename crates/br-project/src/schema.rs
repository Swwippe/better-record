//! `project.json`, schema version 1.
//!
//! Two kinds of data live here: what was recorded (`segments`, written once
//! by the recorder) and how it is edited (`edit`, non-destructive). Every
//! time in `edit` is a *source* time inside a segment, so a cut never moves a
//! zoom away from the moment it was attached to.

use std::collections::HashSet;
use std::fmt::Write as _;

use br_core::{DisplayId, MediaTime, PhysicalRect, ScaleFactor};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::color::Color;
use crate::ids::{ItemId, ProjectId, SegmentId};
use crate::path::BundlePath;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    pub id: ProjectId,
    /// Version of the app that created the project.
    pub app_version: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    pub status: RecordingStatus,
    pub segments: Vec<Segment>,
    pub edit: Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingStatus {
    /// Being recorded. Found on disk at startup, it means the app crashed.
    Recording,
    Complete,
    /// Was `Recording` after a crash and has been repaired.
    Recovered,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub id: SegmentId,
    /// `None` while the segment is being recorded.
    #[serde(rename = "duration_ns")]
    pub duration: Option<MediaTime>,
    pub source: CaptureSource,
    /// Captured area and scale when the segment started. Later changes (a
    /// window moved or resized) are in the input track's geometry file.
    pub initial_geometry: CaptureGeometry,
    pub screen: VideoTrack,
    /// On the same clock as the screen, which it may start after or end before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webcam: Option<VideoTrack>,
    pub input: InputTrack,
    /// Empty for a recording made without sound.
    #[serde(default, skip_serializing_if = "AudioTracks::is_empty")]
    pub audio: AudioTracks,
}

/// The sounds recorded with a segment, each in its own file. They start at
/// the segment origin and have no gaps: sample `n` is at `n / sample_rate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTracks {
    /// What the computer played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<AudioTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<AudioTrack>,
}

impl AudioTracks {
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    pub fn iter(&self) -> impl Iterator<Item = &AudioTrack> {
        self.system.iter().chain(&self.microphone)
    }
}

/// A 16-bit PCM WAV file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrack {
    pub path: BundlePath,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureSource {
    Display { display_id: DisplayId, name: String },
    Window { title: String, executable: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CaptureGeometry {
    /// Physical pixels of the virtual desktop.
    pub rect: PhysicalRect,
    pub scale: ScaleFactor,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoTrack {
    pub path: BundlePath,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    /// Capture rate; actual frame times are variable and stored in the file.
    pub nominal_fps: u32,
    pub color: ColorInfo,
    /// Time of the first frame relative to the segment origin.
    #[serde(rename = "start_offset_ns")]
    pub start_offset: MediaTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    Hevc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorInfo {
    pub primaries: ColorPrimaries,
    pub transfer: TransferFunction,
    pub matrix: MatrixCoefficients,
    pub range: ColorRange,
}

impl ColorInfo {
    /// What the capture pipeline produces from an SDR desktop.
    pub const BT709_LIMITED: Self = Self {
        primaries: ColorPrimaries::Bt709,
        transfer: TransferFunction::Bt709,
        matrix: MatrixCoefficients::Bt709,
        range: ColorRange::Limited,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorPrimaries {
    Bt709,
    DisplayP3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferFunction {
    Bt709,
    Srgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatrixCoefficients {
    Bt709,
    Bt601,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorRange {
    Limited,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputTrack {
    /// `input.bin`, see [`crate::input_log`].
    pub events: BundlePath,
    /// Cursor shapes, see [`crate::tracks::CursorIndex`].
    pub cursors: BundlePath,
    /// Capture area changes, see [`crate::tracks::GeometryTrack`].
    pub geometry: BundlePath,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub canvas: Canvas,
    /// Played in order. Each clip is a span of one segment.
    pub clips: Vec<Clip>,
    pub zooms: Vec<Zoom>,
    /// Parts of the picture made unreadable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blurs: Vec<Blur>,
    #[serde(default)]
    pub shortcuts: ShortcutStyle,
    #[serde(default)]
    pub drawings: DrawingStyle,
    #[serde(default)]
    pub webcam: WebcamStyle,
    #[serde(default)]
    pub captions: Captions,
    #[serde(default)]
    pub camera: CameraStyle,
    pub cursor: CursorStyle,
    #[serde(default)]
    pub audio: AudioStyle,
}

/// The lines drawn with the mouse while recording (`crate::drawing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingStyle {
    pub show: bool,
    pub color: Color,
}

impl Default for DrawingStyle {
    fn default() -> Self {
        Self {
            show: false,
            color: Color::rgb(0x8B, 0x6B, 0xFF),
        }
    }
}

/// What is said, written at the bottom of the video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Captions {
    pub show: bool,
    /// Height of the text, in parts of the canvas's shorter side.
    pub size: f64,
    /// Words light up as they are said.
    pub follow: bool,
    /// They follow each other without overlapping.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<CaptionLine>,
}

impl Default for Captions {
    fn default() -> Self {
        Self {
            show: true,
            size: 0.045,
            follow: true,
            lines: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionLine {
    pub id: ItemId,
    pub segment: SegmentId,
    #[serde(rename = "start_ns")]
    pub start: MediaTime,
    #[serde(rename = "end_ns")]
    pub end: MediaTime,
    pub text: String,
}

/// Where the webcam is. In a corner, except during `layouts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebcamStyle {
    pub show: bool,
    pub corner: Corner,
    /// Side of the picture in the corner, in parts of the canvas's shorter side.
    pub size: f64,
    /// Its corners: 0.0 (square) to 1.0 (a circle).
    pub roundness: f64,
    /// Like in a mirror, as people are used to see themselves.
    pub mirror: bool,
    /// They follow each other without overlapping.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<WebcamSpan>,
}

impl Default for WebcamStyle {
    fn default() -> Self {
        Self {
            show: true,
            corner: Corner::BottomRight,
            size: 0.28,
            roundness: 0.5,
            mirror: true,
            layouts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A time during which the webcam is elsewhere than in its corner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebcamSpan {
    pub id: ItemId,
    pub segment: SegmentId,
    #[serde(rename = "start_ns")]
    pub start: MediaTime,
    #[serde(rename = "end_ns")]
    pub end: MediaTime,
    pub layout: WebcamLayout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebcamLayout {
    /// It fills the canvas.
    Full,
    /// Beside the screen (under it on a tall canvas).
    Split,
    Hidden,
}

/// How the recorded sounds are mixed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioStyle {
    /// Gain, 0.0 (silent) to 2.0.
    pub system_volume: f64,
    /// Gain, 0.0 (silent) to 2.0.
    pub microphone_volume: f64,
    /// Removes background noise from the microphone.
    pub noise_reduction: bool,
    /// How much the computer's sound is lowered while someone speaks into the
    /// microphone, 0.0 (not at all) to 1.0 (nearly silent).
    pub ducking: f64,
    /// Makes the voice fuller, clearer and of even loudness.
    #[serde(default = "yes")]
    pub enhance_voice: bool,
}

fn yes() -> bool {
    true
}

impl Default for AudioStyle {
    fn default() -> Self {
        Self {
            system_volume: 1.0,
            microphone_volume: 1.0,
            noise_reduction: true,
            ducking: 0.5,
            enhance_voice: true,
        }
    }
}

/// How the camera moves in zooms that follow the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraStyle {
    pub follow: Follow,
    /// Goes closer to text while it is typed, and stays on the caret.
    pub close_text: bool,
}

impl Default for CameraStyle {
    fn default() -> Self {
        Self {
            follow: Follow::default(),
            close_text: true,
        }
    }
}

/// The keyboard shortcuts shown on the video when they are used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutStyle {
    pub show: bool,
    /// Those never shown, by the millisecond of the recording they were used at.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_ms: Vec<u32>,
}

/// A blurred rectangle of the recording.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Blur {
    pub id: ItemId,
    pub segment: SegmentId,
    #[serde(rename = "start_ns")]
    pub start: MediaTime,
    #[serde(rename = "end_ns")]
    pub end: MediaTime,
    /// Left, top, width and height in fractions of the recording.
    pub area: [f64; 4],
    /// 0.0 to 1.0.
    pub strength: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Follow {
    /// The camera ignores the smallest movements and stops at the edges of
    /// the recording.
    #[default]
    Natural,
    /// The cursor stays in the middle, also near the edges, where the
    /// background comes into view.
    Centered,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub aspect: Aspect,
    pub output: OutputFormat,
    #[serde(default)]
    pub fit: Fit,
    pub background: Background,
    pub frame: Frame,
    /// Only the recording, edge to edge. The background, the frame and the
    /// webcam keep their settings, for when they come back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen_only: bool,
}

impl Canvas {
    /// The shape that is drawn: without a background, nothing can show beside
    /// a recording that has to be whole.
    pub fn shown_aspect(&self) -> Aspect {
        if self.screen_only && self.fit == Fit::Contain {
            Aspect::Source
        } else {
            self.aspect
        }
    }

    /// The frame that is drawn.
    pub fn shown_frame(&self) -> Frame {
        if !self.screen_only {
            return self.frame;
        }
        Frame {
            padding: 0.0,
            corner_radius: 0.0,
            shadow: Shadow {
                opacity: 0.0,
                ..self.frame.shadow
            },
            // It would uncover the background.
            tilt: 0.0,
            motion_blur: self.frame.motion_blur,
        }
    }
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            aspect: Aspect::Landscape,
            output: OutputFormat {
                width: 1920,
                height: 1080,
                fps: 60,
            },
            fit: Fit::default(),
            background: Background::Wallpaper { name: "dusk".into() },
            frame: Frame::default(),
            screen_only: false,
        }
    }
}

/// How a recording is put on a canvas of another shape.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// All of it is visible.
    #[default]
    Contain,
    /// It covers the frame; the visible part follows the cursor.
    Cover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Aspect {
    #[serde(rename = "16:9")]
    Landscape,
    #[serde(rename = "9:16")]
    Portrait,
    #[serde(rename = "1:1")]
    Square,
    /// The aspect ratio of the captured area.
    #[serde(rename = "source")]
    Source,
}

impl Aspect {
    /// `(w, h)` of the ratio, or `None` for [`Aspect::Source`].
    pub const fn ratio(self) -> Option<(u32, u32)> {
        match self {
            Self::Landscape => Some((16, 9)),
            Self::Portrait => Some((9, 16)),
            Self::Square => Some((1, 1)),
            Self::Source => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Background {
    Solid {
        color: Color,
    },
    LinearGradient {
        stops: Vec<GradientStop>,
        angle_deg: f64,
    },
    /// One of the pictures that come with the app (`br_render::wallpapers`),
    /// covering the canvas. Black in a version that does not have it.
    Wallpaper {
        name: String,
    },
    /// The user's own picture (JPEG or PNG), covering the canvas.
    Image {
        path: BundlePath,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub color: Color,
    /// 0.0 to 1.0 along the gradient.
    pub position: f64,
}

/// The window around the video. Lengths are fractions of the canvas's
/// shorter side, so they do not depend on the output resolution.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub padding: f64,
    pub corner_radius: f64,
    pub shadow: Shadow,
    /// Strength of the 3D tilt that follows camera motion, 0.0 to 1.0.
    pub tilt: f64,
    /// Motion blur of the video while the camera moves, 0.0 to 1.0.
    #[serde(default = "default_motion_blur")]
    pub motion_blur: f64,
}

fn default_motion_blur() -> f64 {
    0.5
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            padding: 0.08,
            corner_radius: 0.012,
            shadow: Shadow::default(),
            tilt: 0.5,
            motion_blur: default_motion_blur(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    /// Blur radius (Gaussian sigma), as a fraction of the shorter side.
    pub sigma: f64,
    pub opacity: f64,
    pub offset_y: f64,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            sigma: 0.03,
            opacity: 0.45,
            offset_y: 0.01,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: ItemId,
    pub segment: SegmentId,
    #[serde(rename = "src_in_ns")]
    pub src_in: MediaTime,
    #[serde(rename = "src_out_ns")]
    pub src_out: MediaTime,
    /// Playback speed; 2.0 plays twice as fast.
    pub speed: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Zoom {
    pub id: ItemId,
    pub segment: SegmentId,
    #[serde(rename = "start_ns")]
    pub start: MediaTime,
    #[serde(rename = "end_ns")]
    pub end: MediaTime,
    /// 1.0 is no zoom.
    pub scale: f64,
    pub target: ZoomTarget,
    #[serde(default)]
    pub style: ZoomStyle,
    /// The diameter of the magnifying glass, 1.0 being the shorter side of
    /// the video.
    #[serde(default = "default_glass")]
    pub glass: f64,
    pub motion: SpringParams,
    pub origin: ZoomOrigin,
}

/// Large, and still with something of the video around it.
pub const GLASS: f64 = 0.94;

fn default_glass() -> f64 {
    GLASS
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomStyle {
    /// The camera goes closer.
    #[default]
    Camera,
    /// A round magnifying glass over the video.
    Lens,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZoomTarget {
    FollowCursor,
    /// Center in normalized source coordinates (0.0 to 1.0).
    Fixed {
        center: [f64; 2],
    },
}

/// Camera springs. The camera trajectory is simulated from these
/// deterministically; it is never stored.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpringParams {
    pub stiffness: f64,
    /// 1.0 is critically damped: fastest approach without overshoot.
    pub damping_ratio: f64,
    /// Pan stiffness relative to zoom stiffness; below 1.0 the pan lags slightly.
    pub pan_stiffness_ratio: f64,
}

impl Default for SpringParams {
    fn default() -> Self {
        Self {
            // Settled after about 0.75 s: calm, and there before the click.
            stiffness: 80.0,
            damping_ratio: 1.0,
            pan_stiffness_ratio: 0.78,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomOrigin {
    /// Generated from clicks; replaced when zooms are regenerated.
    Auto,
    /// Created or edited by the user; never replaced automatically.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CursorStyle {
    /// How standard shapes are drawn.
    #[serde(default)]
    pub pack: CursorPack,
    pub scale: f64,
    /// 0.0 follows the raw path, 1.0 is the smoothest.
    pub smoothing: f64,
    /// Hide the cursor after this long without movement.
    pub hide_when_idle_ms: Option<u32>,
    /// Shutter fraction for cursor motion blur, 0.0 disables it.
    pub motion_blur: f64,
    pub click_effect: ClickEffect,
    /// How far the cursor leans into large movements, 0.0 to 1.0.
    #[serde(default = "default_lean")]
    pub lean: f64,
}

fn default_lean() -> f64 {
    0.6
}

impl Default for CursorStyle {
    fn default() -> Self {
        Self {
            pack: CursorPack::default(),
            scale: 1.4,
            smoothing: 0.65,
            hide_when_idle_ms: Some(2_000),
            motion_blur: default_motion_blur(),
            click_effect: ClickEffect::Ring,
            lean: default_lean(),
        }
    }
}

/// A set of cursor drawings (`br_render::cursor_art`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorPack {
    /// Black with a white outline.
    #[default]
    Graphite,
    /// White with a dark outline.
    Snow,
    /// Rounded, black.
    Bubble,
    /// Rounded, white.
    Cloud,
    Iris,
    Sunset,
    Ocean,
    Mint,
    Candy,
    Gold,
    /// Translucent.
    Glass,
    /// Dark with a glowing outline.
    Neon,
    /// The cursors as they were on screen.
    System,
}

impl CursorPack {
    pub const ALL: [Self; 13] = [
        Self::Graphite,
        Self::Snow,
        Self::Bubble,
        Self::Cloud,
        Self::Iris,
        Self::Sunset,
        Self::Ocean,
        Self::Mint,
        Self::Candy,
        Self::Gold,
        Self::Glass,
        Self::Neon,
        Self::System,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickEffect {
    None,
    /// The cursor gets smaller while the button is down, nothing else.
    Press,
    /// A ring that grows and fades.
    Ring,
    /// Two rings, one after the other.
    Ripple,
    /// A soft disc that flashes.
    Pulse,
    /// The cursor itself tips over in 3D, its point on the click.
    Tilt,
}

impl Project {
    /// A new, empty project in the `Recording` state.
    pub fn new(app_version: impl Into<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: ProjectId::new(),
            app_version: app_version.into(),
            created_at: OffsetDateTime::now_utc(),
            status: RecordingStatus::Recording,
            segments: Vec::new(),
            edit: Edit::default(),
        }
    }

    pub fn segment(&self, id: SegmentId) -> Option<&Segment> {
        self.segments.iter().find(|s| s.id == id)
    }

    /// Id for the next segment to record.
    pub fn next_segment_id(&self) -> Option<SegmentId> {
        match self.segments.last() {
            Some(s) => s.id.next(),
            None => Some(SegmentId::from_index(0)),
        }
    }

    /// Checks every invariant that serde cannot express. Returns all problems,
    /// each prefixed with the location of the offending value.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut v = Validator::default();
        v.check(
            self.schema_version == SCHEMA_VERSION,
            "schema_version",
            "unexpected version",
        );

        let mut paths = HashSet::new();
        let mut previous: Option<SegmentId> = None;
        for (i, s) in self.segments.iter().enumerate() {
            let at = format!("segments[{i}]");
            v.check(
                previous.is_none_or(|p| s.id > p),
                &at,
                "segment ids must be unique and increasing",
            );
            previous = Some(s.id);
            match s.duration {
                Some(d) => v.check(!d.is_negative(), &at, "negative duration"),
                None => v.check(
                    self.status == RecordingStatus::Recording,
                    &at,
                    "missing duration in a finished project",
                ),
            }
            v.check(!s.initial_geometry.rect.is_empty(), &at, "empty capture area");

            let t = &s.screen;
            v.check(t.width > 0 && t.height > 0, &at, "screen video has no size");
            // 4:2:0 chroma subsampling needs even dimensions.
            v.check(
                t.width.is_multiple_of(2) && t.height.is_multiple_of(2),
                &at,
                "screen video dimensions must be even",
            );
            v.check((1..=240).contains(&t.nominal_fps), &at, "screen fps out of range");
            v.check(!t.start_offset.is_negative(), &at, "negative start offset");

            let prefix = format!("{}/", s.id);
            for track in s.audio.iter() {
                v.check(
                    (8_000..=192_000).contains(&track.sample_rate),
                    &at,
                    "audio sample rate out of range",
                );
                v.check((1..=2).contains(&track.channels), &at, "audio must be mono or stereo");
            }
            let recorded = [&t.path, &s.input.events, &s.input.cursors, &s.input.geometry];
            for p in recorded.into_iter().chain(s.audio.iter().map(|a| &a.path)) {
                v.check(
                    p.as_str().starts_with(&prefix),
                    &at,
                    &format!("{p} is outside {prefix}"),
                );
                v.check(paths.insert(p.as_str()), &at, &format!("{p} is used twice"));
            }
        }

        self.validate_canvas(&mut v);
        self.validate_timeline(&mut v);
        v.finish()
    }

    fn validate_canvas(&self, v: &mut Validator) {
        let c = &self.edit.canvas;
        let o = c.output;
        v.check(
            (16..=8192).contains(&o.width) && (16..=8192).contains(&o.height),
            "edit.canvas.output",
            "size out of range",
        );
        v.check(
            o.width.is_multiple_of(2) && o.height.is_multiple_of(2),
            "edit.canvas.output",
            "size must be even",
        );
        v.check((1..=240).contains(&o.fps), "edit.canvas.output", "fps out of range");
        if let Some((rw, rh)) = c.aspect.ratio() {
            let matches = u64::from(o.width) * u64::from(rh) == u64::from(o.height) * u64::from(rw);
            v.check(matches, "edit.canvas", "output size does not match the aspect preset");
        }

        match &c.background {
            Background::Solid { .. } => {}
            // `BundlePath` cannot leave the bundle.
            Background::Image { .. } => {}
            Background::Wallpaper { name } => v.check(
                (1..=64).contains(&name.len())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "edit.canvas.background",
                "a wallpaper name is made of a-z, 0-9 and -",
            ),
            Background::LinearGradient { stops, angle_deg } => {
                v.check(
                    stops.len() >= 2,
                    "edit.canvas.background",
                    "a gradient needs at least two stops",
                );
                v.check(angle_deg.is_finite(), "edit.canvas.background", "angle must be finite");
                let mut last = 0.0;
                for (i, stop) in stops.iter().enumerate() {
                    let ok = (0.0..=1.0).contains(&stop.position) && stop.position >= last;
                    v.check(
                        ok,
                        &format!("edit.canvas.background.stops[{i}]"),
                        "positions must increase within 0..1",
                    );
                    last = stop.position;
                }
            }
        }

        let f = &c.frame;
        v.range(f.padding, 0.0, 0.45, "edit.canvas.frame.padding");
        v.range(f.corner_radius, 0.0, 0.5, "edit.canvas.frame.corner_radius");
        v.range(f.shadow.sigma, 0.0, 0.5, "edit.canvas.frame.shadow.sigma");
        v.range(f.shadow.opacity, 0.0, 1.0, "edit.canvas.frame.shadow.opacity");
        v.range(f.shadow.offset_y, -0.5, 0.5, "edit.canvas.frame.shadow.offset_y");
        v.range(f.tilt, 0.0, 1.0, "edit.canvas.frame.tilt");
        v.range(f.motion_blur, 0.0, 1.0, "edit.canvas.frame.motion_blur");
    }

    fn validate_timeline(&self, v: &mut Validator) {
        let mut ids = HashSet::new();
        for (i, clip) in self.edit.clips.iter().enumerate() {
            let at = format!("edit.clips[{i}]");
            v.check(ids.insert(clip.id), &at, "duplicate id");
            self.check_span(v, &at, clip.segment, clip.src_in, clip.src_out);
            v.range(clip.speed, 0.25, 16.0, &format!("{at}.speed"));
        }
        for (i, zoom) in self.edit.zooms.iter().enumerate() {
            let at = format!("edit.zooms[{i}]");
            v.check(ids.insert(zoom.id), &at, "duplicate id");
            self.check_span(v, &at, zoom.segment, zoom.start, zoom.end);
            v.range(zoom.scale, 1.0, 10.0, &format!("{at}.scale"));
            if let ZoomTarget::Fixed { center } = zoom.target {
                v.range(center[0], 0.0, 1.0, &format!("{at}.target.center[0]"));
                v.range(center[1], 0.0, 1.0, &format!("{at}.target.center[1]"));
            }
            v.range(zoom.motion.stiffness, 1.0, 10_000.0, &format!("{at}.motion.stiffness"));
            v.range(
                zoom.motion.damping_ratio,
                0.05,
                4.0,
                &format!("{at}.motion.damping_ratio"),
            );
            v.range(
                zoom.motion.pan_stiffness_ratio,
                0.05,
                4.0,
                &format!("{at}.motion.pan_stiffness_ratio"),
            );
        }

        for (i, blur) in self.edit.blurs.iter().enumerate() {
            let at = format!("edit.blurs[{i}]");
            v.check(ids.insert(blur.id), &at, "duplicate id");
            self.check_span(v, &at, blur.segment, blur.start, blur.end);
            let [x, y, w, h] = blur.area;
            for (name, value) in [("x", x), ("y", y), ("width", w), ("height", h)] {
                v.range(value, 0.0, 1.0, &format!("{at}.area.{name}"));
            }
            v.check(
                x + w <= 1.0 + 1e-9 && y + h <= 1.0 + 1e-9,
                &at,
                "the area is outside the recording",
            );
            v.range(blur.strength, 0.0, 1.0, &format!("{at}.strength"));
        }

        let w = &self.edit.webcam;
        v.range(w.size, 0.05, 0.9, "edit.webcam.size");
        v.range(w.roundness, 0.0, 1.0, "edit.webcam.roundness");
        for (i, span) in w.layouts.iter().enumerate() {
            let at = format!("edit.webcam.layouts[{i}]");
            v.check(ids.insert(span.id), &at, "duplicate id");
            self.check_span(v, &at, span.segment, span.start, span.end);
        }

        v.range(self.edit.captions.size, 0.01, 0.2, "edit.captions.size");
        for (i, line) in self.edit.captions.lines.iter().enumerate() {
            let at = format!("edit.captions.lines[{i}]");
            v.check(ids.insert(line.id), &at, "duplicate id");
            self.check_span(v, &at, line.segment, line.start, line.end);
        }

        let c = &self.edit.cursor;
        v.range(c.lean, 0.0, 1.0, "edit.cursor.lean");
        v.range(c.scale, 0.25, 8.0, "edit.cursor.scale");
        v.range(c.smoothing, 0.0, 1.0, "edit.cursor.smoothing");
        v.range(c.motion_blur, 0.0, 1.0, "edit.cursor.motion_blur");

        let a = &self.edit.audio;
        v.range(a.system_volume, 0.0, 2.0, "edit.audio.system_volume");
        v.range(a.microphone_volume, 0.0, 2.0, "edit.audio.microphone_volume");
        v.range(a.ducking, 0.0, 1.0, "edit.audio.ducking");
    }

    /// `[start, end)` must be non-empty and inside a known segment.
    fn check_span(&self, v: &mut Validator, at: &str, segment: SegmentId, start: MediaTime, end: MediaTime) {
        let Some(s) = self.segment(segment) else {
            v.fail(at, &format!("unknown segment {segment}"));
            return;
        };
        v.check(
            !start.is_negative() && start < end,
            at,
            "span must be non-empty and start at or after 0",
        );
        if let Some(duration) = s.duration {
            v.check(end <= duration, at, "span ends after its segment");
        }
    }
}

#[derive(Default)]
struct Validator(Vec<String>);

impl Validator {
    fn check(&mut self, ok: bool, at: &str, message: &str) {
        if !ok {
            self.fail(at, message);
        }
    }

    fn fail(&mut self, at: &str, message: &str) {
        let mut s = String::with_capacity(at.len() + message.len() + 2);
        let _ = write!(s, "{at}: {message}");
        self.0.push(s);
    }

    /// Finite and within `[min, max]`.
    fn range(&mut self, value: f64, min: f64, max: f64, at: &str) {
        let ok = value.is_finite() && (min..=max).contains(&value);
        self.check(ok, at, &format!("{value} is outside {min}..={max}"));
    }

    fn finish(self) -> Result<(), Vec<String>> {
        if self.0.is_empty() { Ok(()) } else { Err(self.0) }
    }
}
