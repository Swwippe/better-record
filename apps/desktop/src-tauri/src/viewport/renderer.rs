//! The render thread: owns every GPU object of the preview (the swapchain,
//! the compositor, and the video playback, whose Media Foundation decoder is
//! not `Send`). The UI thread publishes a [`Target`] and player requests in
//! [`Shared`]; the render thread draws only when something changed, or
//! continuously while playing, so an idle preview costs nothing.
//!
//! Swapchain allocation (ADR 0002, revised in ADR 0010): the composition
//! swapchain is shown 1:1 and clipped by its child window, so it is allocated
//! in 256 px steps and only grows during a live resize. It shrinks only when
//! the window moves to another monitor, or when the allocation exceeds twice
//! the visible area; the spike trimmed it 1 s after every resize, which cost
//! a ~60 ms hitch after restoring the window on hybrid laptops.

#[cfg(windows)]
use std::num::NonZeroIsize;
use std::path::PathBuf;
#[cfg(not(windows))]
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_audio::player::{Player, Sound};
use br_core::{ErrorCode, MediaTime, PhysicalSize};
use br_engine::export::ExportSource;
use br_engine::lock::BundleLock;
use br_engine::playback::{OUTPUT_FORMAT, VideoPlayback};
use br_gpu::{AdapterRequest, GpuContext, wgpu};
use br_project::schema::Edit;
use br_project::{SegmentId, Timeline};
use br_render::compositor::Region;
use br_render::cursors::CursorSet;
use br_render::mapping::CaptureMapping;
use br_render::recording::Recording;
use br_render::{Compositor, Scene};
use tauri::AppHandle;
use tauri_specta::Event;

use crate::dto::{
    Appearance, BlurBlock, CaptionSettings, ClipBlock, PlayerState, PreviewFault, ProjectInfo, SoundSettings,
    WebcamSettings, ZoomBlock, ms,
};
use crate::editing;
use crate::error::AppError;
use crate::project::LoadedProject;
use crate::zooms;

/// Swapchain sizes are multiples of this, so a live resize reuses buffers.
const ALLOC_GRANULARITY: u32 = 256;
/// How long opening a project may take before the command gives up waiting.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the open project may take to close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// Player state events while playing.
const STATE_PERIOD: Duration = Duration::from_millis(66);
/// The app background (#17161b) in linear light, around the canvas.
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.008_568,
    g: 0.008_023,
    b: 0.010_960,
    a: 1.0,
};

/// What the UI thread wants on screen. Sizes are physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Target {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) scale: f64,
    pub(super) visible: bool,
    /// `HMONITOR` of the window (0 on other systems): a change re-sizes the
    /// swapchain.
    pub(super) monitor: isize,
}

impl Target {
    const HIDDEN: Self = Self {
        width: 0,
        height: 0,
        scale: 1.0,
        visible: false,
        monitor: 0,
    };

    fn drawable(&self) -> bool {
        self.visible && self.width > 0 && self.height > 0
    }
}

type OpenReply = SyncSender<Result<ProjectInfo, AppError>>;

/// The open bundle and its edit, as last changed from the UI.
struct Document {
    root: PathBuf,
    edit: Arc<Edit>,
    video: PhysicalSize,
    zooms: zooms::Track,
    source: Arc<ExportSource>,
    /// The edited video, in time and in sound: made from `edit`.
    timeline: Arc<Timeline>,
    sound: Arc<Sound>,
}

impl Document {
    fn segment(&self) -> SegmentId {
        self.source.segment
    }
}

/// `edit` applied to the sounds of `source`.
fn sound_of(source: &ExportSource, edit: &Edit, timeline: &Timeline) -> Sound {
    Sound {
        tracks: source.sounds.clone(),
        style: edit.audio,
        timeline: timeline.clone(),
    }
}

/// Times are those of the edited video.
struct State {
    target: Target,
    /// Bumped whenever `target` changes.
    generation: u64,
    /// Generation of the last frame presented (or skipped as undrawable).
    presented: u64,
    shutdown: bool,
    open: Option<(LoadedProject, OpenReply)>,
    close: bool,
    loaded: bool,
    document: Option<Document>,
    playing: bool,
    /// The position while paused; while playing, the position at `anchor`.
    position: MediaTime,
    anchor: Option<Instant>,
    duration: MediaTime,
    /// Bumped on every player change, so that the frame is redrawn.
    player_changes: u64,
    /// Follows every player change.
    audio: Arc<Player>,
}

impl State {
    fn time(&self) -> MediaTime {
        match self.anchor {
            Some(anchor) if self.playing => {
                let elapsed = i64::try_from(anchor.elapsed().as_nanos()).unwrap_or(i64::MAX);
                MediaTime::from_nanos(self.position.as_nanos().saturating_add(elapsed))
            }
            _ => self.position,
        }
    }

    fn player_state(&self) -> PlayerState {
        PlayerState {
            time_ms: ms(self.time().min(self.duration)),
            duration_ms: ms(self.duration),
            playing: self.playing,
        }
    }

