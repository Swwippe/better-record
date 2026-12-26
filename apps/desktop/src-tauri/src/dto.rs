//! Shapes exchanged with the frontend. Generated into `src/ipc/bindings.ts`
//! (see `ipc::builder`).
//!
//! Numbers sent to the UI are integers: serde writes a non-finite `f64` as
//! `null`, so the bindings would type every float as `number | null`. Times
//! are whole milliseconds ([`ms`]). Floats only come in (CSS layout, seek).

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event;

use br_core::MediaTime;

use crate::error::AppError;

/// Whole milliseconds, clamped to the range of `u32` (49 days).
pub fn ms(t: MediaTime) -> u32 {
    u32::try_from(t.as_nanos().max(0) / 1_000_000).unwrap_or(u32::MAX)
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySource {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Display scale in percent (100, 125, 150...).
    pub scale_percent: u32,
    pub refresh_hz: Option<u32>,
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WindowSource {
    /// Window handle as `0x…`; valid only while the window exists.
    pub id: String,
    pub title: String,
    /// Executable file name, when the process can be queried.
    pub app: Option<String>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Sources {
    pub displays: Vec<DisplaySource>,
    pub windows: Vec<WindowSource>,
    /// The desktop does not list them (Wayland): it asks the user itself when a
    /// recording starts, and both lists are empty.
    pub asked: bool,
}

/// What to record.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SourceRef {
    Display {
        id: String,
    },
    Window {
        id: String,
    },
    /// Chosen in the dialog of the desktop, among its windows or its displays.
    Asked {
        window: bool,
    },
}

/// Which sounds to record with it.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SoundSources {
    /// What the computer plays.
    pub system: bool,
    pub microphone: MicrophoneRef,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MicrophoneRef {
    None,
    /// The one Windows uses by default.
    Default,
    Device {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneSource {
    pub id: String,
    pub name: String,
    pub default: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WebcamSource {
    pub id: String,
    pub name: String,
}

/// What the controls of a recording say in the panel of a Linux desktop.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ControlLabels {
    pub pause: String,
    pub resume: String,
    pub stop: String,
}

/// How a recording is made.
#[derive(Debug, Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RecordingOptions {
    /// Minutes kept as a replay clip; 0 for none.
    pub replay_minutes: u8,
    /// Seconds counted down before it starts; 0 for none.
    pub countdown: u8,
    pub frame_rate: ExportFrameRate,
    /// The app leaves the screen meanwhile.
    pub minimize: bool,
    /// With several displays, goes to the one where the pointer is.
    pub follow_pointer: bool,
    /// The mouse draws while Ctrl and Alt are held.
    pub drawing: bool,
    /// Zooms on the clicks and the typing are added when it ends.
    pub automatic_zooms: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStarted {
    /// The `.brec` bundle being written.
    pub bundle: String,
}

/// Sent about four times a second while recording.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct RecordingProgress {
    pub elapsed_ms: u32,
    pub frames: u32,
    pub source_lost: bool,
    /// Unplugged: silence is recorded until it is back.
    pub microphone_lost: bool,
    /// The webcam stopped: the rest is recorded without it.
    pub webcam_lost: bool,
    pub paused: bool,
}

/// Sent when a recording ends, whether stopped from the UI or because its
/// source went away or the pipeline failed.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct RecordingFinished {
    pub bundle: String,
    pub duration_ms: u32,
    /// Frames dropped anywhere in the pipeline (capture or encoder).
    pub dropped_frames: u32,
    /// Set when the recording ended on an error. With a duration, it is
    /// complete up to there; else the bundle holds what reached the disk,
    /// marked recovered.
    pub error: Option<AppError>,
}

/// A recording as the library lists it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub path: String,
    pub id: String,
    pub title: String,
    /// RFC 3339.
    pub created_at: String,
    pub duration_ms: u32,
    pub width: u32,
    pub height: u32,
    pub status: ProjectStatus,
    /// The scene, to frame the thumbnail like the preview.
    pub appearance: Appearance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProjectStatus {
    Complete,
    /// Repaired after the app was closed or crashed during the recording.
    Recovered,
    /// Still marked as recording: repaired when opened.
    Interrupted,
    /// Being recorded right now (its lock is held): it cannot be opened yet.
    Recording,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    /// The folder new recordings go to.
    pub folder: String,
    pub projects: Vec<ProjectSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TimelineEventKind {
    Click,
    Shortcut,
    /// Where a text begins to be typed.
    Typing,
}

/// A click, a keyboard shortcut or a typed text of the recording.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    pub time_ms: u32,
    pub kind: TimelineEventKind,
    /// "Left click", "Ctrl+Shift+S".
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub path: String,
    pub title: String,
    /// RFC 3339.
    pub created_at: String,
    /// What was recorded: a display's name, or a window's title.
    pub source: String,
    pub source_kind: SourceKind,
    pub duration_ms: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The bundle was left recording by a crash and has just been repaired.
    pub recovered: bool,
    pub hardware_decoding: bool,
    pub events: Vec<TimelineEvent>,
    pub clips: Vec<ClipBlock>,
    pub zooms: Vec<ZoomBlock>,
    pub blurs: Vec<BlurBlock>,
    pub appearance: Appearance,
    /// Which sounds were recorded.
    pub has_system_sound: bool,
    pub has_microphone: bool,
    pub sound: SoundSettings,
    pub has_webcam: bool,
    pub webcam: WebcamSettings,
    pub captions: CaptionSettings,
}

/// What is said, written at the bottom of the video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CaptionSettings {
    pub show: bool,
    /// Thousandths of the canvas's shorter side, 25 to 100.
    pub size: u32,
    /// Words light up as they are said.
    pub follow: bool,
    /// In time order, without overlap.
    pub lines: Vec<CaptionBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CaptionBlock {
    /// A UUID.
    pub id: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

/// What recognises speech; downloaded once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VoiceModel {
    /// Slower, with fewer mistakes.
    pub precise: bool,
    pub megabytes: u32,
    pub downloaded: bool,
}

/// A part of the recording that is kept. Clips are in the order of the
/// recording and play one after the other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClipBlock {
    /// A UUID; the page makes one for a new clip.
    pub id: String,
    /// Times of the recording.
    pub start_ms: u32,
    pub end_ms: u32,
    /// Percent, 25 to 1600.
    pub speed: u32,
}

/// How the recorded sounds are mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SoundSettings {
    /// Percent, 0 to 200.
    pub system_volume: u32,
    /// Percent, 0 to 200.
    pub microphone_volume: u32,
    pub noise_reduction: bool,
    /// How much the computer is lowered while someone speaks. Percent, 0 to 100.
    pub ducking: u32,
    /// Evens out and clears up the voice.
    pub enhance_voice: bool,
}

