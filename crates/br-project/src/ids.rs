use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Identifies a project. UUIDv7, so ids sort by creation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(Uuid);

impl ProjectId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for ProjectId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Identifies an edit item (clip, zoom region). UUIDv7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ItemId(Uuid);

impl ItemId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for ItemId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for ItemId {
    type Err = uuid::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse().map(Self)
    }
}

/// Identifies a recorded segment: `seg_000`, `seg_001`... Also the name of the
/// segment's directory inside the bundle, hence the strict format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SegmentId(u32);

impl SegmentId {
    const PREFIX: &'static str = "seg_";

    pub const fn from_index(index: u32) -> Self {
        Self(index)
    }

    pub const fn index(self) -> u32 {
        self.0
    }

    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(i) => Some(Self(i)),
            None => None,
        }
    }
}

impl fmt::Display for SegmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{:03}", Self::PREFIX, self.0)
    }
}

impl FromStr for SegmentId {
    type Err = InvalidSegmentId;

    /// Accepts exactly the canonical form produced by `Display`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidSegmentId(s.to_owned());
        let digits = s.strip_prefix(Self::PREFIX).ok_or_else(invalid)?;
        if digits.len() < 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let id = Self(digits.parse().map_err(|_| invalid())?);
        // Rejects non-canonical forms such as `seg_0001`.
        if id.to_string() == s { Ok(id) } else { Err(invalid()) }
    }
}

impl TryFrom<String> for SegmentId {
    type Error = InvalidSegmentId;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<SegmentId> for String {
    fn from(id: SegmentId) -> Self {
        id.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid segment id {0:?} (expected seg_NNN)")]
pub struct InvalidSegmentId(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_id_round_trip() {
        assert_eq!(SegmentId::from_index(0).to_string(), "seg_000");
        assert_eq!(SegmentId::from_index(1234).to_string(), "seg_1234");
        assert_eq!("seg_007".parse::<SegmentId>(), Ok(SegmentId::from_index(7)));
        assert_eq!("seg_1234".parse::<SegmentId>(), Ok(SegmentId::from_index(1234)));
    }

    #[test]
    fn segment_id_rejects_non_canonical() {
        for bad in [
            "seg_1",
            "seg_0001",
            "seg_-01",
            "seg_+01",
            "SEG_001",
            "seg_00a",
            "../seg_000",
            "seg_ 01",
            "",
        ] {
            assert!(bad.parse::<SegmentId>().is_err(), "{bad:?} accepted");
        }
        assert_eq!(SegmentId::from_index(u32::MAX).next(), None);
    }
}