    fn changed(&mut self) {
        self.player_changes += 1;
        let clock = self.anchor.filter(|_| self.playing).map(|a| (self.position, a));
        self.audio
            .set(self.document.as_ref().map(|d| Arc::clone(&d.sound)), clock);
    }
}

/// The preview's state shared between the UI thread and the render thread:
/// the target to draw into, and the player.
pub struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("player", &self.state())
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Plain data: a panic elsewhere cannot leave it half-updated.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut self.lock());
        self.changed.notify_all();
        r
    }

    /// Publishes a new target and returns its generation.
    pub(super) fn request(&self, target: Target) -> u64 {
        self.update(|s| {
            if s.target != target {
                s.target = target;
                s.generation += 1;
            }
            s.generation
        })
    }

    /// Draws the same picture again: something had covered it.
    #[cfg(target_os = "linux")]
    pub(super) fn redraw(&self) {
        self.update(|s| s.generation += 1);
    }

    /// Blocks until `generation` has been presented, the deadline passes or
    /// the renderer shuts down. `idle` runs between short waits so that the
    /// caller can service cross-thread sent messages.
    #[cfg(windows)]
    pub(super) fn wait_presented(&self, generation: u64, timeout: Duration, mut idle: impl FnMut()) {
        const SLICE: Duration = Duration::from_millis(2);
        let deadline = Instant::now() + timeout;
        loop {
            {
                let s = self.lock();
                if s.presented >= generation || s.shutdown || !s.loaded {
                    return;
                }
                let now = Instant::now();
                if now >= deadline {
                    tracing::debug!("lock-step resize timed out");
                    return;
                }
                let (s, _) = self
                    .changed
                    .wait_timeout(s, SLICE.min(deadline - now))
                    .unwrap_or_else(PoisonError::into_inner);
                if s.presented >= generation || s.shutdown {
                    return;
                }
            }
            idle();
        }
    }

    fn mark_presented(&self, generation: u64) {
        self.update(|s| s.presented = s.presented.max(generation));
    }

    /// Loads `project` on the render thread (it owns the decoder) and waits
    /// for the outcome.
    pub fn open(&self, project: LoadedProject) -> Result<ProjectInfo, AppError> {
        let (reply, outcome) = sync_channel(1);
        self.update(|s| s.open = Some((project, reply)));
        outcome
            .recv_timeout(OPEN_TIMEOUT)
            .map_err(|_| AppError::internal("the preview did not open the project in time"))?
    }

    pub fn close(&self) {
        self.update(|s| s.close = true);
    }

    /// Closes the open project, if any, and waits until its bundle is
    /// released (its lock, its files).
    pub fn close_and_wait(&self) -> Result<(), AppError> {
        self.close();
        let (s, timeout) = self
            .changed
            .wait_timeout_while(self.lock(), CLOSE_TIMEOUT, |s| (s.close || s.loaded) && !s.shutdown)
            .unwrap_or_else(PoisonError::into_inner);
        drop(s);
        if timeout.timed_out() {
            return Err(AppError::internal("the open project did not close in time"));
        }
        Ok(())
    }

    /// Changes the open project's scene; returns what to save.
    pub fn set_appearance(&self, appearance: &Appearance) -> Result<(PathBuf, Edit), AppError> {
        self.change(|document, edit| appearance.apply(edit, document.video))
    }

    /// Changes the open project's zooms; returns what to save.
    pub fn set_zooms(&self, zooms: &[ZoomBlock]) -> Result<(PathBuf, Edit), AppError> {
        self.change(|document, edit| document.zooms.apply(zooms, edit))
    }

    /// Changes the parts of the recording that are kept; returns what to save.
    /// The playhead stays on the same moment of the recording.
    pub fn set_clips(&self, clips: &[ClipBlock]) -> Result<(PathBuf, Edit), AppError> {
        self.change(|document, edit| editing::set_clips(clips, edit, document.segment(), document.source.duration))
    }

    /// Changes the blurred areas; returns what to save.
    pub fn set_blurs(&self, blurs: &[BlurBlock]) -> Result<(PathBuf, Edit), AppError> {
        self.change(|document, edit| editing::set_blurs(blurs, edit, document.segment(), document.source.duration))
    }

    /// Changes how the sounds are mixed; returns what to save.
    pub fn set_sound(&self, sound: SoundSettings) -> Result<(PathBuf, Edit), AppError> {
        self.change(|_, edit| sound.apply(edit))
    }

    /// Changes where the webcam is; returns what to save.
    pub fn set_webcam(&self, webcam: &WebcamSettings) -> Result<(PathBuf, Edit), AppError> {
        self.change(|document, edit| webcam.apply(edit, document.segment(), document.source.duration))
    }

    /// Changes the captions; returns what to save.
    pub fn set_captions(&self, captions: &CaptionSettings) -> Result<(PathBuf, Edit), AppError> {
        self.change(|document, edit| captions.apply(edit, document.segment(), document.source.duration))
    }

    /// Makes zooms from the clicks; returns what to save and all the zooms.
    pub fn suggest_zooms(&self) -> Result<(PathBuf, Edit, Vec<ZoomBlock>), AppError> {
        let mut zooms = Vec::new();
        let (root, edit) = self.change(|document, edit| {
            document.zooms.suggest(edit);
            zooms = document.zooms.blocks(edit);
            Ok(())
        })?;
        Ok((root, edit, zooms))
    }

    /// Applies `f` to a copy of the open project's edit, which replaces it
    /// (and is drawn) if `f` succeeds.
    fn change(
        &self,
        f: impl FnOnce(&Document, &mut Edit) -> Result<(), AppError>,
    ) -> Result<(PathBuf, Edit), AppError> {
        self.update(|s| {
            let document = s.document.as_mut().ok_or_else(no_project)?;
            let mut changed = Edit::clone(&document.edit);
            f(document, &mut changed)?;
            let (new_clips, new_sound) = (
                document.edit.clips != changed.clips,
                document.edit.audio != changed.audio,
            );
            document.edit = Arc::new(changed.clone());
            let root = document.root.clone();
            let before = Arc::clone(&document.timeline);
            if new_clips {
                document.timeline = Arc::new(editing::timeline(
                    &changed,
                    document.segment(),
                    document.source.duration,
                ));
            }
            if new_clips || new_sound {
                document.sound = Arc::new(sound_of(&document.source, &changed, &document.timeline));
            }
            if new_clips {
                let after = Arc::clone(&document.timeline);
                s.position = after.to_output(before.to_source(s.time().min(s.duration)));
                s.duration = after.duration();
                if s.playing {
                    s.anchor = Some(Instant::now());
                }
            }
            s.changed();
            Ok((root, changed))
        })
    }

    /// The open bundle.
    pub fn open_root(&self) -> Result<PathBuf, AppError> {
        self.lock()
            .document
            .as_ref()
            .map(|d| d.root.clone())
            .ok_or_else(no_project)
    }

    /// The open project as it is now, for an export, and its video's size.
    pub fn export_source(&self) -> Result<(Arc<ExportSource>, Arc<Edit>, PhysicalSize), AppError> {
        self.lock()
            .document
            .as_ref()
            .map(|d| (Arc::clone(&d.source), Arc::clone(&d.edit), d.video))
            .ok_or_else(no_project)
    }

    pub fn play(&self) {
        self.update(|s| {
            if !s.loaded || s.playing {
                return;
            }
            if s.position >= s.duration {
                s.position = MediaTime::ZERO;
            }
            s.playing = true;
            s.anchor = Some(Instant::now());
            s.changed();
        });
    }

    pub fn pause(&self) {
        self.update(|s| {
            if s.playing {
                s.position = s.time().min(s.duration);
                s.playing = false;
                s.anchor = None;
                s.changed();
            }
        });
    }

    pub fn seek(&self, time_ms: f64) {
        self.update(|s| {
            if !s.loaded || !time_ms.is_finite() {
                return;
            }
            #[expect(clippy::cast_possible_truncation, reason = "clamped to the duration below")]
            let t = MediaTime::from_nanos((time_ms * 1e6).round() as i64);
            s.position = t.max(MediaTime::ZERO).min(s.duration);
            if s.playing {
                s.anchor = Some(Instant::now());
            }
            s.changed();
        });
    }

    pub fn state(&self) -> PlayerState {
        self.lock().player_state()
    }

    fn begin_shutdown(&self) {
        self.update(|s| s.shutdown = true);
    }
}

