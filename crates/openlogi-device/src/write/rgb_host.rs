//! Host-owned idle and sleep for `0x8071` while software holds power modes.
//!
//! The firmware only reports that the keyboard went idle (function 1, first
//! payload byte `0`) and, once events ask for it, that a key was pressed
//! (byte `1`). A burst of the same notice is one event. This module decides
//! the writes; it does not perform them. Nothing here touches function 7,
//! non-volatile config, or EEPROM.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hidpp::device::Device;
use hidpp::feature::rgb_effects::{
    EventsNotificationFlags, RgbEffectsFeature, RgbPowerMode, SwControlFlags,
};

use super::rgb_events::RgbClaimBytes;
use super::{HidppOperation, WriteError, classify_hidpp_error, open_feature};
use crate::SharedChannel;

const FEATURE: u16 = 0x8071;

/// How long the volatile dim takes to reach [`DIM_PERCENT`].
pub const DIM_RAMP: Duration = Duration::from_secs(1);
/// Brightness, as a percent of the configured effect, once the ramp finishes.
pub const DIM_PERCENT: u8 = 50;
/// The ramp repaints when the shown percent crosses a step of this size.
const RAMP_QUANTUM: u8 = 10;

/// One thing the host should write. The caller performs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostStep {
    /// `manageSwControl` events byte. Control stays the claim.
    Events(u8),
    /// Repaint the current effect at this percent of its configured brightness.
    /// Volatile. `100` is the user's effect.
    Brightness(u8),
    /// Function 8 `01 01 00`: full RGB.
    FullPower,
    /// Function 8 `01 03 00`: lights off.
    PowerOff,
    /// Put back the software-control flags from before the claim.
    Restore,
    /// Events are now the activity notice. A silent key has no fallback.
    AwaitingActivity,
    /// A repeated notice from the same burst.
    Ignored,
}

/// Where the host is in the idle cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostPhase {
    /// Events `0x04`. Waiting for the idle notice.
    Active,
    /// Events `0x02`. Dimmed or dimming, sleep still ahead.
    Idle,
    /// Function 8 already turned the lights off. Still waiting for a key.
    Off,
    /// The claim was given back.
    Released,
}

/// The claim and the phase of one keyboard the host is driving.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbHost {
    phase: HostPhase,
    sleep_at: Option<Instant>,
    ramp_started: Option<Instant>,
    shown: u8,
}

impl RgbHost {
    /// Active phase, before any notice. The caller has already claimed.
    #[must_use]
    pub fn active() -> Self {
        Self {
            phase: HostPhase::Active,
            sleep_at: None,
            ramp_started: None,
            shown: 100,
        }
    }

    /// `true` when an idle notice would leave [`HostPhase::Active`].
    #[must_use]
    pub fn wants_idle_timeouts(&self) -> bool {
        self.phase == HostPhase::Active
    }

