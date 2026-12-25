//! The buttons and wheels of the mice, from the kernel. Only devices with a
//! left button are kept, and only their buttons and wheels are looked at.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;

use br_project::input_log::MouseButton;

use crate::raw::RawKind;

// linux/input-event-codes.h
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const BTN_LEFT: u16 = 0x110;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;
/// One notch of a wheel, in the unit of `input.bin`.
const NOTCH: i32 = 120;

const EVENT: usize = size_of::<libc::input_event>();
/// `type`, `code` and `value` end the structure.
const PAYLOAD: usize = EVENT - 8;
const KEY_BYTES: usize = 96;

#[derive(Debug, Default)]
pub(super) struct Mice(Vec<File>);

impl Mice {
    /// The ones the user may read: none, on most computers.
    pub(super) fn open() -> Self {
        let mice: Vec<File> = std::fs::read_dir("/dev/input")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
            .filter_map(|e| {
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(e.path())
                    .ok()
            })
            .filter(has_left_button)
            .collect();
        if mice.is_empty() {
            tracing::info!("no access to the mouse: clicks are not recorded");
        }
        Self(mice)
    }

    /// What was pressed and turned, after at most `time`.
    pub(super) fn wait(&mut self, time: Duration) -> Vec<RawKind> {
        let mut polled: Vec<_> = self
            .0
            .iter()
            .map(|mouse| libc::pollfd {
                fd: mouse.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        let count = libc::nfds_t::try_from(polled.len()).unwrap_or(0);
        let milliseconds = libc::c_int::try_from(time.as_millis()).unwrap_or(1);
        // SAFETY: `count` valid `pollfd`; the files stay open meanwhile. With
        // none, it only waits.
        let _ = unsafe { libc::poll(polled.as_mut_ptr(), count, milliseconds) };
        let mut kinds = Vec::new();
        let mut index = 0;
        self.0.retain_mut(|mouse| {
            let events = polled[index].revents;
            index += 1;
            if events & libc::POLLIN != 0 {
                read(mouse, &mut kinds);
            }
            // Unplugged.
            events & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0
        });
        kinds
    }
}

fn read(mouse: &mut File, kinds: &mut Vec<RawKind>) {
    let mut bytes = [0; EVENT * 64];
    while let Ok(length @ 1..) = mouse.read(&mut bytes) {
        kinds.extend(bytes[..length].chunks_exact(EVENT).filter_map(|e| {
            let [t0, t1, c0, c1, v0, v1, v2, v3] = *e[PAYLOAD..].first_chunk::<8>()?;
            kind(
                u16::from_ne_bytes([t0, t1]),
                u16::from_ne_bytes([c0, c1]),
                i32::from_ne_bytes([v0, v1, v2, v3]),
            )
        }));
    }
}

fn kind(class: u16, code: u16, value: i32) -> Option<RawKind> {
    match (class, code) {
        (EV_KEY, _) => {
            let button = match code.checked_sub(BTN_LEFT)? {
                0 => MouseButton::Left,
                1 => MouseButton::Right,
                2 => MouseButton::Middle,
                3 => MouseButton::Back,
                4 => MouseButton::Forward,
                _ => return None,
            };
            Some(RawKind::Button {
                button,
                down: value != 0,
            })
        }
        (EV_REL, REL_WHEEL | REL_HWHEEL) => Some(RawKind::Wheel {
            delta: i16::try_from(value.saturating_mul(NOTCH)).ok()?,
            horizontal: code == REL_HWHEEL,
        }),
        _ => None,
    }
}

fn has_left_button(device: &File) -> bool {
    let mut keys = [0_u8; KEY_BYTES];
    // EVIOCGBIT(EV_KEY, KEY_BYTES): which keys and buttons the device has.
    let request = libc::_IOR::<[u8; KEY_BYTES]>(u32::from(b'E'), 0x20 + u32::from(EV_KEY));
    // SAFETY: the kernel writes at most the size in the request, that of `keys`.
    let read = unsafe { libc::ioctl(device.as_raw_fd(), request, keys.as_mut_ptr()) };
    read >= 0 && keys[usize::from(BTN_LEFT / 8)] & (1 << (BTN_LEFT % 8)) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_buttons_and_wheels_are_kept() {
        let left = |down| RawKind::Button {
            button: MouseButton::Left,
            down,
        };
        assert_eq!(kind(EV_KEY, 0x110, 1), Some(left(true)));
        assert_eq!(kind(EV_KEY, 0x110, 0), Some(left(false)));
        assert_eq!(
            kind(EV_REL, REL_WHEEL, -1),
            Some(RawKind::Wheel {
                delta: -120,
                horizontal: false
            })
        );
        // The key "A", and a movement.
        assert_eq!(kind(EV_KEY, 30, 1), None);
        assert_eq!(kind(EV_REL, 0, 5), None);
    }
}