fn no_project() -> AppError {
    AppError::new(ErrorCode::SourceNotFound, "no project is open")
}

/// The child window, moved onto the render thread.
#[cfg(windows)]
#[derive(Clone, Copy)]
pub(super) struct SurfaceHandle(NonZeroIsize);

#[cfg(windows)]
impl SurfaceHandle {
    /// # Safety
    /// `hwnd` must be a valid window that outlives the renderer using it.
    pub(super) unsafe fn new(hwnd: NonZeroIsize) -> Self {
        Self(hwnd)
    }

    fn target(self) -> wgpu::SurfaceTargetUnsafe {
        use raw_window_handle::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(self.0)),
        }
    }
}

/// The child window, moved onto the render thread.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
pub(super) struct SurfaceHandle {
    connection: NonNull<std::ffi::c_void>,
    screen: i32,
    window: std::num::NonZeroU32,
}

// SAFETY: connections of XCB may be used from any thread, several at a time.
#[cfg(target_os = "linux")]
unsafe impl Send for SurfaceHandle {}

#[cfg(target_os = "linux")]
impl SurfaceHandle {
    /// # Safety
    /// `connection` must be one of XCB, and `window` a window it knows; both
    /// must outlive the renderer using them.
    pub(super) unsafe fn new(connection: NonNull<std::ffi::c_void>, screen: i32, window: u32) -> Option<Self> {
        Some(Self {
            connection,
            screen,
            window: std::num::NonZeroU32::new(window)?,
        })
    }