/// Where the webcam is. In its corner, except during `layouts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WebcamSettings {
    pub show: bool,
    pub corner: WebcamCorner,
    /// Percent of the canvas's shorter side, 10 to 70.
    pub size: u32,
    /// Percent, 0 (square) to 100 (a circle).
    pub roundness: u32,
    pub mirror: bool,
    /// In time order, without overlap.
    pub layouts: Vec<WebcamBlock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum WebcamCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A time during which the webcam is elsewhere than in its corner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WebcamBlock {
    /// A UUID; the page makes one for a new block.
    pub id: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub layout: WebcamPlace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum WebcamPlace {
    /// It fills the video.
    Full,
    /// Beside the screen.
    Split,
    Hidden,
}

/// A blurred rectangle of the recording. Its place is in thousandths of the
/// picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BlurBlock {
    /// A UUID; the page makes one for a new area.
    pub id: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Percent, 0 to 100.
    pub strength: u32,
}

/// A zoom on the timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ZoomBlock {
    /// A UUID; the page makes one for a new zoom.
    pub id: String,
    pub start_ms: u32,
    pub end_ms: u32,
    /// Percent, 110 to 500.
    pub scale: u32,
    pub focus: ZoomFocus,
    pub style: ZoomLook,
    /// The diameter of the magnifying glass, in percent of the shorter side
    /// of the video: 30 to 120.
    pub size: u32,
    /// Made from the clicks, and replaced when they are used again.
    pub auto: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ZoomLook {
    /// The camera goes closer.
    Camera,
    /// A round magnifying glass over the video.
    Lens,
}

