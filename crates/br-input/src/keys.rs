//! Which key presses are recorded, and how keys are identified.
//!
//! Privacy rule: text typing is never recorded. A non-modifier key is kept
//! only when it cannot be part of typed text:
//!
//! - Escape and F1–F24 on their own;
//! - any key held with Ctrl, left Alt or Windows (Shift alone does not count:
//!   Shift + letter is typing).
//!
//! Excluded on purpose, because they produce characters on many layouts:
//!
//! - anything with AltGr (right Alt), e.g. `@` or `€` on AZERTY;
//! - Ctrl + Alt without Windows, which Windows treats as AltGr.
//!
//! Enter and Tab alone are excluded too: their rhythm can reveal the shape of
//! what is typed (a password field, a chat message).
//!
//! Keys are Windows virtual-key codes here; recorded keys are converted to USB
//! HID usages (page 0x07), the cross-platform identifiers of `input.bin`.

use br_project::input_log::Modifiers;

/// Windows virtual-key codes used by the filter.
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const F1: u16 = 0x70;
    pub const F24: u16 = 0x87;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
}

/// Modifier keys currently held, maintained from key-down / key-up events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModifierState(u16);

impl ModifierState {
    /// Updates the state if `key` is a modifier. Returns `true` when it was one.
    pub fn update(&mut self, key: u16, down: bool) -> bool {
        let bit = match key {
            vk::LCONTROL | vk::CONTROL => Modifiers::LEFT_CTRL,
            vk::RCONTROL => Modifiers::RIGHT_CTRL,
            vk::LSHIFT | vk::SHIFT => Modifiers::LEFT_SHIFT,
            vk::RSHIFT => Modifiers::RIGHT_SHIFT,
            vk::LMENU | vk::MENU => Modifiers::LEFT_ALT,
            vk::RMENU => Modifiers::RIGHT_ALT,
            vk::LWIN => Modifiers::LEFT_META,
            vk::RWIN => Modifiers::RIGHT_META,
            _ => return false,
        };
        if down {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
        true
    }

    /// Whether the mouse draws while these are held.
    pub fn draws(self) -> bool {
        br_project::drawing::draws(self.modifiers())
    }

    pub fn modifiers(self) -> Modifiers {
        Modifiers(self.0)
    }

    fn any(self, bits: u16) -> bool {
        self.0 & bits != 0
    }
}

const CTRL: u16 = Modifiers::LEFT_CTRL | Modifiers::RIGHT_CTRL;
const META: u16 = Modifiers::LEFT_META | Modifiers::RIGHT_META;

/// True if pressing `key` (a non-modifier) with `mods` held is a shortcut
/// that may be recorded. See the module documentation for the rules.
pub fn is_shortcut(mods: ModifierState, key: u16) -> bool {
    if mods.any(Modifiers::RIGHT_ALT) {
        return false; // AltGr
    }
    let ctrl = mods.any(CTRL);
    let alt = mods.any(Modifiers::LEFT_ALT);
    let meta = mods.any(META);
    if ctrl && alt && !meta {
        return false; // Ctrl+Alt is AltGr to Windows
    }
    if ctrl || alt || meta {
        return true;
    }
    key == vk::ESCAPE || (vk::F1..=vk::F24).contains(&key)
}

/// Unmapped keys are stored as this base plus the virtual-key code.
pub const UNMAPPED_KEY_BASE: i32 = 0x0001_0000;

/// USB HID usage (page 0x07) of a Windows virtual key, or
/// `UNMAPPED_KEY_BASE + vk` for keys without a standard usage. Letters and
/// digits follow the active layout (the virtual key), so `Ctrl+Z` on AZERTY
/// is recorded as Z, the label the user sees.
pub fn hid_usage(key: u16) -> i32 {
    let usage: Option<u16> = match key {
        0x41..=0x5A => Some(key - 0x41 + 0x04), // A–Z
        0x31..=0x39 => Some(key - 0x31 + 0x1E), // 1–9
        0x30 => Some(0x27),                     // 0
        vk::RETURN => Some(0x28),
        vk::ESCAPE => Some(0x29),
        vk::BACK => Some(0x2A),
        vk::TAB => Some(0x2B),
        vk::SPACE => Some(0x2C),
        0xBD => Some(0x2D),                     // - _
        0xBB => Some(0x2E),                     // = +
        0xDB => Some(0x2F),                     // [ {
        0xDD => Some(0x30),                     // ] }
        0xDC => Some(0x31),                     // \ |
        0xBA => Some(0x33),                     // ; :
        0xDE => Some(0x34),                     // ' "
        0xC0 => Some(0x35),                     // ` ~
        0xBC => Some(0x36),                     // , <
        0xBE => Some(0x37),                     // . >
        0xBF => Some(0x38),                     // / ?
        0x70..=0x7B => Some(key - 0x70 + 0x3A), // F1–F12
        0x7C..=0x87 => Some(key - 0x7C + 0x68), // F13–F24
        0x2C => Some(0x46),                     // Print Screen
        0x91 => Some(0x47),                     // Scroll Lock
        0x13 => Some(0x48),                     // Pause
        0x2D => Some(0x49),                     // Insert
        0x24 => Some(0x4A),                     // Home
        0x21 => Some(0x4B),                     // Page Up
        0x2E => Some(0x4C),                     // Delete
        0x23 => Some(0x4D),                     // End
        0x22 => Some(0x4E),                     // Page Down
        0x27 => Some(0x4F),                     // Right
        0x25 => Some(0x50),                     // Left
        0x28 => Some(0x51),                     // Down
        0x26 => Some(0x52),                     // Up
        _ => None,
    };
    usage.map_or(UNMAPPED_KEY_BASE + i32::from(key), i32::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(keys: &[u16]) -> ModifierState {
        let mut m = ModifierState::default();
        for &k in keys {
            assert!(m.update(k, true));
        }
        m
    }

    #[test]
    fn typing_is_never_a_shortcut() {
        let none = ModifierState::default();
        for key in [0x41, 0x5A, 0x30, vk::SPACE, vk::RETURN, vk::TAB, vk::BACK, 0xBE, 0x25] {
            assert!(!is_shortcut(none, key), "{key:#x} alone");
            assert!(!is_shortcut(held(&[vk::LSHIFT]), key), "Shift+{key:#x}");
        }
    }

    #[test]
    fn altgr_and_ctrl_alt_produce_characters() {
        // AltGr arrives as a synthetic left Ctrl plus right Alt.
        assert!(!is_shortcut(held(&[vk::LCONTROL, vk::RMENU]), 0x30));
        assert!(!is_shortcut(held(&[vk::RMENU]), 0x45));
        assert!(!is_shortcut(held(&[vk::LCONTROL, vk::LMENU]), 0x30));
        // With Windows held, Ctrl+Alt is a real shortcut.
        assert!(is_shortcut(held(&[vk::LCONTROL, vk::LMENU, vk::LWIN]), 0x44));
    }

    #[test]
    fn real_shortcuts_are_kept() {
        assert!(is_shortcut(held(&[vk::LCONTROL]), 0x43)); // Ctrl+C
        assert!(is_shortcut(held(&[vk::RCONTROL, vk::LSHIFT]), 0x5A)); // Ctrl+Shift+Z
        assert!(is_shortcut(held(&[vk::LMENU]), 0x73)); // Alt+F4
        assert!(is_shortcut(held(&[vk::LWIN]), 0x44)); // Win+D
        assert!(is_shortcut(held(&[vk::LCONTROL]), vk::RETURN)); // Ctrl+Enter
        assert!(is_shortcut(ModifierState::default(), vk::ESCAPE));
        assert!(is_shortcut(ModifierState::default(), vk::F1 + 4)); // F5
        assert!(is_shortcut(held(&[vk::LSHIFT]), vk::F24));
    }

    #[test]
    fn modifier_state_tracks_presses_and_releases() {
        let mut m = held(&[vk::LCONTROL, vk::RSHIFT]);
        assert_eq!(m.modifiers().0, Modifiers::LEFT_CTRL | Modifiers::RIGHT_SHIFT);
        m.update(vk::LCONTROL, false);
        assert_eq!(m.modifiers().0, Modifiers::RIGHT_SHIFT);
        assert!(!m.update(0x41, true), "A is not a modifier");
    }

    #[test]
    fn hid_usages() {
        assert_eq!(hid_usage(0x41), 0x04); // A
        assert_eq!(hid_usage(0x5A), 0x1D); // Z
        assert_eq!(hid_usage(0x31), 0x1E); // 1
        assert_eq!(hid_usage(0x30), 0x27); // 0
        assert_eq!(hid_usage(vk::F1), 0x3A);
        assert_eq!(hid_usage(vk::F24), 0x73);
        assert_eq!(hid_usage(vk::ESCAPE), 0x29);
        assert_eq!(hid_usage(0xFF), UNMAPPED_KEY_BASE + 0xFF);
    }
}
