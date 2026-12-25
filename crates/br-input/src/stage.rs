//! Between a recording that follows the pointer from display to display and the
//! input recording: one says where the pointer is, the other what is recorded.

use std::sync::{Arc, Mutex, PoisonError};

use br_core::{MonoTime, PhysicalPoint, PhysicalRect, ScaleFactor};

/// The recorded area, from `time` on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub time: MonoTime,
    pub rect: PhysicalRect,
    pub scale: ScaleFactor,
    /// It is another display, and not the same one after a change.
    pub cut: bool,
}

#[derive(Debug, Default)]
struct Shared {
    pointer: Mutex<Option<PhysicalPoint>>,
    placed: Mutex<Vec<Placed>>,
}

/// One recording's exchange.
#[derive(Debug, Clone, Default)]
pub struct Stage(Arc<Shared>);

impl Stage {
    /// Where the pointer was last seen.
    pub fn pointer(&self) -> Option<PhysicalPoint> {
        *self.0.pointer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn place(&self, placed: Placed) {
        self.0
            .placed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(placed);
    }

    pub(crate) fn see(&self, pointer: PhysicalPoint) {
        *self.0.pointer.lock().unwrap_or_else(PoisonError::into_inner) = Some(pointer);
    }

    pub(crate) fn take(&self) -> Vec<Placed> {
        std::mem::take(&mut *self.0.placed.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl PartialEq for Stage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Stage {}
