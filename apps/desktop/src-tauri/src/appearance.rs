//! The scene settings the editor changes (background, frame, cursor size),
//! and the thread that saves them.
//!
//! The renderer shows a change at the next frame; the write to
//! `project.json` waits until changes pause, so that dragging a slider does
//! not write a file per pixel.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

use br_core::{ErrorCode, PhysicalSize};
use br_project::schema::{Aspect, Background, ClickEffect, CursorPack, Edit, Fit, Follow, GradientStop, OutputFormat};
use br_project::tracks::CursorKind;
use br_project::{Bundle, BundlePath, Color};
use br_render::cursor_art::VectorCursor;

use crate::dto::{
    Appearance, CameraFollow, ClickAnimation, CursorPackName, CursorSample, SceneAspect, SceneAssets, SceneBackground,
    SceneStop,
};
use crate::error::AppError;

/// The renderer's limit (`br-render`), and the schema's minimum.
const STOPS: std::ops::RangeInclusive<usize> = 2..=8;

fn per_mille(v: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=1000"
    )]
    let v = (v * 1000.0).round().clamp(0.0, 1000.0) as u32;
    v
}

fn percent(v: f64) -> u32 {
    (per_mille(v) + 5) / 10
}

fn from_percent(name: &str, value: u32) -> Result<f64, AppError> {
    if value > 100 {
        return Err(invalid(&format!("{name} is out of range ({value} > 100)")));
    }
    Ok(f64::from(value) / 100.0)
}

fn fraction(name: &str, value: u32, max: u32) -> Result<f64, AppError> {
    if value > max {
        return Err(invalid(&format!("{name} is out of range ({value} > {max})")));
    }
    Ok(f64::from(value) / 1000.0)
}

fn invalid(message: &str) -> AppError {
    AppError::new(ErrorCode::InvalidData, message)
}

fn color(hex: &str) -> Result<Color, AppError> {
    hex.parse::<Color>().map_err(|e| invalid(&e.to_string()))
}

macro_rules! same_variants {
    ($a:ty, $b:ty: $($variant:ident),*) => {
        impl From<$a> for $b {
            fn from(v: $a) -> Self {
                match v { $(<$a>::$variant => Self::$variant),* }
            }
        }
        impl From<$b> for $a {
            fn from(v: $b) -> Self {
                match v { $(<$b>::$variant => Self::$variant),* }
            }
        }
    };
}

same_variants!(Aspect, SceneAspect: Source, Landscape, Square, Portrait);
same_variants!(ClickEffect, ClickAnimation: None, Press, Ring, Ripple, Pulse, Tilt);
same_variants!(Follow, CameraFollow: Natural, Centered);
same_variants!(
    CursorPack, CursorPackName:
    Graphite, Snow, Bubble, Cloud, Iris, Sunset, Ocean, Mint, Candy, Gold, Glass, Neon, System
);

/// How long the pointer must be unused before it is hidden, when a project
/// does not say.
const HIDE_AFTER_MS: u32 = 2000;

/// Side of the design box of the sample cursors, in pixels.
const SAMPLE_SIZE: u32 = 64;

/// The wallpapers, and samples of the cursor packs.
pub fn scene_assets() -> Result<SceneAssets, AppError> {
    let sample = |pack, kind| {
        let art = VectorCursor::standard(kind, pack).ok_or_else(|| AppError::internal("no such cursor"))?;
        let png = art.raster(SAMPLE_SIZE).to_png()?;
        Ok::<_, AppError>(format!("data:image/png;base64,{}", crate::thumbnail::base64(&png)))
    };
    Ok(SceneAssets {
        wallpapers: br_render::wallpapers::names().map(Into::into).collect(),
        cursors: CursorPack::ALL
            .into_iter()
            .filter(|p| *p != CursorPack::System)
            .map(|pack| {
                Ok(CursorSample {
                    pack: pack.into(),
                    arrow: sample(pack, CursorKind::Arrow)?,
                    pointer: sample(pack, CursorKind::Pointer)?,
                })
            })
            .collect::<Result<_, AppError>>()?,
    })
}

/// The output size of a canvas of shape `aspect` for a recording of size
/// `video`: even, as 4:2:0 video needs.
fn output_size(aspect: Aspect, video: PhysicalSize) -> (u32, u32) {
    let even = |v: u32| v.clamp(16, 8192) & !1;
    match aspect {
        Aspect::Landscape => (1920, 1080),
        Aspect::Square => (1080, 1080),
        Aspect::Portrait => (1080, 1920),
        Aspect::Source => (even(video.width), even(video.height)),
    }
}

