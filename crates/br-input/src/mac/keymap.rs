//! From the keys of a Mac to the virtual keys of [`crate::keys`].

use objc2_core_graphics::CGEvent;

use crate::keys::vk;

/// The virtual key of a modifier, and the bit of the event flags that tells
/// whether this one, left or right, is held.
pub(super) fn modifier(code: i64) -> Option<(u16, u64)> {
    Some(match code {
        59 => (vk::LCONTROL, 0x0001),
        56 => (vk::LSHIFT, 0x0002),
        60 => (vk::RSHIFT, 0x0004),
        55 => (vk::LWIN, 0x0008),
        54 => (vk::RWIN, 0x0010),
        58 => (vk::LMENU, 0x0020),
        61 => (vk::RMENU, 0x0040),
        62 => (vk::RCONTROL, 0x2000),
        _ => return None,
    })
}

/// The key codes of [`modifier`], and their keys.
pub(super) const MODIFIERS: [(u16, u16); 8] = [
    (54, vk::RWIN),
    (55, vk::LWIN),
    (56, vk::LSHIFT),
    (58, vk::LMENU),
    (59, vk::LCONTROL),
    (60, vk::RSHIFT),
    (61, vk::RMENU),
    (62, vk::RCONTROL),
];

/// The keys that are the same on every layout.
pub(super) fn special(code: i64) -> Option<u16> {
    Some(match code {
        36 | 76 => vk::RETURN,
        48 => vk::TAB,
        49 => vk::SPACE,
        51 => vk::BACK,
        53 => vk::ESCAPE,
        // F1 to F20, in the order of history.
        122 => 0x70,
        120 => 0x71,
        99 => 0x72,
        118 => 0x73,
        96 => 0x74,
        97 => 0x75,
        98 => 0x76,
        100 => 0x77,
        101 => 0x78,
        109 => 0x79,
        103 => 0x7A,
        111 => 0x7B,
        105 => 0x7C,
        107 => 0x7D,
        113 => 0x7E,
        106 => 0x7F,
        64 => 0x80,
        79 => 0x81,
        80 => 0x82,
        90 => 0x83,
        114 => 0x2D, // Help, where others have Insert
        115 => 0x24, // Home
        116 => 0x21, // Page Up
        117 => 0x2E, // Forward Delete
        119 => 0x23, // End
        121 => 0x22, // Page Down
        123 => 0x25, // Left
        124 => 0x27, // Right
        125 => 0x28, // Down
        126 => 0x26, // Up
        _ => return None,
    })
}

/// The key that gives the character of `event` on the active layout. Only for
/// an event that is known to be a shortcut.
pub(super) fn character(event: &CGEvent) -> Option<u16> {
    let mut text = [0u16; 4];
    let mut length = 0;
    // SAFETY: room for four units, and a writable length.
    unsafe { CGEvent::keyboard_get_unicode_string(Some(event), 4, &raw mut length, text.as_mut_ptr()) };
    if length == 1 { from_unit(text[0]) } else { None }
}

fn from_unit(unit: u16) -> Option<u16> {
    let unit = match unit {
        // Control and a letter make a control character.
        0x01..=0x1A => unit + 0x40,
        _ => unit,
    };
    Some(match char::from_u32(unit.into())?.to_ascii_uppercase() {
        c @ ('A'..='Z' | '0'..='9') => u16::try_from(u32::from(c)).ok()?,
        '-' | '_' => 0xBD,
        '=' | '+' => 0xBB,
        '[' | '{' => 0xDB,
        ']' | '}' => 0xDD,
        '\\' | '|' => 0xDC,
        ';' | ':' => 0xBA,
        '\'' | '"' => 0xDE,
        '`' | '~' => 0xC0,
        ',' | '<' => 0xBC,
        '.' | '>' => 0xBE,
        '/' | '?' => 0xBF,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::hid_usage;

    #[test]
    fn letters_follow_the_layout() {
        assert_eq!(from_unit(u16::from(b'z')), Some(0x5A));
        // Control and Z.
        assert_eq!(from_unit(0x1A), Some(0x5A));
        assert_eq!(from_unit(u16::from(b'/')).map(hid_usage), Some(0x38));
        assert_eq!(from_unit(0x00E9), None);
    }

    #[test]
    fn each_modifier_has_its_own_bit() {
        let bits: Vec<u64> = (0..128).filter_map(modifier).map(|(_, bit)| bit).collect();
        assert_eq!(bits.len(), 8);
        assert_eq!(bits.iter().fold(0, |a, b| a ^ b).count_ones(), 8);
    }

    #[test]
    fn the_modifiers_are_the_same_in_both_lists() {
        for (code, key) in MODIFIERS {
            assert_eq!(modifier(code.into()).map(|m| m.0), Some(key));
        }
    }
}
