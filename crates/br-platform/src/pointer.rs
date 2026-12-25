//! The pointer as a screen stream tells it. A Wayland desktop gives its place
//! and its shape to who receives the picture, and to nobody else: the capture
//! passes them on to the input recording.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use br_core::{MonoTime, PhysicalSize};

/// What a pointer looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointerShape {
    pub width: u32,
    pub height: u32,
    pub hotspot: [u32; 2],
    /// Colours multiplied by the opacity.
    pub rgba: Vec<u8>,
}

/// Places are in pixels of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerNews {
    Moved {
        time: MonoTime,
        x: i32,
        y: i32,
    },
    /// It is over the picture, with a new look.
    Shaped {
        time: MonoTime,
        shape: PointerShape,
    },
    /// It left the picture, or the program under it hides it.
    Hidden {
        time: MonoTime,
    },
    /// The size of what is recorded.
    Resized {
        time: MonoTime,
        size: PhysicalSize,
    },
}

/// The receiving end, for one recording.
#[derive(Debug, Clone)]
pub struct PointerFeed(Arc<Mutex<Receiver<PointerNews>>>);

impl PointerFeed {
    pub fn new() -> (Sender<PointerNews>, Self) {
        let (sender, receiver) = channel();
        (sender, Self(Arc::new(Mutex::new(receiver))))
    }

    /// What came since the last call, oldest first.
    pub fn take(&self) -> Vec<PointerNews> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_iter()
            .collect()
    }
}

impl PartialEq for PointerFeed {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PointerFeed {}
