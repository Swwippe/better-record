//! The keys that start and stop a recording from anywhere.

use br_core::ErrorCode;
use br_input::Chord;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_specta::Event;

use crate::countdown::Countdown;
use crate::dto::RecordShortcutPressed;
use crate::error::AppError;
use crate::preferences::Preferences;
use crate::recording::Recorder;

/// Until another one is chosen.
pub const DEFAULT: &str = "Ctrl+Shift+F9";
/// The one that saves a replay clip.
pub const REPLAY_DEFAULT: &str = "Alt+F10";
/// The one that takes a screenshot.
pub const SCREENSHOT_DEFAULT: &str = "F7";

/// Listens to the chosen keys. The app works without them: another one may
/// already have taken them.
pub fn start(app: &AppHandle) {
    if let Some(keys) = chosen(app)
        && let Err(e) = listen(app, &keys)
    {
        tracing::warn!("the recording shortcut {keys} does not work: {e:?}");
    }
    crate::clips::watch(app);
    if let Some(keys) = chosen_screenshot(app)
        && let Err(e) = listen_screenshot(app, &keys)
    {
        tracing::warn!("the screenshot shortcut {keys} does not work: {e:?}");
    }
    if let Some(keys) = chosen_replay(app)
        && let Err(e) = listen_replay(app, &keys)
    {
        tracing::warn!("the replay shortcut {keys} does not work: {e:?}");
    }
}

/// The keys that save a replay clip, if there are some.
pub fn chosen_replay(app: &AppHandle) -> Option<String> {
    let keys = app.state::<Preferences>().get().replay_shortcut;
    (!keys.is_empty()).then_some(keys)
}

fn listen_replay(app: &AppHandle, keys: &str) -> Result<(), AppError> {
    let shortcut = parse(keys)?;
    app.global_shortcut()
        .on_shortcut(shortcut, |_, _, event| {
            if event.state == ShortcutState::Pressed {
                tracing::info!("replay: shortcut pressed");
                br_engine::save_clip_now(crate::clips::name());
            }
        })
        .map_err(|e| {
            tracing::info!("{keys}: {e}");
            AppError::new(ErrorCode::Unsupported, "another app already uses this shortcut")
        })
}

/// Chooses other keys for replay clips, or none.
pub fn choose_replay(app: &AppHandle, keys: Option<String>) -> Result<(), AppError> {
    let keys = keys.unwrap_or_default();
    ignore(app);
    let taken = if keys.is_empty() {
        Ok(())
    } else {
        listen_replay(app, &keys)
    };
    let kept = taken.and_then(|()| app.state::<Preferences>().change(|v| v.replay_shortcut = keys));
    // Listen again to both, as they now are.
    ignore(app);
    start(app);
    kept
}

/// The keys that take a screenshot, if there are some.
pub fn chosen_screenshot(app: &AppHandle) -> Option<String> {
    let keys = app.state::<Preferences>().get().screenshot_shortcut;
    (!keys.is_empty()).then_some(keys)
}

fn listen_screenshot(app: &AppHandle, keys: &str) -> Result<(), AppError> {
    let shortcut = parse(keys)?;
    app.global_shortcut()
        .on_shortcut(shortcut, |app, _, event| {
            if event.state == ShortcutState::Pressed {
                crate::screenshot::take(app);
            }
        })
        .map_err(|e| {
            tracing::info!("{keys}: {e}");
            AppError::new(ErrorCode::Unsupported, "another app already uses this shortcut")
        })
}

/// Chooses other keys for screenshots, or none.
pub fn choose_screenshot(app: &AppHandle, keys: Option<String>) -> Result<(), AppError> {
    let keys = keys.unwrap_or_default();
    ignore(app);
    let taken = if keys.is_empty() {
        Ok(())
    } else {
        listen_screenshot(app, &keys)
    };
    let kept = taken.and_then(|()| app.state::<Preferences>().change(|v| v.screenshot_shortcut = keys));
    // Listen again to all of them, as they now are.
    ignore(app);
    start(app);
    kept
}

/// The keys in use, if there are some.
pub fn chosen(app: &AppHandle) -> Option<String> {
    let keys = app.state::<Preferences>().get().record_shortcut;
    (!keys.is_empty()).then_some(keys)
}

