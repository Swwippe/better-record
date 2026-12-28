//! Commands the web UI calls. Anything that may block (file system, capture
//! set-up, decoding, a recording's bounded stop) runs on a worker thread, never
//! on the main thread, which also runs the window.

// Tauri hands command arguments over by value.
#![allow(clippy::needless_pass_by_value)]

use std::path::PathBuf;

use br_speech::model::Model;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::appearance::Saver;
use crate::captions::{CaptionJob, Captioner};
use crate::countdown::Countdown;
use crate::dto::{
    Appearance, BlurBlock, CaptionSettings, ClipBlock, ControlLabels, ExportFrameRate, ExportOptions, ExportResolution,
    Filmstrip, Library, MicrophoneSource, NewVersion, PlayerState, ProjectInfo, RecordingFinished, RecordingOptions,
    RecordingStarted, SceneAssets, ShareService, SharingAccount, SoundSettings, SoundSources, SourceRef, Sources,
    ViewportLayout, VoiceModel, WebcamBlock, WebcamSettings, WebcamSource, ZoomBlock,
};
use crate::error::AppError;
use crate::export::{ExportJob, Exporter};
use crate::preferences::Preferences;
use crate::privacy::{SearchJob, Searcher};
use crate::recording::Recorder;
use crate::sharing::Sharer;
use crate::viewport::Viewport;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

/// What Discord shows: 0 nothing, 1 open, 2 instant replay on, 3 recording.
#[tauri::command]
pub fn set_discord_presence(app: AppHandle, state: u8) {
    app.state::<crate::discord::Presence>().set(state);
}

/// Turns the background replay on (2, 4, 5 or 10 minutes) or off (0).
#[tauri::command]
pub async fn set_background_replay(app: AppHandle, minutes: u8) -> Result<bool, AppError> {
    blocking(move || app.state::<crate::recording::Background>().set(&app, minutes)).await
}

/// Displays and capturable windows.
#[tauri::command]
pub async fn list_sources() -> Result<Sources, AppError> {
    blocking(crate::sources::list).await
}

/// What a display or a window shows now, at most `width` pixels wide, as a
/// `data:` URL. It is kept nowhere. With `without_app`, this app is left out
/// of the picture of a display, as it will be out of the recording.
#[tauri::command]
pub async fn source_preview(
    app: AppHandle,
    source: SourceRef,
    width: u32,
    without_app: bool,
) -> Result<String, AppError> {
    blocking(move || {
        let _hidden = (without_app && matches!(source, SourceRef::Display { .. }))
            .then(|| crate::sources::OutOfPictures::new(&app))
            .flatten();
        crate::sources::preview(&source, width)
    })
    .await
}

/// The microphones plugged in, the default one first.
#[tauri::command]
pub async fn list_microphones() -> Result<Vec<MicrophoneSource>, AppError> {
    blocking(crate::sources::microphones).await
}

/// The webcams plugged in. Does not turn them on.
#[tauri::command]
pub async fn list_webcams() -> Result<Vec<WebcamSource>, AppError> {
    blocking(crate::sources::webcams).await
}

/// Starts recording `source` into a new bundle in the user's Videos folder,
/// after a countdown if asked. `None` when that, or the dialog of the desktop,
/// was cancelled.
#[tauri::command]
pub async fn start_recording(
    app: AppHandle,
    source: SourceRef,
    sound: SoundSources,
    webcam: Option<String>,
    options: RecordingOptions,
    labels: ControlLabels,
) -> Result<Option<RecordingStarted>, AppError> {
    blocking(move || {
        // Its GPU device and its decoder would work beside the recording.
        app.state::<Viewport>().shared().close();
        // One capture at a time.
        app.state::<crate::recording::Background>().stop();
        let Some(target) = crate::sources::choose(&source)? else {
            return Ok(None);
        };
        if options.minimize {
            minimize(&app);
        }
        let started = if options.countdown > 0 && !app.state::<Countdown>().run(&app, &source, options.countdown)? {
            Ok(None)
        } else {
            let started = app.state::<Recorder>().start(&app, target, &sound, webcam, options);
            if started.is_ok() {
                crate::pill::show(&app, &source, &labels);
            }
            started.map(Some)
        };
        if options.minimize && !matches!(started, Ok(Some(_))) {
            crate::show_main_window(&app);
        }
        started
    })
    .await
}