    fn target(self) -> wgpu::SurfaceTargetUnsafe {
        use raw_window_handle::{RawDisplayHandle, RawWindowHandle, XcbDisplayHandle, XcbWindowHandle};
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Xcb(XcbDisplayHandle::new(
                Some(self.connection),
                self.screen,
            ))),
            raw_window_handle: RawWindowHandle::Xcb(XcbWindowHandle::new(self.window)),
        }
    }
}

/// The Metal layer of the child view, moved onto the render thread.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub(super) struct SurfaceHandle(NonNull<std::ffi::c_void>);

// SAFETY: a Metal layer may be drawn into from any thread.
#[cfg(target_os = "macos")]
unsafe impl Send for SurfaceHandle {}

#[cfg(target_os = "macos")]
impl SurfaceHandle {
    /// # Safety
    /// `layer` must be a `CAMetalLayer` that outlives the renderer using it.
    pub(super) unsafe fn new(layer: NonNull<std::ffi::c_void>) -> Self {
        Self(layer)
    }

    fn target(self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(self.0.as_ptr())
    }
}

pub(super) struct Renderer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    exited: Arc<AtomicBool>,
}

impl Renderer {
    pub(super) fn spawn(handle: SurfaceHandle, app: AppHandle) -> Result<Self, AppError> {
        let audio = Arc::new(Player::spawn()?);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                target: Target::HIDDEN,
                generation: 0,
                presented: 0,
                shutdown: false,
                open: None,
                close: false,
                loaded: false,
                document: None,
                playing: false,
                position: MediaTime::ZERO,
                anchor: None,
                duration: MediaTime::ZERO,
                player_changes: 0,
                audio,
            }),
            changed: Condvar::new(),
        });
        let exited = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("preview-render".into())
            .spawn({
                let (shared, exited) = (Arc::clone(&shared), Arc::clone(&exited));
                move || {
                    RenderThread::new(handle, app).run(&shared);
                    exited.store(true, Ordering::Release);
                }
            })
            .map_err(|e| AppError::internal(format!("cannot start the preview thread: {e}")))?;
        Ok(Self {
            shared,
            thread: Some(thread),
            exited,
        })
    }

    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Stops the render thread; `idle` is pumped while waiting. A thread that
    /// does not exit within `timeout` is detached rather than joined.
    pub(super) fn shutdown(mut self, timeout: Duration, mut idle: impl FnMut()) {
        self.shared.begin_shutdown();
        let deadline = Instant::now() + timeout;
        while !self.exited.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                tracing::error!("the preview thread did not stop within {timeout:?}; detaching it");
                self.thread.take();
                return;
            }
            idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("the preview thread panicked");
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if self.thread.is_some() {
            // Only when `shutdown` was never called; never block here.
            self.shared.begin_shutdown();
        }
    }
}

/// What editing and exporting an opened project need.
struct Opened {
    zooms: zooms::Track,
    source: Arc<ExportSource>,
}

/// A project as the render thread holds it.
struct Preview {
    playback: VideoPlayback,
    webcam: Option<VideoPlayback>,
    recording: Recording,
    root: PathBuf,
    /// Keeps other processes out of the bundle while it is open.
    _lock: BundleLock,
}

