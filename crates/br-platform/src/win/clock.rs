use br_core::MonoTime;

use super::qpc;
use crate::ClockInfo;

pub(crate) fn now() -> MonoTime {
    qpc::ticks_to_mono(qpc::ticks())
}

pub(crate) fn info() -> ClockInfo {
    ClockInfo {
        source: "QueryPerformanceCounter",
        frequency_hz: qpc::frequency().get(),
    }
}
