//! Host idle and sleep while this session holds `0x8071`.
//!
//! The claim asks for the idle notice. On that notice the listener switches
//! events to the activity notice, dims with volatile effect writes, and turns
//! the lights off when sleep minus idle elapses. A key notice cancels both
//! and paints the user's effect again. Leaving, by stop or by drop, turns
//! the lights back on when they were off and puts the previous claim back.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use openlogi_core::config::Lighting;
use openlogi_hid::write::{
    HeldRgbPaint, HostPhase, HostPower, HostStep, RgbActivity, RgbActivityWatch, RgbClaimBytes,
    RgbHost, claimed_control_bits, drive_rgb_guard, get_rgb_power_timeouts_on, released_sw_control,
    set_host_events_on, set_rgb_power_mode_on,
};
use openlogi_hid::{DeviceRoute, SharedChannel, WeakSharedChannel};
use tokio::sync::{oneshot, watch};
use tracing::{debug, info, warn};

const STOP_BUDGET: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopKind {
    /// A new paint is about to claim. Do not put the old snapshot back.
    Replace,
    /// The session is letting go of the keyboard.
    Release,
}

struct Halt {
    kind: Arc<Mutex<StopKind>>,
    signal: oneshot::Sender<()>,
}

struct Slot {
    connection: Option<WeakSharedChannel>,
    lighting: watch::Sender<Lighting>,
    halt: Option<Halt>,
    done: Option<oneshot::Receiver<()>>,
}

static SLOTS: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn slots() -> MutexGuard<'static, HashMap<String, Slot>> {
    SLOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn key(route: &DeviceRoute) -> String {
    route.to_string()
}

/// Remember the lighting the user asked for. Does not start a listener.
pub(super) fn remember(route: &DeviceRoute, lighting: Lighting) {
    let mut slots = slots();
    if let Some(slot) = slots.get(&key(route)) {
        slot.lighting.send_replace(lighting);
        return;
    }
    let (lighting, _) = watch::channel(lighting);
    slots.insert(
        key(route),
        Slot {
            connection: None,
            lighting,
            halt: None,
            done: None,
        },
    );
}

/// The lighting last requested for `route`.
pub(super) fn latest(route: &DeviceRoute) -> Option<Lighting> {
    slots()
        .get(&key(route))
        .map(|slot| slot.lighting.borrow().clone())
}

/// Stop the listener so a new claim can proceed. If the lights were off,
/// turn them on. Does not write the previous software-control flags.
pub(super) async fn stop_for_replace(route: &DeviceRoute) {
    wait(Some(route), StopKind::Replace).await;
}

/// Turn the lights on when they are off, put the previous claim back, and
/// wait until that has been sent.
pub(super) async fn stop_for_release(route: &DeviceRoute) {
    wait(Some(route), StopKind::Release).await;
}

/// [`stop_for_release`] for every keyboard this process is driving.
pub(super) async fn stop_all_for_release() {
    wait(None, StopKind::Release).await;
}

async fn wait(route: Option<&DeviceRoute>, kind: StopKind) {
    let pending = {
        let mut table = slots();
        let keys: Vec<String> = table.keys().cloned().collect();
        let mut pending = Vec::new();
        for slot_key in keys {
            if route.is_some_and(|route| slot_key != key(route)) {
                continue;
            }
            let Some(slot) = table.get_mut(&slot_key) else {
                continue;
            };
            if let Some(halt) = slot.halt.take() {
                *halt.kind.lock().unwrap_or_else(PoisonError::into_inner) = kind;
                let _ = halt.signal.send(());
            }
            if let Some(done) = slot.done.take() {
                pending.push(done);
            }
            if kind == StopKind::Release {
                slot.connection = None;
            }
        }
        pending
    };
    let deadline = tokio::time::Instant::now() + STOP_BUDGET;
    for done in pending {
        if tokio::time::timeout_at(deadline, done).await.is_err() {
            warn!("rgb host did not finish before the wait ended");
        }
    }
}

