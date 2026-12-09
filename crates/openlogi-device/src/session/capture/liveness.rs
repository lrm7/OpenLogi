//! Event-aware liveness state for the gesture capture channel.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// How long a watched session stays quiet before its deadline fires.
///
/// The deadline sends no HID++. A root ping would reset the firmware
/// inactivity counter, and an RGB keyboard would never dim.
pub(super) const IDLE_INTERVAL: Duration = Duration::from_secs(20);

/// Coalescing signal that the HID++ read thread delivered at least one report.
///
/// Recording activity is one atomic increment plus a notification: routine
/// captured input never takes a lock, blocks the read thread, or builds an
/// unbounded queue. The sequence number preserves activity that races waiter
/// setup; `Notify` only avoids waiting for the next change to it.
#[derive(Default)]
pub(super) struct ChannelActivity {
    seq: AtomicU64,
    changed: Notify,
}

impl ChannelActivity {
    /// Record one or more inbound reports as the next sequence number.
    pub(super) fn record(&self) {
        self.seq.fetch_add(1, Ordering::Release);
        self.changed.notify_one();
    }

    /// Return the latest coalesced activity sequence number.
    pub(super) fn seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    /// Wait until activity differs from `observed`, including activity that
    /// lands immediately before or during waiter registration.
    pub(super) async fn changed_after(&self, observed: u64) -> u64 {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);

            // Register before checking the sequence number. An activity report
            // between these operations either changes it or makes this
            // already-registered future ready, so no wakeup is lost.
            let _ = notified.as_mut().enable();
            let current = self.seq();
            if current != observed {
                return current;
            }
            notified.await;
        }
    }
}

/// Quiet-deadline state for one capture channel.
///
/// A due deadline is postponed. It is not a probe.
pub(super) struct CaptureLiveness {
    activity_seq: u64,
    idle_deadline: Instant,
}

impl CaptureLiveness {
    pub(super) fn new(now: Instant, activity_seq: u64) -> Self {
        Self {
            activity_seq,
            idle_deadline: now + IDLE_INTERVAL,
        }
    }

    pub(super) fn activity_seq(&self) -> u64 {
        self.activity_seq
    }

    pub(super) fn idle_deadline(&self) -> Instant {
        self.idle_deadline
    }

    /// Account for delivered reports and start another quiet interval.
    pub(super) fn record_activity(&mut self, now: Instant, seq: u64) {
        let _ = self.take_activity(now, seq);
    }

    /// Re-check activity when the current timer expires. This closes the race
    /// where a report lands as the deadline becomes ready.
    ///
    /// A `true` result is not a probe. The monitor postpones the deadline and
    /// sends nothing.
    pub(super) fn ping_due(&mut self, now: Instant, seq: u64) -> bool {
        !self.take_activity(now, seq) && now >= self.idle_deadline
    }

    /// Move the quiet deadline forward without touching the device.
    pub(super) fn postpone(&mut self, now: Instant) {
        self.idle_deadline = now + IDLE_INTERVAL;
    }

    fn take_activity(&mut self, now: Instant, seq: u64) -> bool {
        if seq == self.activity_seq {
            return false;
        }
        self.activity_seq = seq;
        self.idle_deadline = now + IDLE_INTERVAL;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn active_traffic_defers_the_idle_ping() {
        let activity = ChannelActivity::default();
        let mut liveness = CaptureLiveness::new(Instant::now(), activity.seq());
        let almost_idle = IDLE_INTERVAL
            .checked_sub(Duration::from_secs(1))
            .expect("the test offset is shorter than the idle interval");

        tokio::time::advance(almost_idle).await;
        activity.record();
        liveness.record_activity(Instant::now(), activity.seq());
        tokio::time::advance(Duration::from_secs(1)).await;

        assert!(!liveness.ping_due(Instant::now(), activity.seq()));
        tokio::time::advance(almost_idle).await;
        assert!(liveness.ping_due(Instant::now(), activity.seq()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_due_deadline_is_postponed_without_a_probe() {
        let activity = ChannelActivity::default();
        let mut liveness = CaptureLiveness::new(Instant::now(), activity.seq());

        tokio::time::advance(IDLE_INTERVAL).await;
        let now = Instant::now();
        assert!(liveness.ping_due(now, activity.seq()));
        liveness.postpone(now);
        assert!(!liveness.ping_due(Instant::now(), activity.seq()));

        tokio::time::advance(IDLE_INTERVAL).await;
        assert!(liveness.ping_due(Instant::now(), activity.seq()));
    }

    #[tokio::test(start_paused = true)]
    async fn activity_before_wait_registration_is_not_lost() {
        let activity = ChannelActivity::default();
        activity.record();

        let seq = tokio::time::timeout(Duration::from_secs(1), activity.changed_after(0))
            .await
            .expect("pre-existing activity must make the waiter ready");

        assert_eq!(seq, activity.seq());
    }
}