/// Where a zoom looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ZoomFocus {
    /// It follows the pointer.
    Cursor,
    /// Thousandths of the picture, from its top left.
    Point { x: u32, y: u32 },
}

/// The scene around the recording. Lengths are thousandths of the canvas's
/// shorter side, as in `project.json` (fractions there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub aspect: SceneAspect,
    /// Covers the frame, following the cursor, instead of showing everything.
    pub cover: bool,
    /// Only the recording, edge to edge: no background, no webcam.
    pub screen_only: bool,
    pub background: SceneBackground,
    /// 0 to 450.
    pub padding: u32,
    /// 0 to 500.
    pub corner_radius: u32,
    /// 0 to 1000.
    pub shadow_opacity: u32,
    /// 0 to 500.
    pub shadow_blur: u32,
    pub cursor_pack: CursorPackName,
    /// Percent of the system cursor's size, 25 to 800.
    pub cursor_size: u32,
    /// Percent, 0 (the recorded path) to 100.
    pub cursor_smoothing: u32,
    /// Hide the cursor while it is not used.
    pub cursor_auto_hide: bool,
    /// Percent, 0 to 100.
    pub cursor_motion_blur: u32,
    pub click_effect: ClickAnimation,
    /// How far the cursor leans into large movements. Percent, 0 to 100.
    pub cursor_lean: u32,
    /// Go closer to text while it is typed.
    pub close_text: bool,
    /// Show the keyboard shortcuts used.
    pub show_shortcuts: bool,
    /// The shortcuts left out, by their `time_ms`.
    pub hidden_shortcuts: Vec<u32>,
    /// Show what was drawn with the mouse, in this colour (`#RRGGBB`).
    pub show_drawings: bool,
    pub drawing_color: String,
    /// How zooms follow the cursor.
    pub follow: CameraFollow,
    /// How much the video tilts while the camera moves. Percent, 0 to 100.
    pub tilt: u32,
    /// Of the video while the camera moves. Percent, 0 to 100.
    pub motion_blur: u32,
}

/// What a click looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ClickAnimation {
    None,
    /// The cursor gets smaller, nothing else.
    Press,
    Ring,
    Ripple,
    Pulse,
    /// The cursor tips over in 3D.
    Tilt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CameraFollow {
    Natural,
    Centered,
}

/// The canvas's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SceneAspect {
    /// The recording's own.
    Source,
    /// 16:9
    Landscape,
    /// 1:1
    Square,
    /// 9:16
    Portrait,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SceneBackground {
    Solid {
        color: String,
    },
    Gradient {
        stops: Vec<SceneStop>,
        /// Degrees, 0 to 359.
        angle: u32,
    },
    /// A picture that comes with the app, by name.
    Wallpaper {
        name: String,
    },
    /// The user's own picture: a file of the project.
    Image {
        path: String,
    },
}

/// `CursorPack` of `project.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CursorPackName {
    Graphite,
    Snow,
    Bubble,
    Cloud,
    Iris,
    Sunset,
    Ocean,
    Mint,
    Candy,
    Gold,
    Glass,
    Neon,
    System,
}

/// What the scene can be made of.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SceneAssets {
    /// Names, in display order.
    pub wallpapers: Vec<String>,
    /// The cursor packs we draw (all but `system`).
    pub cursors: Vec<CursorSample>,
}

/// Two cursors of a pack, as `data:image/png` URLs of the same size.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CursorSample {
    pub pack: CursorPackName,
    pub arrow: String,
    pub pointer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SceneStop {
    /// `#RRGGBB` or `#RRGGBBAA`.
    pub color: String,
    /// Thousandths along the gradient.
    pub position: u32,
}

