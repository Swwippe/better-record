//! New versions of the app, from the project's releases on GitHub. Each is
//! signed: one that was not made by the project's own key is refused.

use std::time::{Duration, Instant};

use br_core::ErrorCode;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterExt};
use tauri_specta::Event;

use crate::countdown::Countdown;
use crate::dto::{NewVersion, UpdateProgress};
use crate::error::AppError;
use crate::export::Exporter;
use crate::recording::Recorder;

const PROGRESS_PERIOD: Duration = Duration::from_millis(150);
const PATIENCE: Duration = Duration::from_secs(20);

fn failed(e: &Error) -> AppError {
    AppError::new(ErrorCode::Io, format!("the update failed: {e}"))
}

async fn find(app: &AppHandle) -> Result<Option<Update>, AppError> {
    // On Windows the installer closes the app itself.
    let closing = app.clone();
    let updater = app
        .updater_builder()
        .timeout(PATIENCE)
        .on_before_exit(move || crate::close_down(&closing))
        .build()
        .map_err(|e| failed(&e))?;
    match updater.check().await {
        Ok(update) => Ok(update),
        // Nothing was published yet, or not for this system.
        Err(Error::ReleaseNotFound | Error::TargetNotFound(_) | Error::TargetsNotFound(_)) => Ok(None),
        Err(e) => Err(failed(&e)),
    }
}

pub async fn check(app: &AppHandle) -> Result<Option<NewVersion>, AppError> {
    let update = find(app).await?;
    Ok(update.map(|u| NewVersion { version: u.version }))
}

fn is_free(app: &AppHandle) -> Result<(), AppError> {
    let busy = app.state::<Recorder>().is_recording()
        || app.state::<Countdown>().is_running()
        || app.state::<Exporter>().is_exporting();
    if busy {
        return Err(AppError::internal("wait for the end of the recording or the export"));
    }
    Ok(())
}

/// Downloads the new version, puts it in place and starts it.
pub async fn install(app: &AppHandle) -> Result<(), AppError> {
    is_free(app)?;
    let Some(mut update) = find(app).await? else {
        return Ok(());
    };
    // That was for the answer: the file may take much longer.
    update.timeout = None;
    let (mut received, mut told) = (0, Instant::now());
    let bytes = update
        .download(
            |chunk, total| {
                received += chunk as u64;
                if told.elapsed() < PROGRESS_PERIOD {
                    return;
                }
                told = Instant::now();
                let percent = total.map_or(0, |total| received.min(total) * 100 / total.max(1));
                let progress = UpdateProgress {
                    percent: u32::try_from(percent).unwrap_or(100),
                };
                if let Err(e) = progress.emit(app) {
                    tracing::warn!("could not send the progress of the update: {e}");
                }
            },
            || {},
        )
        .await
        .map_err(|e| failed(&e))?;
    // A recording may have begun meanwhile.
    is_free(app)?;
    tracing::info!("updating to {}", update.version);
    update.install(bytes).map_err(|e| failed(&e))?;
    crate::close_down(app);
    app.restart()
}
