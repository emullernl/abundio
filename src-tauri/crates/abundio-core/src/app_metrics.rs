//! Measures a machine's whole-system CPU and memory load, the same way in the
//! desktop app and on a Host (`abundio-server`).
//!
//! Scope is the **whole machine**, not Abundio specifically (see ADR-0011, and
//! its 2026-12-20 amendment: the machine is the Profile's Host). Each side
//! keeps its own way of sending the sample: the desktop app emits it to its
//! Windows, the server pushes it to the connections.
//!
//! CPU is a delta between two spaced readings, so [`Sampler::new`] takes the
//! baseline and the first [`Sampler::sample`] must come after an interval.

use std::time::Duration;

use sysinfo::System;

use crate::events::AppMetrics;

/// How often a machine is sampled. Comfortably above sysinfo's minimum CPU
/// delta window, and slow enough to be negligible overhead while still feeling
/// "live" in the status bar.
pub const SAMPLE_INTERVAL: Duration = Duration::from_millis(1500);

/// A machine's load readings. Keeps sysinfo's `System` so CPU usage is
/// measured between consecutive readings.
pub struct Sampler {
    sys: System,
}

impl Sampler {
    /// A sampler with a fresh CPU baseline: its next [`Sampler::sample`]
    /// measures from now.
    pub fn new() -> Self {
        let mut sys = System::new();
        // Prime the CPU baseline. The first read has no previous reading to
        // compare with, so a sample taken at once would report 0%.
        sys.refresh_cpu_usage();
        Self { sys }
    }

    /// The load since the previous reading (or since creation). Call it at
    /// least about [`SAMPLE_INTERVAL`] apart.
    pub fn sample(&mut self) -> AppMetrics {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        AppMetrics {
            cpu_percent: self.sys.global_cpu_usage().clamp(0.0, 100.0),
            memory_used_bytes: self.sys.used_memory(),
            memory_total_bytes: self.sys.total_memory(),
        }
    }
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn samples_system_load() {
        let mut sampler = Sampler::new();
        // A second reading after a gap so global CPU has a delta window.
        thread::sleep(Duration::from_millis(300));
        let m = sampler.sample();

        // A running machine always has some total RAM and some in use.
        assert!(m.memory_total_bytes > 0, "expected non-zero total memory");
        assert!(m.memory_used_bytes > 0, "expected non-zero used memory");
        assert!(m.memory_used_bytes <= m.memory_total_bytes);
        assert!((0.0..=100.0).contains(&m.cpu_percent));
    }
}