impl Appearance {
    pub fn of(edit: &Edit) -> Self {
        let frame = &edit.canvas.frame;
        Self {
            aspect: edit.canvas.aspect.into(),
            cover: edit.canvas.fit == Fit::Cover,
            screen_only: edit.canvas.screen_only,
            background: match &edit.canvas.background {
                Background::Solid { color } => SceneBackground::Solid {
                    color: color.to_string(),
                },
                Background::Wallpaper { name } => SceneBackground::Wallpaper { name: name.clone() },
                Background::Image { path } => SceneBackground::Image {
                    path: path.as_str().to_owned(),
                },
                Background::LinearGradient { stops, angle_deg } => SceneBackground::Gradient {
                    stops: stops
                        .iter()
                        .map(|s| SceneStop {
                            color: s.color.to_string(),
                            position: per_mille(s.position),
                        })
                        .collect(),
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "0..360 after rem_euclid"
                    )]
                    angle: angle_deg.rem_euclid(360.0).round() as u32 % 360,
                },
            },
            padding: per_mille(frame.padding),
            corner_radius: per_mille(frame.corner_radius),
            shadow_opacity: per_mille(frame.shadow.opacity),
            shadow_blur: per_mille(frame.shadow.sigma),
            cursor_pack: edit.cursor.pack.into(),
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the schema's range"
            )]
            cursor_size: (edit.cursor.scale * 100.0).round().clamp(25.0, 800.0) as u32,
            cursor_smoothing: percent(edit.cursor.smoothing),
            cursor_auto_hide: edit.cursor.hide_when_idle_ms.is_some(),
            cursor_motion_blur: percent(edit.cursor.motion_blur),
            click_effect: edit.cursor.click_effect.into(),
            cursor_lean: percent(edit.cursor.lean),
            close_text: edit.camera.close_text,
            show_shortcuts: edit.shortcuts.show,
            hidden_shortcuts: edit.shortcuts.hidden_ms.clone(),
            show_drawings: edit.drawings.show,
            drawing_color: edit.drawings.color.to_string(),
            follow: edit.camera.follow.into(),
            tilt: percent(frame.tilt),
            motion_blur: percent(frame.motion_blur),
        }
    }

    /// Writes these settings into `edit`, leaving everything else alone.
    /// `edit` is unchanged on error. `video` is the recording's size.
    pub fn apply(&self, edit: &mut Edit, video: PhysicalSize) -> Result<(), AppError> {
        let background = match &self.background {
            SceneBackground::Solid { color: c } => Background::Solid { color: color(c)? },
            SceneBackground::Wallpaper { name } => {
                if !br_render::wallpapers::names().any(|n| n == name) {
                    return Err(invalid("there is no such wallpaper"));
                }
                Background::Wallpaper { name: name.clone() }
            }
            SceneBackground::Image { path } => Background::Image {
                path: BundlePath::new(path.as_str())
                    .map_err(|_| invalid("the picture is not a file of the project"))?,
            },
            SceneBackground::Gradient { stops, angle } => {
                if !STOPS.contains(&stops.len()) {
                    return Err(invalid("a gradient has 2 to 8 colours"));
                }
                if !stops.is_sorted_by_key(|s| s.position) {
                    return Err(invalid("gradient positions must increase"));
                }
                Background::LinearGradient {
                    stops: stops
                        .iter()
                        .map(|s| {
                            Ok(GradientStop {
                                color: color(&s.color)?,
                                position: fraction("a gradient position", s.position, 1000)?,
                            })
                        })
                        .collect::<Result<_, AppError>>()?,
                    angle_deg: f64::from(angle % 360),
                }
            }
        };
        let padding = fraction("the padding", self.padding, 450)?;
        let corner_radius = fraction("the corner radius", self.corner_radius, 500)?;
        let opacity = fraction("the shadow", self.shadow_opacity, 1000)?;
        let sigma = fraction("the shadow blur", self.shadow_blur, 500)?;
        if !(25..=800).contains(&self.cursor_size) {
            return Err(invalid("the cursor size is out of range"));
        }
        let smoothing = from_percent("the cursor smoothing", self.cursor_smoothing)?;
        let cursor_blur = from_percent("the cursor's motion blur", self.cursor_motion_blur)?;
        let tilt = from_percent("the tilt", self.tilt)?;
        let motion_blur = from_percent("the motion blur", self.motion_blur)?;
        let drawing_color = color(&self.drawing_color)?;
        let lean = from_percent("the cursor's lean", self.cursor_lean)?;

        let aspect = Aspect::from(self.aspect);
        if aspect != edit.canvas.aspect {
            let (width, height) = output_size(aspect, video);
            edit.canvas.aspect = aspect;
            edit.canvas.output = OutputFormat {
                width,
                height,
                ..edit.canvas.output
            };
        }
        edit.canvas.background = background;
        edit.canvas.fit = if self.cover { Fit::Cover } else { Fit::Contain };
        edit.canvas.screen_only = self.screen_only;
        edit.canvas.frame.padding = padding;
        edit.canvas.frame.corner_radius = corner_radius;
        edit.canvas.frame.shadow.opacity = opacity;
        edit.canvas.frame.shadow.sigma = sigma;
        edit.cursor.pack = self.cursor_pack.into();
        edit.cursor.scale = f64::from(self.cursor_size) / 100.0;
        edit.canvas.frame.tilt = tilt;
        edit.canvas.frame.motion_blur = motion_blur;
        edit.cursor.smoothing = smoothing;
        edit.cursor.motion_blur = cursor_blur;
        edit.cursor.click_effect = self.click_effect.into();
        edit.cursor.lean = lean;
        edit.camera.follow = self.follow.into();
        edit.camera.close_text = self.close_text;
        edit.drawings.show = self.show_drawings;
        edit.drawings.color = drawing_color;
        edit.shortcuts.show = self.show_shortcuts;
        edit.shortcuts.hidden_ms.clone_from(&self.hidden_shortcuts);
        edit.cursor.hide_when_idle_ms = self
            .cursor_auto_hide
            .then(|| edit.cursor.hide_when_idle_ms.unwrap_or(HIDE_AFTER_MS));
        Ok(())
    }
}