    /// The next ramp step or the sleep, if either is still pending.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        match self.phase {
            HostPhase::Idle => self.sleep_at.map(|sleep_at| {
                next_ramp(self.ramp_started, self.shown).map_or(sleep_at, |ramp| ramp.min(sleep_at))
            }),
            HostPhase::Active | HostPhase::Off | HostPhase::Released => None,
        }
    }

    /// Apply one user-activity notice. `idle_s` and `sleep_s` are the live
    /// function 7 timeouts, used only when the notice is accepted as idle.
    #[must_use]
    pub fn on_notice(
        mut self,
        idle: bool,
        now: Instant,
        idle_s: u16,
        sleep_s: u16,
    ) -> (Self, Vec<HostStep>) {
        let steps = if idle {
            self.enter_idle(now, idle_s, sleep_s)
        } else {
            self.enter_active()
        };
        (self, steps)
    }

    /// Advance the ramp and fire sleep when `now` has reached them.
    #[must_use]
    pub fn on_time(mut self, now: Instant) -> (Self, Vec<HostStep>) {
        if self.phase != HostPhase::Idle {
            return (self, Vec::new());
        }
        let mut steps = Vec::new();
        if let Some(started) = self.ramp_started
            && self.sleep_at.is_none_or(|sleep_at| now < sleep_at)
        {
            let shown = shown_percent(now.saturating_duration_since(started));
            if shown != self.shown {
                self.shown = shown;
                steps.push(HostStep::Brightness(shown));
            }
        }
        if self.sleep_at.is_some_and(|sleep_at| now >= sleep_at) {
            self.phase = HostPhase::Off;
            self.sleep_at = None;
            self.ramp_started = None;
            steps.push(HostStep::PowerOff);
        }
        (self, steps)
    }

    /// Leave. Full power first when the lights were turned off, then the
    /// previous claim. A second call does nothing.
    #[must_use]
    pub fn release(mut self) -> (Self, Vec<HostStep>) {
        if self.phase == HostPhase::Released {
            return (self, Vec::new());
        }
        let mut steps = Vec::new();
        if self.phase == HostPhase::Off {
            steps.push(HostStep::FullPower);
        }
        self.phase = HostPhase::Released;
        self.sleep_at = None;
        self.ramp_started = None;
        steps.push(HostStep::Restore);
        (self, steps)
    }

    /// The phase after the last applied step.
    #[must_use]
    pub fn phase(&self) -> HostPhase {
        self.phase
    }

    fn enter_idle(&mut self, now: Instant, idle_s: u16, sleep_s: u16) -> Vec<HostStep> {
        if self.phase != HostPhase::Active {
            return vec![HostStep::Ignored];
        }
        let delay = sleep_after_idle(idle_s, sleep_s);
        self.phase = HostPhase::Idle;
        self.shown = 100;
        self.ramp_started = Some(now);
        self.sleep_at = Some(now + delay);
        let mut steps = vec![
            HostStep::Events(idle_events().bits()),
            HostStep::AwaitingActivity,
        ];
        if delay.is_zero() {
            let (host, rest) = self.clone().on_time(now);
            *self = host;
            steps.extend(rest);
        }
        steps
    }

    fn enter_active(&mut self) -> Vec<HostStep> {
        if !matches!(self.phase, HostPhase::Idle | HostPhase::Off) {
            return vec![HostStep::Ignored];
        }
        self.phase = HostPhase::Active;
        self.sleep_at = None;
        self.ramp_started = None;
        self.shown = 100;
        vec![
            HostStep::FullPower,
            HostStep::Brightness(100),
            HostStep::Events(active_events().bits()),
        ]
    }
}

/// Control flags for the active claim: whatever the device had, plus every
/// cluster and power modes.
#[must_use]
pub fn claimed_control(previous: SwControlFlags) -> SwControlFlags {
    previous | SwControlFlags::ALL_CLUSTERS | SwControlFlags::POWER_MODES
}

/// Events while waiting for the idle notice: no-activity only.
#[must_use]
pub fn active_events() -> EventsNotificationFlags {
    EventsNotificationFlags::NO_USER_ACTIVITY_TIMEOUT
}

/// Events while idle or off: activity only, so a key is reported.
#[must_use]
pub fn idle_events() -> EventsNotificationFlags {
    EventsNotificationFlags::USER_ACTIVITY
}

/// Software control to write when the host lets go. Cluster control is
/// cleared so the firmware can draw again. Every other saved flag stays.
#[must_use]
pub fn released_sw_control(snapshot: RgbClaimBytes) -> RgbClaimBytes {
    RgbClaimBytes {
        control: snapshot.control & !SwControlFlags::ALL_CLUSTERS.bits(),
        events: snapshot.events,
    }
}

/// How long after the idle notice the lights go off.
#[must_use]
pub fn sleep_after_idle(idle_s: u16, sleep_s: u16) -> Duration {
    Duration::from_secs(u64::from(sleep_s.saturating_sub(idle_s)))
}

fn shown_percent(elapsed: Duration) -> u8 {
    if elapsed >= DIM_RAMP {
        return DIM_PERCENT;
    }
    let drop = elapsed
        .as_millis()
        .saturating_mul(u128::from(100 - DIM_PERCENT))
        / DIM_RAMP.as_millis().max(1);
    let percent = 100u8.saturating_sub(u8::try_from(drop).unwrap_or(100 - DIM_PERCENT));
    if percent <= DIM_PERCENT {
        DIM_PERCENT
    } else {
        percent - percent % RAMP_QUANTUM
    }
}