impl Preview {
    fn open(project: LoadedProject) -> Result<(Self, ProjectInfo, Opened), AppError> {
        let playback = VideoPlayback::open(&project.video, AdapterRequest::Any)?;
        // Without its webcam, the recording still opens.
        let webcam = project.webcam.as_ref().and_then(|path| {
            VideoPlayback::open(path, AdapterRequest::Any)
                .inspect_err(|e| tracing::warn!("the webcam is left out: {e}"))
                .ok()
        });
        let size = playback
            .size()
            .ok_or_else(|| AppError::internal("the video has no size"))?;
        let last_frame = playback.frame_times().last().copied().unwrap_or(MediaTime::ZERO);
        let duration = project.duration.max(last_frame);
        let mapping = CaptureMapping::new(project.initial_geometry, &project.geometry, size);
        // The project file's duration is the limit of what it may contain.
        let editable = if project.duration > MediaTime::ZERO {
            project.duration
        } else {
            duration
        };
        let zooms = zooms::Track::new(project.segment, editable, &project.events, &mapping);
        let info = ProjectInfo {
            path: project.root.display().to_string(),
            title: project.title.clone(),
            created_at: project.created_at.clone(),
            source: project.source.clone(),
            source_kind: project.source_kind,
            duration_ms: ms(editable),
            width: size.width,
            height: size.height,
            fps: project.fps,
            recovered: project.recovered,
            hardware_decoding: playback.hardware_decoding().unwrap_or(false),
            events: crate::events::with_typing(
                crate::events::timeline(&project.events, |e| {
                    mapping.to_video(e.time, f64::from(e.x), f64::from(e.y)).inside
                }),
                &zooms::typing_in(&project.events, &mapping),
            ),
            clips: editing::clips(&project.edit, project.segment, editable),
            zooms: zooms.blocks(&project.edit),
            blurs: editing::blurs(&project.edit, project.segment),
            appearance: Appearance::of(&project.edit),
            has_system_sound: project.sounds.system.is_some(),
            has_microphone: project.sounds.microphone.is_some(),
            sound: SoundSettings::of(&project.edit),
            has_webcam: webcam.is_some(),
            webcam: WebcamSettings::of(&project.edit, project.segment),
            captions: CaptionSettings::of(&project.edit, project.segment),
        };
        let source = Arc::new(ExportSource {
            root: project.root.clone(),
            video: project.video.clone(),
            webcam: project.webcam.clone().filter(|_| webcam.is_some()),
            segment: project.segment,
            duration: editable,
            initial_geometry: project.initial_geometry,
            geometry: project.geometry.clone(),
            events: Arc::from(project.events.as_slice()),
            cursors: project.cursors.clone(),
            sounds: project.sounds.clone(),
        });
        let cursors = CursorSet::load(&project.cursors, &project.root);
        let preview = Self {
            recording: Recording::new(project.segment, &project.events, mapping, cursors)
                .with_webcam(webcam.as_ref().and_then(VideoPlayback::size)),
            playback,
            webcam,
            root: project.root.clone(),
            _lock: project.lock,
        };
        Ok((preview, info, Opened { zooms, source }))
    }
}

/// The swapchain and what draws into it, on one GPU device.
struct Surface {
    // Drop order: the surface before the device it belongs to.
    surface: wgpu::Surface<'static>,
    compositor: Compositor,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    allocated: Option<((u32, u32), isize)>,
    gpu: Arc<GpuContext>,
}

impl Surface {
    fn new(gpu: Arc<GpuContext>, handle: SurfaceHandle) -> Result<Self, AppError> {
        // SAFETY: what it draws into outlives the render thread (see `SurfaceHandle::new`).
        let surface = unsafe { gpu.instance().create_surface_unsafe(handle.target()) }
            .map_err(|e| AppError::new(ErrorCode::Os, format!("cannot create the preview surface: {e}")))?;
        if !gpu.adapter().is_surface_supported(&surface) {
            return Err(AppError::new(
                ErrorCode::Unsupported,
                "the GPU cannot present to the preview window",
            ));
        }
        let caps = surface.get_capabilities(gpu.adapter());
        let format = caps
            .formats
            .iter()
            .map(wgpu::TextureFormat::remove_srgb_suffix)
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .ok_or_else(|| AppError::new(ErrorCode::Unsupported, "no 8-bit swapchain format"))?;
        // Drawn through an sRGB view: blending in linear light (br-render).
        let view_format = format.add_srgb_suffix();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: ALLOC_GRANULARITY,
            height: ALLOC_GRANULARITY,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode: if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
                wgpu::CompositeAlphaMode::Opaque
            } else {
                caps.alpha_modes
                    .first()
                    .copied()
                    .unwrap_or(wgpu::CompositeAlphaMode::Auto)
            },
            view_formats: vec![view_format],
            // sRGB for 8-bit formats: what the compositor produces (SDR).
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        let compositor = Compositor::new(gpu.device(), view_format)?;
        tracing::info!(
            "preview swapchain on {}: {format:?} viewed as {view_format:?}",
            gpu.info().name
        );
        Ok(Self {
            surface,
            compositor,
            config,
            view_format,
            allocated: None,
            gpu,
        })
    }

    /// Grows the swapchain to hold `target`, and shrinks it only on a
    /// monitor change or when it holds more than twice the visible area.
    /// The part of `target` the swapchain can hold: a window larger than
    /// the GPU's largest texture (possible with several monitors, or a
    /// window sized by another program) is drawn up to that size.
    fn drawable_size(&self, target: &Target) -> (u32, u32) {
        let max = self.gpu.device().limits().max_texture_dimension_2d;
        // The allocation rounds up to whole steps: keep that within the limit too.
        let max = max / ALLOC_GRANULARITY * ALLOC_GRANULARITY;
        (target.width.min(max), target.height.min(max))
    }

    fn fit(&mut self, size: (u32, u32), monitor: isize) {
        // Only Windows shows a part of a larger swapchain as it is.
        let wanted = if cfg!(windows) {
            reallocation(self.allocated, size, monitor)
        } else {
            (self.allocated != Some((size, monitor))).then_some(size)
        };
        if let Some(wanted) = wanted {
            let t = Instant::now();
            self.config.width = wanted.0;
            self.config.height = wanted.1;
            self.surface.configure(self.gpu.device(), &self.config);
            tracing::debug!(
                "preview swapchain {}x{} for {}x{} ({:.1} ms)",
                wanted.0,
                wanted.1,
                size.0,
                size.1,
                t.elapsed().as_secs_f64() * 1e3
            );
            self.allocated = Some((wanted, monitor));
        }
    }
}