/// Frames of a recording side by side in one image, evenly spaced in time.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Filmstrip {
    /// `data:image/png` URL.
    pub url: String,
    pub frames: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Display,
    Window,
}

/// Playback position and state in the edited video, sent on every change and about 15 times a
/// second while playing.
#[derive(Debug, Clone, Copy, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    pub time_ms: u32,
    pub duration_ms: u32,
    pub playing: bool,
}

/// The preview failed in a way the UI should show (it keeps running and
/// retries when it can).
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFault {
    pub error: AppError,
}

/// A change to the scene could not be written to the project.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct SaveFailed {
    pub error: AppError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ExportResolution {
    /// 1080 lines (columns for a portrait video).
    Hd,
    /// 2160 lines.
    Uhd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ExportFrameRate {
    Fps30,
    Fps60,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportOptions {
    pub resolution: ExportResolution,
    pub frame_rate: ExportFrameRate,
}

/// Sent several times a second during an export.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub percent: u32,
    /// Estimated; not known at first.
    pub remaining_ms: Option<u32>,
    /// Waiting for the end of a recording.
    pub paused: bool,
}

/// Sent several times a second while captions are made.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct CaptionsProgress {
    pub percent: u32,
    /// The voice model is on its way; listening comes after.
    pub downloading: bool,
    /// Waiting for the end of a recording.
    pub paused: bool,
}

/// Sent once when making captions ends, in any way.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct CaptionsFinished {
    pub project: String,
    /// `None` when cancelled or failed; empty when nobody speaks.
    pub lines: Option<Vec<CaptionBlock>>,
    pub error: Option<AppError>,
}

/// Sent several times a second while private information is looked for.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyProgress {
    pub percent: u32,
    /// Waiting for the end of a recording.
    pub paused: bool,
}

/// Sent once when looking for private information ends, in any way.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyFinished {
    pub project: String,
    /// `None` when cancelled or failed.
    pub found: Option<Vec<PrivateItem>>,
    pub error: Option<AppError>,
}

/// Something private that can be read in the recording.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PrivateItem {
    pub kind: PrivateKind,
    /// As it was read; it is only shown to the user.
    pub text: String,
    /// The blurred areas that hide it. Never empty.
    pub blurs: Vec<BlurBlock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PrivateKind {
    Email,
    Phone,
    Card,
    Account,
    Password,
    Key,
}

/// Where a video can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ShareService {
    GoogleDrive,
    Dropbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SharingAccount {
    pub service: ShareService,
    /// Otherwise the browser asks the user the first time.
    pub connected: bool,
}

/// Sent several times a second while a video is sent.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ShareProgress {
    pub percent: u32,
    /// Waiting for the user, in their browser.
    pub signing_in: bool,
}

/// Sent once when sharing ends, in any way.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ShareFinished {
    pub service: ShareService,
    /// `None` when cancelled or failed.
    pub link: Option<String>,
    pub error: Option<AppError>,
}

/// A version newer than this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewVersion {
    pub version: String,
}

/// Sent several times a second while a new version is downloaded.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub percent: u32,
}

/// The keys that start a recording were pressed.
#[derive(Debug, Clone, Serialize, Type, Event)]
pub struct RecordShortcutPressed;

/// Sent once when an export ends, in any way.
#[derive(Debug, Clone, Serialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ExportFinished {
    pub path: String,
    pub cancelled: bool,
    pub error: Option<AppError>,
}

/// Where the native preview goes: distances in CSS pixels from each edge of
/// the window's client area, and whether it is shown at all.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ViewportLayout {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub visible: bool,
}

impl ViewportLayout {
    const MAX: f64 = 16_384.0;

    pub fn validate(self) -> Result<Self, AppError> {
        let all = [self.left, self.top, self.right, self.bottom];
        if all.iter().all(|v| v.is_finite() && (0.0..=Self::MAX).contains(v)) {
            Ok(self)
        } else {
            Err(AppError::new(
                br_core::ErrorCode::Internal,
                format!("invalid viewport layout {self:?}"),
            ))
        }
    }
}