/// What a recording leaves out: these keys are for the app.
pub fn chord(app: &AppHandle) -> Option<Chord> {
    let shortcut = parse(&chosen(app)?).ok()?;
    let held = |m: Modifiers| shortcut.mods.contains(m);
    Some(Chord {
        ctrl: held(Modifiers::CONTROL),
        shift: held(Modifiers::SHIFT),
        alt: held(Modifiers::ALT),
        meta: held(Modifiers::META) || held(Modifiers::SUPER),
        key: hid(&shortcut.key.to_string())?,
    })
}

/// Chooses other keys, or none. The previous ones stay when they cannot be
/// used.
pub fn choose(app: &AppHandle, keys: Option<String>) -> Result<(), AppError> {
    let keys = keys.unwrap_or_default();
    ignore(app);
    if !keys.is_empty()
        && let Err(e) = listen(app, &keys)
    {
        start(app);
        return Err(e);
    }
    let kept = app.state::<Preferences>().change(|v| v.record_shortcut = keys);
    ignore(app);
    start(app);
    kept
}

/// Stops listening, while other keys are being chosen.
pub fn ignore(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    app.state::<desktop::Shared>().forget();
    if let Err(e) = app.global_shortcut().unregister_all() {
        tracing::warn!("releasing the recording shortcut: {e}");
    }
}

fn parse(keys: &str) -> Result<Shortcut, AppError> {
    let invalid = |detail: &str| AppError::new(ErrorCode::InvalidData, format!("{keys}: {detail}"));
    let shortcut: Shortcut = keys.parse().map_err(|_| invalid("not a shortcut"))?;
    // Alone, a key that types would be taken from every other app.
    let alone = (shortcut.mods - Modifiers::SHIFT).is_empty();
    if alone && !is_function_key(shortcut.key) {
        return Err(invalid("a shortcut needs Ctrl, Alt or a function key"));
    }
    Ok(shortcut)
}

fn listen(app: &AppHandle, keys: &str) -> Result<(), AppError> {
    let shortcut = parse(keys)?;
    #[cfg(target_os = "linux")]
    if br_capture::portal::is_needed() {
        desktop::listen(app, &shortcut);
        return Ok(());
    }
    app.global_shortcut()
        .on_shortcut(shortcut, |app, _, event| {
            if event.state == ShortcutState::Pressed {
                let app = app.clone();
                // Stopping a recording takes a moment: not on the main thread.
                let pressed = std::thread::Builder::new()
                    .name("record-shortcut".into())
                    .spawn(move || pressed(&app));
                if let Err(e) = pressed {
                    tracing::error!("the recording shortcut: {e}");
                }
            }
        })
        .map_err(|e| {
            tracing::info!("{keys}: {e}");
            AppError::new(ErrorCode::Unsupported, "another app already uses this shortcut")
        })
}

fn pressed(app: &AppHandle) {
    let countdown = app.state::<Countdown>();
    let recorder = app.state::<Recorder>();
    if countdown.is_running() {
        countdown.cancel();
    } else if recorder.is_recording() {
        // The end is reported by its event.
        if let Err(e) = recorder.stop(app) {
            tracing::warn!("stopping with the shortcut: {e:?}");
        }
    } else if let Err(e) = RecordShortcutPressed.emit(app) {
        // The page knows what to record.
        tracing::warn!("starting with the shortcut: {e}");
    }
}

fn is_function_key(key: Code) -> bool {
    let name = key.to_string();
    name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok())
}

/// The USB HID usage of a key, as `input.bin` has it; of those that a
/// shortcut is likely to use.
fn hid(name: &str) -> Option<i32> {
    let number = |n: &str| n.parse::<i32>().ok();
    if let Some(letter) = name.strip_prefix("Key").and_then(|k| k.bytes().next()) {
        return letter.is_ascii_uppercase().then(|| i32::from(letter - b'A') + 0x04);
    }
    if let Some(digit) = name.strip_prefix("Digit").and_then(number) {
        return Some(if digit == 0 { 0x27 } else { digit - 1 + 0x1E });
    }
    if let Some(n) = name.strip_prefix('F').and_then(number) {
        return match n {
            1..=12 => Some(n - 1 + 0x3A),
            13..=24 => Some(n - 13 + 0x68),
            _ => None,
        };
    }
    Some(match name {
        "Space" => 0x2C,
        "PrintScreen" => 0x46,
        "ScrollLock" => 0x47,
        "Pause" => 0x48,
        "Insert" => 0x49,
        "Home" => 0x4A,
        "PageUp" => 0x4B,
        "Delete" => 0x4C,
        "End" => 0x4D,
        "PageDown" => 0x4E,
        _ => return None,
    })
}