/// The swapchain size to configure for a visible `size` on `monitor`, or
/// `None` to keep the current allocation: grow whenever the visible area no
/// longer fits; shrink only after a monitor change or when the allocation
/// holds more than twice the visible area. Restoring a window, or resizing it
/// within its allocation, therefore never reconfigures the swapchain.
fn reallocation(allocated: Option<((u32, u32), isize)>, size: (u32, u32), monitor: isize) -> Option<(u32, u32)> {
    let wanted = (round_up(size.0), round_up(size.1));
    let Some((current, previous_monitor)) = allocated else {
        return Some(wanted);
    };
    let fits = size.0 <= current.0 && size.1 <= current.1;
    let area = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
    let oversized = area(current) > 2 * area(size).max(1);
    let shrink = current != wanted && (previous_monitor != monitor || oversized);
    (!fits || shrink).then_some(wanted)
}

fn round_up(v: u32) -> u32 {
    v.div_ceil(ALLOC_GRANULARITY).max(1) * ALLOC_GRANULARITY
}

/// The canvas, fitted into the visible part of the swapchain and centred.
fn canvas_region(visible: (u32, u32), aspect: (u32, u32)) -> Region {
    let (vw, vh) = (f64::from(visible.0), f64::from(visible.1));
    let ratio = f64::from(aspect.0.max(1)) / f64::from(aspect.1.max(1));
    let (w, h) = if vw / vh > ratio {
        (vh * ratio, vh)
    } else {
        (vw, vw / ratio)
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "within the visible size"
    )]
    let (w, h) = (w.round().max(1.0) as u32, h.round().max(1.0) as u32);
    let (w, h) = (w.min(visible.0), h.min(visible.1));
    Region {
        x: (visible.0 - w) / 2,
        y: (visible.1 - h) / 2,
        width: w,
        height: h,
    }
}

/// Evens out the times at which frames are drawn while playing. A frame is
/// asked for a little earlier or later than the screen shows it, depending on
/// how long the previous one took; drawn at those times, a steady movement
/// would shake.
#[derive(Debug, Default)]
struct FrameClock {
    /// The last measured time, and the time drawn for it (ns).
    last: Option<(i64, i64)>,
    /// Measured time between frames, averaged over `frames`.
    period: f64,
    frames: u32,
}

impl FrameClock {
    fn next(&mut self, measured: MediaTime) -> MediaTime {
        let now = measured.as_nanos();
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "differences of a few frames"
        )]
        let drawn = match self.last {
            Some((before, drawn)) if now > before => {
                let elapsed = (now - before) as f64;
                let ahead = (now - drawn) as f64 - self.period;
                if ahead.abs() < self.period / 2.0 {
                    // Quick to learn the rhythm, then hard to disturb.
                    self.frames = self.frames.saturating_add(1);
                    let share = 1.0 / f64::from(self.frames);
                    self.period += (elapsed - self.period) * share.max(0.02);
                    drawn + (self.period + ahead * share.max(0.1)) as i64
                } else {
                    // A skipped frame, a seek, or the first frames.
                    self.period = elapsed.clamp(2e6, 50e6);
                    self.frames = 1;
                    now
                }
            }
            _ => now,
        };
        self.last = Some((now, drawn));
        MediaTime::from_nanos(drawn)
    }
}

enum Drawn {
    Presented,
    /// Nothing reached the screen this time (occluded, outdated, rebuilding).
    Skipped,
}

struct RenderThread {
    handle: SurfaceHandle,
    app: AppHandle,
    preview: Option<Preview>,
    surface: Option<Surface>,
    /// Target generation and player changes of the last frame drawn.
    drawn: (u64, u64),
    last_state: Option<(Instant, PlayerState)>,
    /// The fault already reported for the current state, to report it once.
    fault_reported: bool,
    clock: FrameClock,
}

impl RenderThread {
    fn new(handle: SurfaceHandle, app: AppHandle) -> Self {
        Self {
            handle,
            app,
            preview: None,
            surface: None,
            drawn: (u64::MAX, u64::MAX),
            last_state: None,
            fault_reported: false,
            clock: FrameClock::default(),
        }
    }