/// Replaces the edit of the bundle at `root` (atomic write).
pub fn save_edit(root: &Path, edit: Edit) -> Result<(), AppError> {
    let (bundle, mut project) = Bundle::open(root)?;
    project.edit = edit;
    Ok(bundle.write_project(&project)?)
}

enum Message {
    Save(PathBuf, Box<Edit>),
    /// Write what is pending now, then reply.
    Flush(SyncSender<()>),
}

/// Saves edits on its own thread once they have been quiet for a moment.
/// Dropping it writes what is pending.
#[derive(Debug)]
pub struct Saver {
    sender: Option<Sender<Message>>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    pub fn spawn(quiet: Duration, on_error: impl Fn(AppError) + Send + 'static) -> Result<Self, AppError> {
        let (sender, messages) = channel();
        let thread = std::thread::Builder::new()
            .name("project-save".into())
            .spawn(move || run(&messages, quiet, &on_error))
            .map_err(|e| AppError::internal(format!("cannot start the save thread: {e}")))?;
        Ok(Self {
            sender: Some(sender),
            thread: Some(thread),
        })
    }

    fn send(&self, message: Message) -> Result<(), AppError> {
        self.sender
            .as_ref()
            .and_then(|s| s.send(message).ok())
            .ok_or_else(|| AppError::internal("the save thread stopped"))
    }

    /// Never blocks on the disk.
    pub fn save(&self, root: PathBuf, edit: Edit) -> Result<(), AppError> {
        self.send(Message::Save(root, Box::new(edit)))
    }

    /// Returns once everything passed to `save` before is on disk.
    pub fn flush(&self) -> Result<(), AppError> {
        let (done, wait) = sync_channel(1);
        self.send(Message::Flush(done))?;
        wait.recv().map_err(|_| AppError::internal("the save thread stopped"))
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("the save thread panicked");
        }
    }
}