/// Write the events byte, keeping `control` as the claim already holds it.
/// Function 5 only.
pub async fn set_host_events_on(
    shared: &SharedChannel,
    control: u8,
    events: u8,
) -> Result<(), WriteError> {
    let feature = open(shared).await?;
    feature
        .set_sw_control(
            SwControlFlags::from_bits_retain(control),
            EventsNotificationFlags::from_bits_retain(events),
        )
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))
}

/// Which power mode the host may set. Full is function 8 `01 01 00`. Off is
/// `01 03 00`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostPower {
    /// Lights follow the volatile effect.
    Full,
    /// Lights off.
    Off,
}

/// Function 8 only.
pub async fn set_rgb_power_mode_on(
    shared: &SharedChannel,
    mode: HostPower,
) -> Result<(), WriteError> {
    let mode = match mode {
        HostPower::Full => RgbPowerMode::try_from(1),
        HostPower::Off => RgbPowerMode::try_from(3),
    }
    .map_err(|_| WriteError::Hidpp("rgb power mode byte was rejected".to_owned()))?;
    let feature = open(shared).await?;
    feature
        .set_power_mode(mode)
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))
}

/// [`claimed_control`] as the byte `set_sw_control` writes.
#[must_use]
pub fn claimed_control_bits(previous: u8) -> u8 {
    claimed_control(SwControlFlags::from_bits_retain(previous)).bits()
}

/// Run `work` to completion off this call when it is not already on a runtime.
///
/// On a runtime, `wait` false schedules `work` there and returns, so a guard
/// dropped on the runtime that owns the HID reader does not join that reader.
/// `wait` true, and a call with no runtime, runs `work` on its own thread and
/// waits up to two seconds.
pub fn drive_rgb_guard(work: impl Future<Output = ()> + Send + 'static, wait: bool) {
    if !wait && let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(work);
        return;
    }
    let (done, finished) = std::sync::mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("openlogi-rgb-restore".to_owned())
        .spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(work);
            }
            let _ = done.send(());
        });
    if spawned.is_ok() {
        let _ = finished.recv_timeout(Duration::from_secs(2));
    }
}

async fn open(shared: &SharedChannel) -> Result<Arc<RgbEffectsFeature>, WriteError> {
    let index = shared.device_index();
    let mut device = Device::new(Arc::clone(shared.channel()), index)
        .await
        .map_err(|_| WriteError::DeviceUnreachable { index })?;
    open_feature(&mut device).await
}