/// Takes the window off the screen before it is recorded.
fn minimize(app: &AppHandle) {
    const GONE_AFTER: std::time::Duration = std::time::Duration::from_millis(350);
    if let Some(window) = app.get_webview_window("main") {
        match window.minimize() {
            Ok(()) => {
                std::thread::sleep(GONE_AFTER);
                crate::webview::set_low_memory(&window, true);
            }
            Err(e) => tracing::warn!("minimizing the window: {e}"),
        }
    }
}

#[tauri::command]
pub fn cancel_countdown(app: AppHandle) {
    app.state::<Countdown>().cancel();
}

/// Stops the recording. `RecordingFinished` is also emitted.
#[tauri::command]
pub async fn stop_recording(app: AppHandle) -> Result<RecordingFinished, AppError> {
    blocking(move || app.state::<Recorder>().stop(&app)).await
}

/// Pauses the recording, or goes on.
#[tauri::command]
pub async fn set_recording_paused(app: AppHandle, paused: bool) -> Result<(), AppError> {
    blocking(move || app.state::<Recorder>().set_paused(paused)).await
}

#[tauri::command]
pub fn is_recording(app: AppHandle) -> bool {
    app.state::<Recorder>().is_recording()
}

/// Asks where the next recordings go, and shows the library of that folder.
/// `false` when cancelled.
#[tauri::command]
pub async fn choose_recordings_folder(app: AppHandle, title: String) -> Result<bool, AppError> {
    blocking(move || {
        let mut dialog = app.dialog().file().set_title(title);
        if let Ok(dir) = crate::library::recordings_dir(&app)
            && dir.is_dir()
        {
            dialog = dialog.set_directory(dir);
        }
        let Some(chosen) = dialog.blocking_pick_folder() else {
            return Ok(false);
        };
        let folder = chosen.into_path().map_err(|e| AppError::internal(e.to_string()))?;
        app.state::<Preferences>()
            .change(|v| v.recordings_folder = Some(folder))?;
        Ok(true)
    })
    .await
}

/// The keys that start and stop a recording, e.g. `Ctrl+Shift+F9`.
#[tauri::command]
pub fn record_shortcut(app: AppHandle) -> Option<String> {
    crate::shortcut::chosen(&app)
}

/// Chooses them; `None` for no shortcut.
#[tauri::command]
pub async fn set_record_shortcut(app: AppHandle, keys: Option<String>) -> Result<(), AppError> {
    blocking(move || crate::shortcut::choose(&app, keys)).await
}

/// While other keys are being chosen, until `set_record_shortcut`.
#[tauri::command]
pub async fn ignore_record_shortcut(app: AppHandle) -> Result<(), AppError> {
    blocking(move || {
        crate::shortcut::ignore(&app);
        Ok(())
    })
    .await
}

/// The keys that take a screenshot.
#[tauri::command]
pub fn screenshot_shortcut(app: AppHandle) -> Option<String> {
    crate::shortcut::chosen_screenshot(&app)
}

/// Chooses them; `None` for no shortcut.
#[tauri::command]
pub async fn set_screenshot_shortcut(app: AppHandle, keys: Option<String>) -> Result<(), AppError> {
    blocking(move || crate::shortcut::choose_screenshot(&app, keys)).await
}

/// The keys that save a replay clip.
#[tauri::command]
pub fn replay_shortcut(app: AppHandle) -> Option<String> {
    crate::shortcut::chosen_replay(&app)
}

/// Chooses them; `None` for no shortcut.
#[tauri::command]
pub async fn set_replay_shortcut(app: AppHandle, keys: Option<String>) -> Result<(), AppError> {
    blocking(move || crate::shortcut::choose_replay(&app, keys)).await
}

/// Whether the system lets the app zoom on typed text; `None` where it does
/// not ask.
#[tauri::command]
pub fn typing_allowed() -> Option<bool> {
    br_input::typing_allowed()
}

#[tauri::command]
pub fn ask_for_typing() {
    br_input::ask_for_typing();
}

/// Whether the page is drawn by the GPU (from the next start of the app).
#[tauri::command]
pub fn smooth_animations(app: AppHandle) -> bool {
    app.state::<Preferences>().get().smooth_animations
}

#[tauri::command]
pub async fn set_smooth_animations(app: AppHandle, on: bool) -> Result<(), AppError> {
    blocking(move || app.state::<Preferences>().change(|v| v.smooth_animations = on)).await
}

