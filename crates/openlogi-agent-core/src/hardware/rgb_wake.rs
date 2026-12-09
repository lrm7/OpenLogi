//! Repaint a volatile lighting effect when the keyboard wakes.
//!
//! The listener runs only after a lighting write left `0x8071` cluster
//! control held. Lighting off and `onboard` drop it, so they are not painted
//! back on. The claim that enables the notifications does not take
//! `POWER_MODES`; firmware still runs the idle and sleep timeouts.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use openlogi_core::config::Lighting;
use openlogi_hid::write::{RgbActivityWatch, RgbWakePhase, note_rgb_activity};
use openlogi_hid::{DeviceRoute, SharedChannel, WeakSharedChannel};
use tokio::sync::{oneshot, watch};
use tracing::{info, warn};

use super::DeviceAccess;

struct Slot {
    connection: Option<WeakSharedChannel>,
    lighting: watch::Sender<Lighting>,
    stop: Option<oneshot::Sender<()>>,
}

static SLOTS: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn slots() -> MutexGuard<'static, HashMap<String, Slot>> {
    SLOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn key(route: &DeviceRoute) -> String {
    route.to_string()
}

/// Remember the lighting the user asked for, so a later wake replays it
/// rather than an older effect. Does not start a listener.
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
            stop: None,
        },
    );
}

/// The lighting last requested for `route`.
pub(super) fn latest(route: &DeviceRoute) -> Option<Lighting> {
    slots()
        .get(&key(route))
        .map(|slot| slot.lighting.borrow().clone())
}

/// Listen on `channel` while this session holds cluster control there.
/// A listener already on that connection is left as it is.
pub(super) fn arm(
    route: &DeviceRoute,
    channel: &SharedChannel,
    feature_index: u8,
    access: DeviceAccess,
) {
    let connection = channel.downgrade();
    let mut table = slots();
    let Some(slot) = table.get_mut(&key(route)) else {
        return;
    };
    if slot.connection.as_ref() == Some(&connection) && slot.stop.is_some() {
        return;
    }
    if let Some(stop) = slot.stop.take() {
        let _ = stop.send(());
    }
    let (stop, stopped) = oneshot::channel();
    slot.connection = Some(connection);
    slot.stop = Some(stop);
    drop(table);

    let watch = RgbActivityWatch::attach(channel, feature_index);
    let watched = route.clone();
    if let Err(error) = openlogi_core::worker::spawn("openlogi-rgb-wake", move |runtime| {
        runtime.block_on(listen(watch, stopped, watched, access));
    }) {
        warn!(%error, "could not watch the keyboard for a wake");
        if let Some(slot) = slots().get_mut(&key(route)) {
            slot.connection = None;
            slot.stop.take();
        }
    }
}

/// Stop the listener for `route`. The remembered lighting stays, so the next
/// paint can arm again.
pub(super) fn disarm(route: &DeviceRoute) {
    if let Some(slot) = slots().get_mut(&key(route)) {
        slot.connection = None;
        if let Some(stop) = slot.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// Stop every listener. Called when the agent leaves, before it hands the
/// leases back.
pub(super) fn disarm_all() {
    for slot in slots().values_mut() {
        slot.connection = None;
        if let Some(stop) = slot.stop.take() {
            let _ = stop.send(());
        }
    }
}

async fn listen(
    mut watch: RgbActivityWatch,
    mut stopped: oneshot::Receiver<()>,
    route: DeviceRoute,
    access: DeviceAccess,
) {
    let mut phase = RgbWakePhase::Awake;
    loop {
        tokio::select! {
            biased;
            result = &mut stopped => {
                let _ = result;
                break;
            }
            activity = watch.recv() => {
                let Some(activity) = activity else { break };
                info!(%route, ?activity, "keyboard activity notification");
                if !note_rgb_activity(&mut phase, activity) {
                    info!(%route, ?activity, "activity notification did not start a repaint");
                    continue;
                }
                info!(%route, "repainting lighting after wake");
                // Detach: dropping the job would cancel the repaint before it
                // takes the route lock.
                match access.op(&route).replay_lighting() {
                    Ok(job) => job.detach(),
                    Err(error) => {
                        warn!(%route, ?error, "could not repaint lighting after a wake");
                    }
                }
            }
        }
    }
}
