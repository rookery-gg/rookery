//! Die Uhr ist einsteckbar, damit das Ablaufen von Sitzungen pruefbar ist,
//! ohne im Test zu warten.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Quelle der aktuellen Zeit in Millisekunden seit der Unix-Epoche.
pub trait Clock: Send + Sync + 'static {
    /// Jetzt, in Millisekunden seit 1970-01-01T00:00:00Z.
    fn now_ms(&self) -> u64;
}

impl<C: Clock> Clock for std::sync::Arc<C> {
    fn now_ms(&self) -> u64 {
        (**self).now_ms()
    }
}

/// Die Uhr des Betriebssystems.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

/// Eine Uhr, die nur weitergeht, wenn man sie stellt.
#[derive(Debug)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    /// Beginnt bei `now_ms`.
    #[must_use]
    pub const fn new(now_ms: u64) -> Self {
        Self(AtomicU64::new(now_ms))
    }

    /// Stellt die Uhr um `ms` vor.
    pub fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}