/// Whether the user wants Cisco's video codec. `None` where the system or the
/// graphics card has one.
#[tauri::command]
pub fn video_codec() -> Option<bool> {
    #[cfg(target_os = "linux")]
    return Some(br_codec::openh264::library::is_enabled());
    #[cfg(not(target_os = "linux"))]
    None
}

/// Turned on, it is downloaded from Cisco; turned off, it is deleted.
#[tauri::command]
pub async fn set_video_codec(on: bool) -> Result<(), AppError> {
    blocking(move || {
        #[cfg(target_os = "linux")]
        br_codec::openh264::library::set_enabled(on)?;
        #[cfg(not(target_os = "linux"))]
        let _ = on;
        Ok(())
    })
    .await
}

/// Asks for a `.brec` bundle (a folder). `None` when cancelled.
#[tauri::command]
pub async fn pick_project(app: AppHandle, title: String) -> Result<Option<String>, AppError> {
    blocking(move || {
        let mut dialog = app.dialog().file().set_title(title);
        if let Ok(dir) = crate::library::recordings_dir(&app)
            && dir.is_dir()
        {
            dialog = dialog.set_directory(dir);
        }
        Ok(dialog.blocking_pick_folder().map(|p| p.to_string()))
    })
    .await
}

/// Asks for a video and makes a recording of it. `None` if none was chosen.
#[tauri::command]
pub async fn import_video(app: AppHandle, title: String) -> Result<Option<String>, AppError> {
    blocking(move || {
        let dialog = app.dialog().file().set_title(title).add_filter("MP4", &["mp4"]);
        let Some(chosen) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let from = chosen.into_path().map_err(|e| AppError::internal(e.to_string()))?;
        let bundle = crate::recording::new_bundle_path(&app)?;
        br_engine::import_video(&from, &bundle, env!("CARGO_PKG_VERSION"))?;
        Ok(Some(bundle.to_string_lossy().into_owned()))
    })
    .await
}

/// The recordings in the recordings folder, newest first.
#[tauri::command]
pub async fn list_projects(app: AppHandle) -> Result<Library, AppError> {
    blocking(move || {
        let folder = crate::library::recordings_dir(&app)?;
        Ok(Library {
            projects: crate::library::list(&folder)?,
            folder: folder.display().to_string(),
        })
    })
    .await
}

/// A thumbnail of the recording, as a `data:` URL (cached after the first call).
#[tauri::command]
pub async fn project_thumbnail(app: AppHandle, path: String) -> Result<String, AppError> {
    blocking(move || crate::thumbnail::data_url(std::path::Path::new(&path), &crate::thumbnail::cache_dir(&app)?)).await
}

/// Renames a recording; returns its new path.
#[tauri::command]
pub async fn rename_project(path: String, title: String) -> Result<String, AppError> {
    blocking(move || crate::library::rename(std::path::Path::new(&path), &title).map(|p| p.display().to_string())).await
}

/// Moves a recording to the Recycle Bin.
#[tauri::command]
pub async fn delete_project(path: String) -> Result<(), AppError> {
    blocking(move || crate::library::delete(std::path::Path::new(&path))).await
}

/// The clips and screenshots, newest first.
#[tauri::command]
pub async fn list_media(app: AppHandle) -> Result<Vec<crate::media::MediaItem>, AppError> {
    blocking(move || crate::media::list(&app)).await
}

/// Gives a clip or a screenshot another name.
#[tauri::command]
pub async fn rename_media(app: AppHandle, path: String, name: String) -> Result<(), AppError> {
    blocking(move || crate::media::rename(&app, std::path::Path::new(&path), &name)).await
}

/// Moves a clip or a screenshot to the Recycle Bin.
#[tauri::command]
pub async fn delete_media(app: AppHandle, path: String) -> Result<(), AppError> {
    blocking(move || crate::media::delete(&app, std::path::Path::new(&path))).await
}

/// Saves a GIF made from a clip.
#[tauri::command]
pub async fn save_gif(app: AppHandle, name: String, bytes: Vec<u8>) -> Result<(), AppError> {
    blocking(move || crate::media::save_gif(&app, &name, &bytes)).await
}

/// Makes a recording of a clip, to edit; its path.
#[tauri::command]
pub async fn edit_media(app: AppHandle, path: String) -> Result<String, AppError> {
    blocking(move || {
        let bundle = crate::recording::new_bundle_path(&app)?;
        br_engine::import_video(std::path::Path::new(&path), &bundle, env!("CARGO_PKG_VERSION"))?;
        Ok(bundle.to_string_lossy().into_owned())
    })
    .await
}