    fn run(mut self, shared: &Shared) {
        loop {
            let (open, close, target, generation, changes, time, playing, scene) = {
                let drawn = self.drawn;
                let s = shared.lock();
                let s = shared
                    .changed
                    .wait_while(s, |s| {
                        let redraw =
                            s.loaded && s.target.drawable() && (s.playing || (s.generation, s.player_changes) != drawn);
                        !s.shutdown && s.open.is_none() && !s.close && !redraw
                    })
                    .unwrap_or_else(PoisonError::into_inner);
                let mut s = s;
                if s.shutdown {
                    return;
                }
                let open = s.open.take();
                let close = std::mem::take(&mut s.close);
                // The end of the video pauses playback there.
                if s.playing && s.time() >= s.duration {
                    s.position = s.duration;
                    s.playing = false;
                    s.anchor = None;
                    s.changed();
                }
                (
                    open,
                    close,
                    s.target,
                    s.generation,
                    s.player_changes,
                    s.time().min(s.duration),
                    s.playing.then_some(s.duration),
                    s.document
                        .as_ref()
                        .map(|d| (Arc::clone(&d.edit), Arc::clone(&d.timeline))),
                )
            };

            if close {
                self.close(shared);
            }
            if let Some((project, reply)) = open {
                let outcome = self.open(shared, project);
                if reply.send(outcome).is_err() {
                    tracing::warn!("nobody waited for the project to open");
                }
                continue;
            }
            let Some((edit, timeline)) = scene.filter(|_| self.preview.is_some() && target.drawable()) else {
                self.drawn = (generation, changes);
                shared.mark_presented(generation);
                continue;
            };

            let time = if let Some(end) = playing {
                self.clock.next(time).min(end)
            } else {
                self.clock = FrameClock::default();
                time
            };
            let drawn = match self.draw(&target, timeline.to_source(time), &edit) {
                Ok(d) => {
                    self.fault_reported = false;
                    d
                }
                Err(e) => {
                    tracing::error!("preview frame failed: {e}");
                    if !std::mem::replace(&mut self.fault_reported, true)
                        && let Err(err) = (PreviewFault { error: e }).emit(&self.app)
                    {
                        tracing::warn!("could not report a preview fault: {err}");
                    }
                    Drawn::Skipped
                }
            };
            if matches!(drawn, Drawn::Presented) || self.fault_reported {
                // A failing frame is not retried until something changes.
                self.drawn = (generation, changes);
            } else {
                // Not on screen yet: try again shortly without spinning.
                std::thread::sleep(Duration::from_millis(15));
            }
            shared.mark_presented(generation);
            self.report_state(shared);
        }
    }

    fn open(&mut self, shared: &Shared, project: LoadedProject) -> Result<ProjectInfo, AppError> {
        // The previous project goes first: its lock, its decoder.
        self.close(shared);
        let (root, edit) = (project.root.clone(), Arc::new(project.edit.clone()));
        let (preview, info, opened) = Preview::open(project)?;
        let timeline = editing::timeline(&edit, opened.source.segment, opened.source.duration);
        let duration = timeline.duration();
        let document = Document {
            root,
            video: PhysicalSize::new(info.width, info.height),
            zooms: opened.zooms,
            sound: Arc::new(sound_of(&opened.source, &edit, &timeline)),
            timeline: Arc::new(timeline),
            source: opened.source,
            edit,
        };
        self.preview = Some(preview);
        self.drawn = (u64::MAX, u64::MAX);
        shared.update(|s| {
            s.loaded = true;
            s.document = Some(document);
            s.playing = false;
            s.anchor = None;
            s.position = MediaTime::ZERO;
            s.duration = duration;
            s.changed();
        });
        self.report_state(shared);
        Ok(info)
    }

    fn close(&mut self, shared: &Shared) {
        if self.preview.take().is_some() {
            tracing::info!("project closed");
            // With the project, the last users of the GPU device: about 90 MB.
            self.surface = None;
        }
        let audio = shared.update(|s| {
            s.document = None;
            s.playing = false;
            s.anchor = None;
            s.position = MediaTime::ZERO;
            s.duration = MediaTime::ZERO;
            s.changed();
            Arc::clone(&s.audio)
        });
        // Only then may the bundle be moved or deleted.
        audio.release();
        shared.update(|s| s.loaded = false);
        self.report_state(shared);
    }

    /// Sends the player state when it changed, and periodically while playing.
    fn report_state(&mut self, shared: &Shared) {
        let state = shared.state();
        let due = match self.last_state {
            None => true,
            Some((at, last)) => {
                last.playing != state.playing
                    || last.duration_ms != state.duration_ms
                    || (!state.playing && last.time_ms != state.time_ms)
                    || (state.playing && at.elapsed() >= STATE_PERIOD)
            }
        };
        if due {
            if let Err(e) = state.emit(&self.app) {
                tracing::warn!("could not send the player state: {e}");
            }
            self.last_state = Some((Instant::now(), state));
        }
    }

