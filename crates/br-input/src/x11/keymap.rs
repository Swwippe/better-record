//! From the keys of an X keyboard to the codes that [`crate::keys`] uses.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::keys::vk;

/// The virtual key of each key code, for the current layout.
pub(super) struct Keymap {
    first: u8,
    keys: Vec<Option<u16>>,
}

impl Keymap {
    pub(super) fn read(connection: &RustConnection) -> Result<Self, Box<dyn std::error::Error>> {
        let setup = connection.setup();
        let (first, last) = (setup.min_keycode, setup.max_keycode);
        let reply = connection.get_keyboard_mapping(first, last - first + 1)?.reply()?;
        let per_key = usize::from(reply.keysyms_per_keycode).max(1);
        Ok(Self {
            first,
            keys: reply.keysyms.chunks(per_key).map(virtual_key).collect(),
        })
    }

    pub(super) fn virtual_key(&self, code: u8) -> Option<u16> {
        *self.keys.get(usize::from(code.checked_sub(self.first)?))?
    }
}

/// `symbols` are what the key gives alone, then with Shift.
fn virtual_key(symbols: &[u32]) -> Option<u16> {
    let of = |s: Option<&u32>| s.and_then(|&s| symbol(s));
    // The digits of some layouts (AZERTY) need Shift.
    let shifted = symbols.get(1).filter(|s| (0x30..=0x39).contains(*s));
    of(shifted).or_else(|| of(symbols.first()))
}

fn symbol(keysym: u32) -> Option<u16> {
    let low = (keysym & 0xFF) as u16;
    Some(match keysym {
        // Letters have the code of their capital.
        0x61..=0x7A => low - 0x20,
        0x41..=0x5A | 0x30..=0x39 => low,
        0x20 => vk::SPACE,
        0x2D => 0xBD,
        0x3D => 0xBB,
        0x5B => 0xDB,
        0x5D => 0xDD,
        0x5C => 0xDC,
        0x3B => 0xBA,
        0x27 => 0xDE,
        0x60 => 0xC0,
        0x2C => 0xBC,
        0x2E => 0xBE,
        0x2F => 0xBF,
        0xFF08 => vk::BACK,
        // Shift + Tab has its own symbol.
        0xFF09 | 0xFE20 => vk::TAB,
        0xFF0D | 0xFF8D => vk::RETURN,
        0xFF13 => 0x13,
        0xFF14 => 0x91,
        0xFF1B => vk::ESCAPE,
        0xFF50 => 0x24,
        // Left, Up, Right, Down.
        0xFF51..=0xFF54 => low - 0x51 + 0x25,
        0xFF55 => 0x21,
        0xFF56 => 0x22,
        0xFF57 => 0x23,
        0xFF61 => 0x2C,
        0xFF63 => 0x2D,
        0xFFFF => 0x2E,
        0xFFBE..=0xFFD5 => low - 0xBE + vk::F1,
        0xFFE1 => vk::LSHIFT,
        0xFFE2 => vk::RSHIFT,
        0xFFE3 => vk::LCONTROL,
        0xFFE4 => vk::RCONTROL,
        0xFFE7 | 0xFFE9 => vk::LMENU,
        // The right Alt gives characters, as AltGr or not.
        0xFFE8 | 0xFFEA | 0xFE03 | 0xFF7E => vk::RMENU,
        0xFFEB => vk::LWIN,
        0xFFEC => vk::RWIN,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_by_what_they_give() {
        assert_eq!(virtual_key(&[0x7A, 0x5A]), Some(0x5A)); // z
        assert_eq!(virtual_key(&[0x26, 0x31]), Some(0x31)); // & and 1, AZERTY
        assert_eq!(virtual_key(&[0x31, 0x21]), Some(0x31)); // 1 and !, QWERTY
        assert_eq!(virtual_key(&[0xFFC2, 0]), Some(vk::F1 + 4)); // F5
        assert_eq!(virtual_key(&[0xFF53]), Some(0x27)); // Right
        assert_eq!(virtual_key(&[0xFE03]), Some(vk::RMENU)); // AltGr
        assert_eq!(virtual_key(&[0xE9]), None); // é
        assert_eq!(virtual_key(&[]), None);
    }
}