/// Shows the bundle in File Explorer.
#[tauri::command]
pub fn reveal_in_folder(path: String) -> Result<(), AppError> {
    crate::library::reveal(std::path::Path::new(&path))
}

/// Google Drive without an account in the app: its page opens in the browser
/// beside the video, ready to be dropped in.
#[tauri::command]
pub fn open_google_drive(path: String) -> Result<(), AppError> {
    crate::library::reveal(std::path::Path::new(&path))?;
    open::that_detached("https://drive.google.com/drive/my-drive")
        .map_err(|e| AppError::new(br_core::ErrorCode::Os, format!("cannot open the browser: {e}")))
}

/// Opens the form for a bug on the project's page, with the version and the
/// system filled in. Nothing is sent before the user does it there.
#[tauri::command]
pub fn report_bug(app: AppHandle) -> Result<(), AppError> {
    let system = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        _ => "Linux",
    };
    let version = &app.package_info().version;
    open::that_detached(format!(
        "https://github.com/Swwippe/better-record/issues/new?template=bug.yml&system={system}&version={version}"
    ))
    .map_err(|e| AppError::new(br_core::ErrorCode::Os, format!("cannot open the browser: {e}")))
}

/// Shows where the app writes what it does, to send with a problem.
#[tauri::command]
pub fn reveal_logs() -> Result<(), AppError> {
    let dir = crate::log::dir().ok_or_else(|| AppError::internal("this computer has no folder for logs"))?;
    std::fs::create_dir_all(&dir).map_err(|e| AppError::new(br_core::ErrorCode::Io, e.to_string()))?;
    crate::library::reveal(&dir)
}

/// Opens a bundle in the preview, repairing it first if a crash left it
/// recording.
#[tauri::command]
pub async fn open_project(app: AppHandle, path: String) -> Result<ProjectInfo, AppError> {
    blocking(move || {
        // The same project may be opened again (the page was reloaded):
        // release it, and write its last change, before reading it.
        app.state::<Viewport>().shared().close_and_wait()?;
        app.state::<Saver>().flush()?;
        let project = crate::project::load(std::path::Path::new(&path))?;
        app.state::<Viewport>().shared().open(project)
    })
    .await
}

#[tauri::command]
pub fn close_project(app: AppHandle) {
    app.state::<Viewport>().shared().close();
}

/// Changes the scene of the open project: shown at the next frame, saved
/// shortly after the last change.
#[tauri::command]
pub fn set_appearance(app: AppHandle, appearance: Appearance) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_appearance(&appearance)?;
    app.state::<Saver>().save(root, edit)
}

/// Replaces the zooms of the open project (in time order); saved like the
/// scene.
#[tauri::command]
pub fn set_zooms(app: AppHandle, zooms: Vec<ZoomBlock>) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_zooms(&zooms)?;
    app.state::<Saver>().save(root, edit)
}

/// Replaces the clips of the open project: the parts of the recording that
/// are kept, in order, and their speeds.
#[tauri::command]
pub fn set_clips(app: AppHandle, clips: Vec<ClipBlock>) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_clips(&clips)?;
    app.state::<Saver>().save(root, edit)
}

/// Replaces the blurred areas of the open project.
#[tauri::command]
pub fn set_blurs(app: AppHandle, blurs: Vec<BlurBlock>) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_blurs(&blurs)?;
    app.state::<Saver>().save(root, edit)
}

/// Asks for a picture and copies it into the open project, to be used as a
/// background. Its path in the project; `None` when cancelled.
#[tauri::command]
pub async fn pick_background(app: AppHandle, title: String, pictures: String) -> Result<Option<String>, AppError> {
    blocking(move || {
        let root = app.state::<Viewport>().shared().open_root()?;
        let mut dialog = app
            .dialog()
            .file()
            .set_title(title)
            .add_filter(pictures, &["jpg", "jpeg", "png"]);
        if let Ok(dir) = app.path().picture_dir() {
            dialog = dialog.set_directory(dir);
        }
        let Some(chosen) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let from = chosen.into_path().map_err(|e| AppError::internal(e.to_string()))?;
        crate::picture::import(&from, &root).map(Some)
    })
    .await
}