fn run(messages: &Receiver<Message>, quiet: Duration, on_error: &impl Fn(AppError)) {
    let mut pending: Option<(PathBuf, Box<Edit>)> = None;
    let write = |pending: &mut Option<(PathBuf, Box<Edit>)>| {
        if let Some((root, edit)) = pending.take()
            && let Err(e) = save_edit(&root, *edit)
        {
            tracing::error!("saving {}: {e}", root.display());
            on_error(e);
        }
    };
    loop {
        let message = if pending.is_some() {
            messages.recv_timeout(quiet)
        } else {
            messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match message {
            Ok(Message::Save(root, edit)) => {
                if pending.as_ref().is_some_and(|(r, _)| *r != root) {
                    write(&mut pending);
                }
                pending = Some((root, edit));
            }
            Ok(Message::Flush(done)) => {
                write(&mut pending);
                let _ = done.send(());
            }
            Err(RecvTimeoutError::Timeout) => write(&mut pending),
            Err(RecvTimeoutError::Disconnected) => {
                write(&mut pending);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use br_project::schema::Project;

    const VIDEO: PhysicalSize = PhysicalSize::new(707, 453);

    #[test]
    fn the_default_edit_round_trips() {
        let edit = Edit::default();
        let mut back = edit.clone();
        Appearance::of(&edit).apply(&mut back, VIDEO).unwrap();
        assert_eq!(back, edit);
    }

    #[test]
    fn the_limits_are_accepted_by_the_schema() {
        let mut project = Project::new("test");
        for (value, size, aspect) in [
            (0, 25, SceneAspect::Source),
            (u32::MAX, 800, SceneAspect::Square),
            (0, 100, SceneAspect::Portrait),
            (0, 100, SceneAspect::Landscape),
        ] {
            let appearance = Appearance {
                aspect,
                background: SceneBackground::Gradient {
                    stops: vec![
                        SceneStop {
                            color: "#000000".into(),
                            position: 0,
                        },
                        SceneStop {
                            color: "#FFFFFF".into(),
                            position: 1000,
                        },
                    ],
                    angle: 359,
                },
                padding: value.min(450),
                corner_radius: value.min(500),
                shadow_opacity: value.min(1000),
                shadow_blur: value.min(500),
                cursor_pack: CursorPackName::Neon,
                cursor_size: size,
                cursor_smoothing: value.min(100),
                cursor_auto_hide: value == 0,
                cursor_motion_blur: value.min(100),
                click_effect: ClickAnimation::Tilt,
                follow: CameraFollow::Centered,
                tilt: value.min(100),
                motion_blur: value.min(100),
                close_text: value == 0,
                cover: value == 0,
                screen_only: true,
                cursor_lean: value.min(100),
                show_shortcuts: value == 0,
                hidden_shortcuts: vec![value],
                show_drawings: value == 0,
                drawing_color: "#FF3B5C".into(),
            };
            appearance.apply(&mut project.edit, VIDEO).unwrap();
            project.validate().unwrap();
        }
    }

    #[test]
    fn every_asset_can_be_chosen_and_has_a_preview() {
        let assets = scene_assets().unwrap();
        let previews = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/assets/wallpapers");
        let mut files: Vec<String> = std::fs::read_dir(&previews)
            .unwrap()
            .map(|f| f.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        let mut names = assets.wallpapers.clone();
        files.sort();
        names.sort();
        assert_eq!(
            files,
            names,
            "run tools/wallpapers/generate.py for {}",
            previews.display()
        );

        assert_eq!(assets.cursors.len(), CursorPack::ALL.len() - 1);
        let mut project = Project::new("test");
        for (name, cursor) in names.iter().zip(assets.cursors.iter().cycle()) {
            let chosen = Appearance {
                background: SceneBackground::Wallpaper { name: name.clone() },
                cursor_pack: cursor.pack,
                ..Appearance::of(&project.edit)
            };
            chosen.apply(&mut project.edit, VIDEO).unwrap();
            project.validate().unwrap();
            assert_eq!(Appearance::of(&project.edit), chosen);
        }
    }

    #[test]
    fn invalid_settings_change_nothing() {
        let good = Appearance::of(&Edit::default());
        let stop = |position| SceneStop {
            color: "#102030".into(),
            position,
        };
        let gradient = |stops| SceneBackground::Gradient { stops, angle: 0 };
        let bad = [
            Appearance {
                padding: 451,
                ..good.clone()
            },
            Appearance {
                tilt: 101,
                ..good.clone()
            },
            Appearance {
                cursor_size: 801,
                ..good.clone()
            },
            Appearance {
                background: SceneBackground::Solid { color: "red".into() },
                ..good.clone()
            },
            Appearance {
                background: SceneBackground::Wallpaper { name: "nope".into() },
                ..good.clone()
            },
            Appearance {
                background: gradient(vec![stop(0)]),
                ..good.clone()
            },
            Appearance {
                background: gradient(vec![stop(500), stop(100)]),
                ..good
            },
        ];
        for appearance in bad {
            let mut edit = Edit::default();
            assert!(appearance.apply(&mut edit, VIDEO).is_err(), "{appearance:?}");
            assert_eq!(edit, Edit::default());
        }
    }
}