    /// `time` is one of the recording.
    fn draw(&mut self, target: &Target, time: MediaTime, edit: &Edit) -> Result<Drawn, AppError> {
        // A lost device must be fully released before the playback rebuilds
        // on the same adapter (one D3D12 device per adapter and process).
        if self.surface.as_ref().is_some_and(|s| s.gpu.is_lost()) {
            self.surface = None;
        }
        let Some(preview) = self.preview.as_mut() else {
            return Ok(Drawn::Skipped);
        };
        if let Some(webcam) = &mut preview.webcam {
            webcam.release_lost();
        }
        let video = preview
            .playback
            .frame_at(time)?
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(OUTPUT_FORMAT.add_srgb_suffix()),
                ..Default::default()
            });
        let gpu = Arc::clone(
            preview
                .playback
                .gpu()
                .ok_or_else(|| AppError::internal("the playback has no GPU device"))?,
        );
        if !self.surface.as_ref().is_some_and(|s| Arc::ptr_eq(&s.gpu, &gpu)) {
            self.surface = None;
            self.surface = Some(Surface::new(gpu, self.handle)?);
        }
        let Some(surface) = self.surface.as_mut() else {
            return Ok(Drawn::Skipped);
        };
        let visible = surface.drawable_size(target);
        surface.fit(visible, target.monitor);

        let frame = match surface.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated => {
                surface.allocated = None;
                return Ok(Drawn::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Ok(Drawn::Skipped),
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                self.surface = None;
                return Ok(Drawn::Skipped);
            }
        };

        let video_size = preview
            .playback
            .size()
            .ok_or_else(|| AppError::internal("the video has no size"))?;
        let aspect = edit.canvas.shown_aspect().ratio();
        let region = canvas_region(
            visible,
            aspect.unwrap_or((video_size.width.max(1), video_size.height.max(1))),
        );
        let canvas = PhysicalSize::new(region.width, region.height);
        let mut picture = preview.recording.picture(time, canvas, edit);
        if let (Some(draw), Some(playback)) = (&mut picture.extras.webcam, &mut preview.webcam) {
            draw.view = playback.linear_view_at(time, &surface.gpu)?;
        }
        let scene = Scene {
            layout: picture.layout,
            shutter: picture.shutter,
            background: &edit.canvas.background,
            video: &video,
            cursor: picture.cursor,
            clicks: &picture.clicks,
            extras: picture.extras,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(surface.view_format),
            ..Default::default()
        });
        surface.compositor.set_assets(preview.root.clone());
        surface
            .compositor
            .render_into(&surface.gpu, &view, region, CLEAR, &scene)?;
        surface.gpu.queue().present(frame);
        Ok(Drawn::Presented)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_times_are_even_and_follow_seeks() {
        const FRAME: i64 = 16_666_667;
        let mut clock = FrameClock::default();
        let mut at = |t: i64| clock.next(MediaTime::from_nanos(t)).as_nanos();
        let mut last = 0;
        for i in 0..600 {
            // Up to 3 ms early or late.
            let late = [0, 2_000_000, -3_000_000, 1_000_000, 3_000_000][usize::try_from(i % 5).unwrap()];
            let drawn = at(5_000_000 + i * FRAME + late);
            assert!((drawn - (5_000_000 + i * FRAME)).abs() < 5_000_000, "frame {i}");
            if i > 60 {
                assert!((drawn - last - FRAME).abs() < 1_000_000, "frame {i}: {}", drawn - last);
            }
            last = drawn;
        }
        // A seek is followed at once, forward and back.
        assert_eq!(at(60_000_000_000), 60_000_000_000);
        assert_eq!(at(1_000_000_000), 1_000_000_000);
    }

    #[test]
    fn canvas_is_fitted_and_centred() {
        assert_eq!(
            canvas_region((1000, 1000), (16, 9)),
            Region {
                x: 0,
                y: 218,
                width: 1000,
                height: 563
            }
        );
        assert_eq!(
            canvas_region((1920, 800), (16, 9)),
            Region {
                x: 249,
                y: 0,
                width: 1422,
                height: 800
            }
        );
        let tiny = canvas_region((1, 1), (9, 16));
        assert!(tiny.width >= 1 && tiny.height >= 1);
    }

    #[test]
    fn the_swapchain_is_reallocated_only_when_needed() {
        let first = reallocation(None, (992, 700), 1);
        assert_eq!(first, Some((1024, 768)));
        let at = |size| Some((size, 1));
        // Growing past the allocation: reallocate.
        assert_eq!(reallocation(at((1024, 768)), (1296, 900), 1), Some((1536, 1024)));
        // Shrinking a little, restoring, resizing within: keep it.
        assert_eq!(reallocation(at((1536, 1024)), (1096, 800), 1), None);
        assert_eq!(reallocation(at((1536, 1024)), (1296, 900), 1), None);
        // More than twice the visible area: shrink.
        assert_eq!(reallocation(at((1536, 1024)), (696, 500), 1), Some((768, 512)));
        // Another monitor: back to the snug size even if it fits.
        assert_eq!(reallocation(at((1536, 1024)), (1096, 800), 2), Some((1280, 1024)));
        assert_eq!(reallocation(Some(((1280, 1024), 2)), (1096, 800), 2), None);
    }

    #[test]
    fn allocation_steps() {
        assert_eq!(round_up(1), 256);
        assert_eq!(round_up(256), 256);
        assert_eq!(round_up(257), 512);
    }
}
