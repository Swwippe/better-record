//! The names of keys and shortcuts.

use br_project::input_log::Modifiers;

/// `Ctrl+Shift+S`, from the modifiers held and the key's USB HID usage.
pub fn shortcut_label(modifiers: Modifiers, usage: i32) -> String {
    shortcut_keys(modifiers, usage).join("+")
}

/// The keys of a shortcut, by name: `Ctrl`, `Shift`, `S`.
pub fn shortcut_keys(modifiers: Modifiers, usage: i32) -> Vec<String> {
    let m = modifiers.0;
    let held = |bits: u16| m & bits != 0;
    let mut parts: Vec<String> = Vec::new();
    if held(Modifiers::LEFT_CTRL | Modifiers::RIGHT_CTRL) {
        parts.push("Ctrl".into());
    }
    if held(Modifiers::LEFT_ALT) {
        parts.push("Alt".into());
    }
    if held(Modifiers::LEFT_SHIFT | Modifiers::RIGHT_SHIFT) {
        parts.push("Shift".into());
    }
    if held(Modifiers::LEFT_META | Modifiers::RIGHT_META) {
        parts.push("Win".into());
    }
    parts.push(key_name(usage));
    parts
}

/// The name of a USB HID keyboard usage (page 0x07).
pub fn key_name(usage: i32) -> String {
    let letter = |base: i32, first: u8| char::from(first + u8::try_from(usage - base).unwrap_or(0)).to_string();
    match usage {
        0x04..=0x1D => letter(0x04, b'A'),
        0x1E..=0x26 => letter(0x1E, b'1'),
        0x27 => "0".into(),
        0x3A..=0x45 => format!("F{}", usage - 0x3A + 1),
        0x68..=0x73 => format!("F{}", usage - 0x68 + 13),
        _ => named(usage).map_or_else(|| format!("Key {usage:#04x}"), str::to_owned),
    }
}

fn named(usage: i32) -> Option<&'static str> {
    Some(match usage {
        0x28 => "Enter",
        0x29 => "Esc",
        0x2A => "Backspace",
        0x2B => "Tab",
        0x2C => "Space",
        0x2D => "-",
        0x2E => "=",
        0x2F => "[",
        0x30 => "]",
        0x31 => "\\",
        0x33 => ";",
        0x34 => "'",
        0x35 => "`",
        0x36 => ",",
        0x37 => ".",
        0x38 => "/",
        0x46 => "PrtSc",
        0x48 => "Pause",
        0x49 => "Insert",
        0x4A => "Home",
        0x4B => "PgUp",
        0x4C => "Delete",
        0x4D => "End",
        0x4E => "PgDn",
        0x4F => "Right",
        0x50 => "Left",
        0x51 => "Down",
        0x52 => "Up",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_labels() {
        let ctrl_shift = Modifiers(Modifiers::LEFT_CTRL | Modifiers::RIGHT_SHIFT);
        assert_eq!(shortcut_label(ctrl_shift, 0x16), "Ctrl+Shift+S");
        assert_eq!(shortcut_label(Modifiers(Modifiers::LEFT_META), 0x07), "Win+D");
        assert_eq!(shortcut_label(Modifiers::default(), 0x29), "Esc");
        assert_eq!(shortcut_label(Modifiers::default(), 0x45), "F12");
        assert_eq!(shortcut_label(Modifiers::default(), 0x68), "F13");
        assert_eq!(shortcut_label(Modifiers(Modifiers::LEFT_CTRL), 0x27), "Ctrl+0");
        assert_eq!(key_name(0x99), "Key 0x99");
    }
}