/// Listen on `channel` for idle and activity notices. The caller stops any
/// previous listener first.
pub(super) fn arm(
    route: &DeviceRoute,
    channel: &SharedChannel,
    feature_index: u8,
    snapshot: RgbClaimBytes,
) {
    let connection = channel.downgrade();
    let (signal_tx, signal_rx) = oneshot::channel();
    let (done_tx, done_rx) = oneshot::channel();
    let kind = Arc::new(Mutex::new(StopKind::Release));
    let mut table = slots();
    let Some(slot) = table.get_mut(&key(route)) else {
        return;
    };
    if let Some(halt) = slot.halt.take() {
        *halt.kind.lock().unwrap_or_else(PoisonError::into_inner) = StopKind::Replace;
        let _ = halt.signal.send(());
    }
    let lighting = slot.lighting.subscribe();
    slot.connection = Some(connection);
    slot.halt = Some(Halt {
        kind: Arc::clone(&kind),
        signal: signal_tx,
    });
    slot.done = Some(done_rx);
    drop(table);

    let watch = RgbActivityWatch::attach(channel, feature_index);
    let shared = channel.clone();
    let watched = route.clone();
    if let Err(error) = openlogi_core::worker::spawn("openlogi-rgb-wake", move |runtime| {
        runtime.block_on(async move {
            let mut session = Session::new(shared, watched, snapshot, kind, lighting);
            session.run(watch, signal_rx).await;
            session.finish().await;
            let _ = done_tx.send(());
        });
    }) {
        warn!(%error, "could not watch the keyboard for idle");
        if let Some(slot) = slots().get_mut(&key(route)) {
            slot.connection = None;
            slot.halt.take();
            slot.done.take();
        }
    }
}

struct Session {
    shared: SharedChannel,
    route: DeviceRoute,
    claimed_control: u8,
    snapshot: RgbClaimBytes,
    host: RgbHost,
    kind: Arc<Mutex<StopKind>>,
    lighting: watch::Receiver<Lighting>,
    paint: Option<HeldRgbPaint>,
    pending: bool,
}

impl Session {
    fn new(
        shared: SharedChannel,
        route: DeviceRoute,
        snapshot: RgbClaimBytes,
        kind: Arc<Mutex<StopKind>>,
        lighting: watch::Receiver<Lighting>,
    ) -> Self {
        let claimed_control = claimed_control_bits(snapshot.control);
        Self {
            shared,
            route,
            claimed_control,
            snapshot,
            host: RgbHost::active(),
            kind,
            lighting,
            paint: None,
            pending: true,
        }
    }

    async fn run(&mut self, mut watch: RgbActivityWatch, mut stopped: oneshot::Receiver<()>) {
        loop {
            let deadline = self.host.deadline().map(tokio::time::Instant::from_std);
            tokio::select! {
                biased;
                result = &mut stopped => {
                    let _ = result;
                    let kind = *self.kind.lock().unwrap_or_else(PoisonError::into_inner);
                    self.on_stop(kind).await;
                    break;
                }
                activity = watch.recv() => {
                    let Some(activity) = activity else { break };
                    self.on_activity(activity).await;
                }
                () = sleep_until(deadline), if deadline.is_some() => {
                    let (host, steps) = self.host.clone().on_time(std::time::Instant::now());
                    self.host = host;
                    self.apply(&steps).await;
                }
            }
        }
    }

    async fn on_stop(&mut self, kind: StopKind) {
        if kind == StopKind::Replace {
            if self.host.phase() == HostPhase::Off {
                if let Err(error) = set_rgb_power_mode_on(&self.shared, HostPower::Full).await {
                    warn!(%self.route, ?error, "rgb power full failed");
                }
                debug!(%self.route, "rgb power full");
            }
            self.pending = false;
            return;
        }
        self.finish().await;
    }

