//! Deterministic virtual timer queue.
//!
//! Timers are ordered by `(due_ms, sequence)`. The sequence number is assigned
//! when a timer is first registered, so equal deadlines fire in registration
//! order. Virtual time is integer milliseconds; no wall clock is involved.

use std::collections::BTreeMap;

/// Timer key that defines stable ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TimerKey {
    due_ms: u64,
    sequence: u64,
}

/// One scheduled timeout or interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timer {
    pub(crate) id: u64,
    pub(crate) due_ms: u64,
    pub(crate) repeat_ms: Option<u64>,
    pub(crate) sequence: u64,
}

/// Ordered timer set with ID-based removal.
#[derive(Debug, Default)]
pub(crate) struct TimerQueue {
    entries: BTreeMap<TimerKey, Timer>,
    ids: BTreeMap<u64, TimerKey>,
}

impl TimerQueue {
    /// Insert a timer. Returns `false` when the identifier is already scheduled.
    pub(crate) fn insert(
        &mut self,
        id: u64,
        due_ms: u64,
        repeat_ms: Option<u64>,
        sequence: u64,
    ) -> bool {
        if self.ids.contains_key(&id) {
            return false;
        }
        let key = TimerKey { due_ms, sequence };
        self.entries.insert(
            key,
            Timer {
                id,
                due_ms,
                repeat_ms,
                sequence,
            },
        );
        self.ids.insert(id, key);
        true
    }

    /// Earliest deadline, regardless of timer identity.
    pub(crate) fn earliest_due(&self) -> Option<u64> {
        self.entries.keys().next().map(|key| key.due_ms)
    }

    /// Remove and return the earliest timer.
    pub(crate) fn pop_earliest(&mut self) -> Option<Timer> {
        let key = *self.entries.keys().next()?;
        let timer = self.entries.remove(&key)?;
        self.ids.remove(&timer.id);
        Some(timer)
    }

    /// Remove a timer by identifier.
    pub(crate) fn remove(&mut self, id: u64) -> bool {
        let Some(key) = self.ids.remove(&id) else {
            return false;
        };
        self.entries.remove(&key);
        true
    }

    /// Number of scheduled timers.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

}