fn next_ramp(started: Option<Instant>, shown: u8) -> Option<Instant> {
    let started = started?;
    if shown <= DIM_PERCENT {
        return None;
    }
    let target = shown - RAMP_QUANTUM;
    let drop = u128::from(100 - target);
    let elapsed_ms = drop * DIM_RAMP.as_millis() / u128::from(100 - DIM_PERCENT);
    let elapsed_ms = u64::try_from(elapsed_ms).unwrap_or(u64::MAX);
    Some(started + Duration::from_millis(elapsed_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(host: RgbHost, now: Instant) -> (RgbHost, Vec<HostStep>) {
        host.on_notice(true, now, 60, 300)
    }

    #[test]
    fn the_active_claim_is_power_modes_and_the_idle_notice() {
        let previous = SwControlFlags::from_bits_retain(0x00);
        assert_eq!(claimed_control(previous).bits(), 0x03);
        assert_eq!(active_events().bits(), 0x04);
        assert_eq!(idle_events().bits(), 0x02);
        let kept = SwControlFlags::from_bits_retain(0x80);
        assert_eq!(claimed_control(kept).bits(), 0x83);
        let snapshot = RgbClaimBytes {
            control: 0x82,
            events: 0x45,
        };
        assert_eq!(
            released_sw_control(snapshot),
            RgbClaimBytes {
                control: 0x82,
                events: 0x45,
            }
        );
    }

    #[test]
    fn a_burst_of_idle_notices_is_one_transition() {
        let now = Instant::now();
        let (host, steps) = idle(RgbHost::active(), now);
        assert_eq!(
            steps,
            vec![HostStep::Events(0x02), HostStep::AwaitingActivity]
        );
        assert_eq!(host.phase(), HostPhase::Idle);
        for _ in 0..7 {
            let (host, steps) = host.clone().on_notice(true, now, 60, 300);
            assert_eq!(steps, vec![HostStep::Ignored]);
            assert_eq!(host.phase(), HostPhase::Idle);
        }
    }

    #[test]
    fn active_goes_idle_then_sleep() {
        let now = Instant::now();
        let (host, _) = idle(RgbHost::active(), now);
        assert_eq!(host.deadline(), Some(now + Duration::from_millis(200)));
        let (host, steps) = host.on_time(now + DIM_RAMP);
        assert_eq!(steps, vec![HostStep::Brightness(DIM_PERCENT)]);
        assert_eq!(host.phase(), HostPhase::Idle);
        let (host, steps) = host.on_time(now + Duration::from_secs(240));
        assert_eq!(steps, vec![HostStep::PowerOff]);
        assert_eq!(host.phase(), HostPhase::Off);
        let (host, steps) = host.on_time(now + Duration::from_secs(1000));
        assert!(steps.is_empty());
        assert_eq!(host.phase(), HostPhase::Off);
    }

    #[test]
    fn a_key_during_the_ramp_cancels_sleep() {
        let now = Instant::now();
        let (host, _) = idle(RgbHost::active(), now);
        let (host, steps) = host.on_time(now + Duration::from_millis(400));
        assert_eq!(steps, vec![HostStep::Brightness(80)]);
        let (host, steps) = host.on_notice(false, now + Duration::from_millis(400), 60, 300);
        assert_eq!(
            steps,
            vec![
                HostStep::FullPower,
                HostStep::Brightness(100),
                HostStep::Events(0x04),
            ]
        );
        assert_eq!(host.phase(), HostPhase::Active);
        let (host, steps) = host.on_time(now + Duration::from_secs(240));
        assert!(steps.is_empty());
        assert_eq!(host.phase(), HostPhase::Active);
        let (_, steps) = host.on_notice(false, now, 60, 300);
        assert_eq!(steps, vec![HostStep::Ignored]);
    }

    #[test]
    fn a_key_after_sleep_restores_full_power() {
        let now = Instant::now();
        let (host, _) = idle(RgbHost::active(), now);
        let (host, _) = host.on_time(now + Duration::from_secs(240));
        assert_eq!(host.phase(), HostPhase::Off);
        let (host, first) = host.on_notice(false, now + Duration::from_secs(241), 60, 300);
        assert_eq!(
            first,
            vec![
                HostStep::FullPower,
                HostStep::Brightness(100),
                HostStep::Events(0x04),
            ]
        );
        let (host, rest) = host.on_notice(false, now + Duration::from_secs(242), 60, 300);
        assert_eq!(rest, vec![HostStep::Ignored]);
        assert_eq!(host.phase(), HostPhase::Active);
    }

    #[test]
    fn release_while_off_turns_the_lights_on_and_a_second_release_is_empty() {
        let now = Instant::now();
        let (host, _) = RgbHost::active().on_notice(true, now, 60, 60);
        assert_eq!(host.phase(), HostPhase::Off);
        let (host, steps) = host.release();
        assert_eq!(steps, vec![HostStep::FullPower, HostStep::Restore]);
        let (host, again) = host.release();
        assert!(again.is_empty());
        assert_eq!(host.phase(), HostPhase::Released);
    }

    #[test]
    fn release_while_active_only_restores_the_claim() {
        let (host, steps) = RgbHost::active().release();
        assert_eq!(steps, vec![HostStep::Restore]);
        assert_eq!(host.phase(), HostPhase::Released);
    }

    #[test]
    fn sleep_waits_sleep_minus_idle_and_zero_sleeps_immediately() {
        assert_eq!(sleep_after_idle(60, 300), Duration::from_secs(240));
        assert_eq!(sleep_after_idle(300, 60), Duration::ZERO);
        let now = Instant::now();
        let (host, steps) = RgbHost::active().on_notice(true, now, 300, 60);
        assert_eq!(
            steps,
            vec![
                HostStep::Events(0x02),
                HostStep::AwaitingActivity,
                HostStep::PowerOff,
            ]
        );
        assert_eq!(host.phase(), HostPhase::Off);
    }
}
