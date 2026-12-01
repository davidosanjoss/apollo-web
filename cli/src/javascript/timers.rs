use apollo_engine::layout::MAX_SCRIPT_TIMER_DELAY_MS;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const MAX_PENDING: usize = 512;
const MIN_DELAY_MS: u32 = 10;

#[derive(Default)]
pub(super) struct Timers {
    next_id: u32,
    pending: HashMap<u32, Instant>,
}

impl Timers {
    pub(super) fn schedule(&mut self, delay_ms: u32, now: Instant) -> u32 {
        if self.pending.len() >= MAX_PENDING {
            return 0;
        }
        let Some(id) = self.next_id.checked_add(1) else {
            return 0;
        };
        self.next_id = id;
        let delay = delay_ms.clamp(MIN_DELAY_MS, MAX_SCRIPT_TIMER_DELAY_MS);
        self.pending
            .insert(id, now + Duration::from_millis(u64::from(delay)));
        id
    }

    pub(super) fn cancel(&mut self, id: u32) {
        self.pending.remove(&id);
    }

    fn next(&self) -> Option<(Instant, u32)> {
        self.pending
            .iter()
            .map(|(&id, &deadline)| (deadline, id))
            .min()
    }

    pub(super) fn delay_ms(&self, now: Instant) -> Option<u32> {
        self.next().map(|(deadline, _)| {
            deadline
                .saturating_duration_since(now)
                .as_nanos()
                .div_ceil(1_000_000) as u32
        })
    }

    pub(super) fn take_due(&mut self, now: Instant) -> Option<u32> {
        let (deadline, id) = self.next()?;
        if deadline > now {
            return None;
        }
        self.pending.remove(&id);
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_are_bounded_and_fired_in_deadline_then_registration_order() {
        let now = Instant::now();
        let mut timers = Timers::default();
        let first = timers.schedule(20, now);
        let second = timers.schedule(0, now);
        let third = timers.schedule(10, now);
        let fourth = timers.schedule(10, now);
        assert_eq!(timers.delay_ms(now), Some(10));
        assert!(timers.take_due(now).is_none());
        timers.cancel(second);
        assert_eq!(
            timers.take_due(now + Duration::from_millis(10)),
            Some(third)
        );
        assert_eq!(
            timers.take_due(now + Duration::from_millis(10)),
            Some(fourth)
        );
        assert_eq!(
            timers.take_due(now + Duration::from_millis(20)),
            Some(first)
        );
        for _ in 0..MAX_PENDING {
            assert_ne!(timers.schedule(u32::MAX, now), 0);
        }
        assert_eq!(timers.schedule(1, now), 0);
        assert_eq!(timers.delay_ms(now), Some(MAX_SCRIPT_TIMER_DELAY_MS));
    }
}
