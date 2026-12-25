//! The place of the pointer under Hyprland, whose portal only draws it in the
//! picture. The compositor tells it to who asks on its own socket.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::Duration;

use br_core::{MonotonicClock, PhysicalSize};
use br_platform::{PointerNews, SystemClock};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::linux::Shared;

const PERIOD: Duration = Duration::from_millis(16);
/// The compositor answers at once, or is not well.
const PATIENCE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, Deserialize)]
struct Place {
    x: f64,
    y: f64,
}

/// `x` and `y` are in the layout of the desktop, the size is in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
struct Monitor {
    x: f64,
    y: f64,
    width: u32,
    height: u32,
    scale: f64,
    /// Quarter turns, then the same mirrored.
    transform: u32,
}

impl Monitor {
    fn size(&self) -> PhysicalSize {
        if self.transform % 2 == 1 {
            PhysicalSize::new(self.height, self.width)
        } else {
            PhysicalSize::new(self.width, self.height)
        }
    }

    /// In pixels of the picture.
    fn locate(&self, place: Place) -> (i32, i32) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a place on a desktop; the cast saturates"
        )]
        let pixels = |v: f64| (v * self.scale).round() as i32;
        (pixels(place.x - self.x), pixels(place.y - self.y))
    }
}

/// `None` under another desktop.
pub(super) fn socket() -> Option<PathBuf> {
    let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&runtime).join("hypr").join(instance).join(".socket.sock"))
}

/// Tells where the pointer is on the display of this `size`, until the capture
/// stops.
pub(super) fn follow(socket: &Path, size: PhysicalSize, news: &Sender<PointerNews>, shared: &Arc<Shared>) {
    let monitors: Vec<Monitor> = match ask(socket, "j/monitors") {
        Ok(monitors) => monitors,
        Err(e) => {
            tracing::warn!("asking Hyprland for its displays: {e}");
            return;
        }
    };
    let Some(monitor) = recorded(&monitors, size) else {
        tracing::info!("the recorded display is not known for sure: clicks are not recorded");
        return;
    };
    let mut last = None;
    while !shared.stop.load(Ordering::Acquire) {
        let place: Place = match ask(socket, "j/cursorpos") {
            Ok(place) => place,
            Err(e) => {
                tracing::warn!("asking Hyprland for the pointer: {e}");
                return;
            }
        };
        let at = monitor.locate(place);
        if last.replace(at) != Some(at) {
            let time = SystemClock.now();
            if news.send(PointerNews::Moved { time, x: at.0, y: at.1 }).is_err() {
                return;
            }
        }
        std::thread::sleep(PERIOD);
    }
}

/// The portal does not say which display was chosen: two of the same size
/// cannot be told apart, and a wrong place is worse than none.
fn recorded(monitors: &[Monitor], size: PhysicalSize) -> Option<Monitor> {
    let mut same = monitors.iter().filter(|m| m.size() == size);
    let first = same.next()?;
    same.next().is_none().then_some(*first)
}

/// One question per connection.
fn ask<T: DeserializeOwned>(socket: &Path, question: &str) -> std::io::Result<T> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    stream.write_all(question.as_bytes())?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer)?;
    Ok(serde_json::from_slice(&answer)?)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::channel;

    use super::*;

    fn monitor(x: f64, width: u32, height: u32, scale: f64, transform: u32) -> Monitor {
        Monitor {
            x,
            y: 0.0,
            width,
            height,
            scale,
            transform,
        }
    }

    #[test]
    fn places_are_in_pixels_of_the_recorded_display() {
        let m = monitor(1920.0, 2880, 1800, 1.5, 0);
        assert_eq!(m.locate(Place { x: 1920.0, y: 0.0 }), (0, 0));
        assert_eq!(m.locate(Place { x: 2020.0, y: 200.0 }), (150, 300));
        // On the display to its left.
        assert_eq!(m.locate(Place { x: 1820.0, y: 200.0 }), (-150, 300));
    }

    #[test]
    fn a_display_is_known_by_its_size_when_no_other_has_it() {
        let (wide, upright) = (monitor(0.0, 1920, 1080, 1.0, 0), monitor(1920.0, 1920, 1080, 1.0, 1));
        assert_eq!(recorded(&[wide, upright], PhysicalSize::new(1920, 1080)), Some(wide));
        assert_eq!(recorded(&[wide, upright], PhysicalSize::new(1080, 1920)), Some(upright));
        assert_eq!(recorded(&[wide, wide], PhysicalSize::new(1920, 1080)), None);
        assert_eq!(recorded(&[wide], PhysicalSize::new(800, 600)), None);
    }

    #[test]
    fn the_pointer_is_followed_through_the_socket() {
        let path = std::env::temp_dir().join(format!("br-hyprland-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let shared = Arc::new(Shared::default());
        let desktop = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                for x in 0.. {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut question = [0; 64];
                    let length = stream.read(&mut question).unwrap();
                    let answer = if &question[..length] == b"j/monitors" {
                        r#"[{"id":0,"name":"DP-1","width":2560,"height":1440,"refreshRate":143.9,
                            "x":0,"y":0,"scale":1.25,"transform":0,"focused":true}]"#
                            .to_owned()
                    } else {
                        // The last answers are the same: told once.
                        format!(r#"{{"x": {}, "y": 40}}"#, 100 * x.min(2))
                    };
                    stream.write_all(answer.as_bytes()).unwrap();
                    if x == 4 {
                        shared.stop.store(true, Ordering::Release);
                        return;
                    }
                }
            }
        });
        let (news, heard) = channel();
        follow(&path, PhysicalSize::new(2560, 1440), &news, &shared);
        desktop.join().unwrap();
        std::fs::remove_file(&path).unwrap();
        let places: Vec<_> = heard
            .try_iter()
            .map(|n| match n {
                PointerNews::Moved { x, y, .. } => (x, y),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(places, [(125, 50), (250, 50)]);
    }
}