/// A small copy of a picture of a project, as a `data:` URL.
#[tauri::command]
pub async fn background_sample(project: String, path: String) -> Result<String, AppError> {
    blocking(move || crate::picture::sample(std::path::Path::new(&project), &path)).await
}

/// Changes how the sounds of the open project are mixed.
#[tauri::command]
pub fn set_sound(app: AppHandle, sound: SoundSettings) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_sound(sound)?;
    app.state::<Saver>().save(root, edit)
}

/// Changes where the webcam of the open project is.
#[tauri::command]
pub fn set_webcam(app: AppHandle, webcam: WebcamSettings) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_webcam(&webcam)?;
    app.state::<Saver>().save(root, edit)
}

/// Changes the captions of the open project.
#[tauri::command]
pub fn set_captions(app: AppHandle, captions: CaptionSettings) -> Result<(), AppError> {
    let (root, edit) = app.state::<Viewport>().shared().set_captions(&captions)?;
    app.state::<Saver>().save(root, edit)
}

fn models_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    Ok(app.path().app_local_data_dir()?.join("models"))
}

/// What can recognise speech.
#[tauri::command]
pub fn voice_models(app: AppHandle) -> Result<Vec<VoiceModel>, AppError> {
    Ok(crate::captions::models(&models_dir(&app)?))
}

/// Writes down what is said in the open project, on this computer.
/// `language` is a code such as `fr`; `None` to recognise it. The lines come
/// with [`crate::dto::CaptionsFinished`].
#[tauri::command]
pub fn make_captions(app: AppHandle, precise: bool, language: Option<String>) -> Result<(), AppError> {
    let (source, _, _) = app.state::<Viewport>().shared().export_source()?;
    let sounds = &source.sounds;
    let job = CaptionJob {
        project: source.root.clone(),
        tracks: sounds.microphone.iter().chain(&sounds.system).cloned().collect(),
        model: if precise { Model::Precise } else { Model::Fast },
        models: models_dir(&app)?,
        language,
    };
    app.state::<Captioner>().start(&app, job)
}

#[tauri::command]
pub fn cancel_captions(app: AppHandle) {
    app.state::<Captioner>().cancel();
}

/// What looking for private information downloads the first time, in
/// megabytes. 0 where the system can read by itself.
#[tauri::command]
pub fn private_download() -> u32 {
    br_privacy::Reader::DOWNLOAD_MB
}

/// Looks for addresses, numbers and passwords that can be read in the open
/// project, on this computer. They come with
/// [`crate::dto::PrivacyFinished`]; nothing is changed.
#[tauri::command]
pub fn find_private(app: AppHandle) -> Result<(), AppError> {
    let (source, _, _) = app.state::<Viewport>().shared().export_source()?;
    let job = SearchJob {
        project: source.root.clone(),
        video: source.video.clone(),
        duration: source.duration,
        cuts: source
            .geometry
            .changes
            .iter()
            .filter(|c| c.cut)
            .map(|c| c.time)
            .collect(),
    };
    app.state::<Searcher>().start(&app, job)
}

#[tauri::command]
pub fn cancel_find_private(app: AppHandle) {
    app.state::<Searcher>().cancel();
}

/// Where the webcam of the open project goes, from its captions and from
/// what is done on the screen. Nothing is changed.
#[tauri::command]
pub fn suggest_webcam(app: AppHandle) -> Result<Vec<WebcamBlock>, AppError> {
    let (source, edit, _) = app.state::<Viewport>().shared().export_source()?;
    let width = source.initial_geometry.rect.width;
    Ok(crate::captions::place_webcam(
        &edit.captions.lines,
        &source.events,
        width,
        source.duration,
    ))
}

/// Makes zooms from the clicks again, keeping the user's own.
#[tauri::command]
pub fn suggest_zooms(app: AppHandle) -> Result<Vec<ZoomBlock>, AppError> {
    let (root, edit, zooms) = app.state::<Viewport>().shared().suggest_zooms()?;
    app.state::<Saver>().save(root, edit)?;
    Ok(zooms)
}

/// The wallpapers and cursors to choose from.
#[tauri::command]
pub async fn scene_assets() -> Result<SceneAssets, AppError> {
    blocking(crate::appearance::scene_assets).await
}

/// Frames of the open project for the timeline (cached after the first call).
#[tauri::command]
pub async fn project_filmstrip(app: AppHandle) -> Result<Filmstrip, AppError> {
    blocking(move || {
        let root = app.state::<Viewport>().shared().open_root()?;
        crate::thumbnail::filmstrip(&root, &crate::thumbnail::cache_dir(&app)?)
    })
    .await
}