/// Under Wayland, the desktop listens to the keys and tells the app.
#[cfg(target_os = "linux")]
pub mod desktop {
    use std::sync::{Mutex, PoisonError};

    use br_capture::portal::DesktopShortcut;
    use tauri::{AppHandle, Manager};
    use tauri_plugin_global_shortcut::{Modifiers, Shortcut};

    #[derive(Debug, Default)]
    struct Kept {
        /// Counts the choices: an answer to an older one is not kept.
        choice: u64,
        shortcut: Option<DesktopShortcut>,
    }

    /// The shortcut in use, if the desktop gave one.
    #[derive(Debug, Default)]
    pub struct Shared(Mutex<Kept>);

    impl Shared {
        fn next(&self) -> u64 {
            let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            kept.shortcut = None;
            kept.choice += 1;
            kept.choice
        }

        pub(super) fn forget(&self) {
            self.next();
        }

        fn keep(&self, choice: u64, shortcut: DesktopShortcut) {
            let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if kept.choice == choice {
                kept.shortcut = Some(shortcut);
            }
        }
    }

    /// Asks for the keys without waiting: the desktop may ask the user.
    pub(super) fn listen(app: &AppHandle, shortcut: &Shortcut) {
        let choice = app.state::<Shared>().next();
        let keys = written(shortcut);
        let app = app.clone();
        let asking = std::thread::Builder::new().name("ask-shortcut".into()).spawn(move || {
            let pressed = {
                let app = app.clone();
                move || super::pressed(&app)
            };
            match DesktopShortcut::bind("Start or stop a recording", &keys, pressed) {
                Ok(shortcut) => app.state::<Shared>().keep(choice, shortcut),
                Err(e) => tracing::warn!("the desktop does not share {keys}: {e}"),
            }
        });
        if let Err(e) = asking {
            tracing::error!("asking for the recording shortcut: {e}");
        }
    }

    /// As the "shortcuts" specification of freedesktop.org writes it: `CTRL+SHIFT+F9`.
    pub(super) fn written(shortcut: &Shortcut) -> String {
        let mut keys = Vec::new();
        for (modifier, name) in [
            (Modifiers::CONTROL, "CTRL"),
            (Modifiers::ALT, "ALT"),
            (Modifiers::SHIFT, "SHIFT"),
            (Modifiers::SUPER, "LOGO"),
        ] {
            if shortcut.mods.contains(modifier) {
                keys.push(name.to_owned());
            }
        }
        let key = shortcut.key.to_string();
        keys.push(match key.as_str() {
            "Space" => "space".into(),
            "PrintScreen" => "Print".into(),
            "ScrollLock" => "Scroll_Lock".into(),
            "PageUp" => "Page_Up".into(),
            "PageDown" => "Page_Down".into(),
            other => match (other.strip_prefix("Key"), other.strip_prefix("Digit")) {
                (Some(letter), _) => letter.to_lowercase(),
                (_, Some(digit)) => digit.to_owned(),
                _ => other.to_owned(),
            },
        });
        keys.join("+")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_that_type_are_refused() {
        for good in [DEFAULT, "F9", "Shift+F9", "Ctrl+KeyR", "Ctrl+Alt+Digit1"] {
            parse(good).unwrap();
        }
        for bad in ["KeyR", "Shift+KeyR", "Space", "Ctrl+", "nothing", ""] {
            parse(bad).unwrap_err();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn keys_are_written_as_the_desktop_reads_them() {
        for (keys, wanted) in [
            (DEFAULT, "CTRL+SHIFT+F9"),
            ("Ctrl+Alt+KeyR", "CTRL+ALT+r"),
            ("Super+Digit1", "LOGO+1"),
            ("Ctrl+PageUp", "CTRL+Page_Up"),
        ] {
            assert_eq!(desktop::written(&parse(keys).unwrap()), wanted);
        }
    }

    #[test]
    fn keys_are_the_ones_of_the_input_log() {
        assert_eq!(hid("F9"), Some(br_input::keys::hid_usage(0x78)));
        assert_eq!(hid("F13"), Some(br_input::keys::hid_usage(0x7C)));
        assert_eq!(hid("KeyR"), Some(br_input::keys::hid_usage(0x52)));
        assert_eq!(hid("Digit0"), Some(br_input::keys::hid_usage(0x30)));
        assert_eq!(hid("Digit1"), Some(br_input::keys::hid_usage(0x31)));
        assert_eq!(hid("Pause"), Some(br_input::keys::hid_usage(0x13)));
    }
}