    async fn on_activity(&mut self, activity: RgbActivity) {
        info!(%self.route, ?activity, "keyboard activity notification");
        let idle = activity == RgbActivity::Timeout;
        let (idle_s, sleep_s) = if idle && self.host.wants_idle_timeouts() {
            match get_rgb_power_timeouts_on(&self.shared).await {
                Ok(timeouts) => (timeouts.idle_s, timeouts.sleep_s),
                Err(error) => {
                    warn!(%self.route, ?error, "rgb idle timeouts unread");
                    return;
                }
            }
        } else {
            (0, 0)
        };
        let (host, steps) =
            self.host
                .clone()
                .on_notice(idle, std::time::Instant::now(), idle_s, sleep_s);
        self.host = host;
        self.apply(&steps).await;
    }

    async fn finish(&mut self) {
        if !self.pending {
            return;
        }
        self.pending = false;
        let (host, steps) = self.host.clone().release();
        self.host = host;
        self.apply(&steps).await;
    }

    async fn apply(&mut self, steps: &[HostStep]) {
        for step in steps {
            self.log_step(*step);
            if let Err(error) = self.perform(*step).await {
                warn!(%self.route, ?error, ?step, "rgb host step failed");
            }
        }
    }

    fn log_step(&self, step: HostStep) {
        match step {
            HostStep::AwaitingActivity => debug!(
                %self.route,
                "rgb idle: events 02, waiting for type 1; no fallback if the key is silent"
            ),
            HostStep::Brightness(percent) if percent < 100 => {
                debug!(%self.route, percent, "rgb dim");
            }
            HostStep::PowerOff => debug!(%self.route, "rgb sleep: power off"),
            HostStep::Events(0x04) => {
                debug!(%self.route, "rgb activity: events 04, power full");
            }
            HostStep::Restore => debug!(%self.route, "rgb restore: previous sw control"),
            HostStep::Ignored => debug!(%self.route, "rgb notice ignored"),
            HostStep::Events(_) | HostStep::Brightness(_) | HostStep::FullPower => {}
        }
    }

    async fn perform(&mut self, step: HostStep) -> Result<(), openlogi_hid::write::WriteError> {
        match step {
            HostStep::Events(events) => {
                set_host_events_on(&self.shared, self.claimed_control, events).await
            }
            HostStep::Brightness(percent) => self.repaint(percent).await,
            HostStep::FullPower => set_rgb_power_mode_on(&self.shared, HostPower::Full).await,
            HostStep::PowerOff => set_rgb_power_mode_on(&self.shared, HostPower::Off).await,
            HostStep::Restore => {
                let released = released_sw_control(self.snapshot);
                set_host_events_on(&self.shared, released.control, released.events).await
            }
            HostStep::AwaitingActivity | HostStep::Ignored => Ok(()),
        }
    }

    async fn repaint(&mut self, percent: u8) -> Result<(), openlogi_hid::write::WriteError> {
        let lighting = self.lighting.borrow().clone();
        if self
            .paint
            .as_ref()
            .is_none_or(|paint| paint.source() != &lighting)
        {
            self.paint = HeldRgbPaint::open(&self.shared, lighting).await?;
        }
        if let Some(paint) = &self.paint {
            paint.paint(percent).await?;
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.pending {
            return;
        }
        self.pending = false;
        let (host, steps) = self.host.clone().release();
        self.host = host.clone();
        let shared = self.shared.clone();
        let route = self.route.clone();
        let claimed = self.claimed_control;
        let snapshot = self.snapshot;
        drive_rgb_guard(
            async move {
                let mut session = Session {
                    shared,
                    route,
                    claimed_control: claimed,
                    snapshot,
                    host,
                    kind: Arc::new(Mutex::new(StopKind::Release)),
                    lighting: watch::channel(Lighting::default()).1,
                    paint: None,
                    pending: false,
                };
                session.apply(&steps).await;
            },
            true,
        );
    }
}

async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}