/// Asks where to save, then exports the open project as it is now. `false`
/// when the dialog was cancelled. Progress and the end come as events.
#[tauri::command]
pub async fn start_export(app: AppHandle, title: String, options: ExportOptions) -> Result<bool, AppError> {
    blocking(move || {
        let exporter = app.state::<Exporter>();
        if exporter.is_exporting() {
            return Err(crate::export::busy());
        }
        let shared = app.state::<Viewport>().shared().clone();
        // The preview and the export would compete for the GPU.
        shared.pause();
        let (source, edit, video) = shared.export_source()?;
        let mut dialog = app
            .dialog()
            .file()
            .set_title(title)
            .set_file_name(format!("{}.mp4", crate::library::title_of(&source.root)))
            .add_filter("MP4", &["mp4"]);
        // Some Linux systems do not say where the videos are.
        let videos = app.path().video_dir().or_else(|_| crate::library::recordings_dir(&app));
        if let Ok(dir) = videos {
            dialog = dialog.set_directory(dir);
        }
        let Some(chosen) = dialog.blocking_save_file() else {
            return Ok(false);
        };
        let mut destination = chosen.into_path().map_err(|e| AppError::internal(e.to_string()))?;
        if !destination.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            // Appended, not replaced: the name may contain dots. The dialog
            // did not ask about replacing this name.
            let mut name = destination.into_os_string();
            name.push(".mp4");
            destination = name.into();
            if destination.exists() {
                return Err(AppError::new(
                    br_core::ErrorCode::Io,
                    format!("{} already exists", destination.display()),
                ));
            }
        }
        let lines = match options.resolution {
            ExportResolution::Hd => 1080,
            ExportResolution::Uhd => 2160,
        };
        let settings = br_engine::export::ExportSettings {
            size: br_engine::export::output_size(edit.canvas.shown_aspect(), video, lines),
            fps: match options.frame_rate {
                ExportFrameRate::Fps30 => 30,
                ExportFrameRate::Fps60 => 60,
            },
        };
        exporter.start(
            &app,
            ExportJob {
                source,
                edit,
                settings,
                destination,
            },
        )?;
        Ok(true)
    })
    .await
}

#[tauri::command]
pub fn cancel_export(app: AppHandle) {
    app.state::<Exporter>().cancel();
}

/// A newer version of the app, if one was published.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Option<NewVersion>, AppError> {
    crate::updates::check(&app).await
}

/// Downloads and starts the new version.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), AppError> {
    crate::updates::install(&app).await
}

/// Where videos can be sent; empty when the app was built without sharing.
#[tauri::command]
pub async fn sharing_accounts() -> Result<Vec<SharingAccount>, AppError> {
    blocking(|| Ok(crate::sharing::accounts())).await
}

/// Sends the last exported video and makes a link to it. The first time, the
/// user connects their account in the browser, which then shows `done`.
#[tauri::command]
pub fn share_export(app: AppHandle, service: ShareService, done: String) -> Result<(), AppError> {
    let video = app
        .state::<Exporter>()
        .last()
        .ok_or_else(|| AppError::internal("there is no exported video"))?;
    app.state::<Sharer>().start(&app, service, video, done)
}

#[tauri::command]
pub fn cancel_share(app: AppHandle) {
    app.state::<Sharer>().cancel();
}

#[tauri::command]
pub async fn disconnect_account(service: ShareService) -> Result<(), AppError> {
    blocking(move || crate::sharing::disconnect(service)).await
}

#[tauri::command]
pub fn player_play(app: AppHandle) {
    app.state::<Viewport>().shared().play();
}

#[tauri::command]
pub fn player_pause(app: AppHandle) {
    app.state::<Viewport>().shared().pause();
}

/// Moves the playhead to `time_ms` of the edited video (clamped to it).
#[tauri::command]
pub fn player_seek(app: AppHandle, time_ms: f64) {
    app.state::<Viewport>().shared().seek(time_ms);
}

#[tauri::command]
pub fn player_state(app: AppHandle) -> PlayerState {
    app.state::<Viewport>().shared().state()
}

/// Where the native preview goes, and whether it is shown.
#[tauri::command]
pub fn set_viewport_layout(app: AppHandle, layout: ViewportLayout) -> Result<(), AppError> {
    app.state::<Viewport>().set_layout(&app, layout)
}
