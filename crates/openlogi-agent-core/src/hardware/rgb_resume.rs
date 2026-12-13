//! Repaint a keyboard the session already drives, as soon as its receiver
//! says the link is up, without waiting for the arrival trigger and the
//! feature walk.
//!
//! The full reconciliation still runs. When this path has claimed and painted
//! the same lighting, that reconciliation does not claim again. A broken
//! pipe, a timeout, a different unit, or an index the device rejects leaves
//! no stamp that would suppress the reconciliation's own paint. A claim that
//! could not be restored is recorded anyway, so leaving still puts the
//! previous flags back and the reconciliation still paints.
//!
//! Unplugging the receiver drops the channel the lease was taken on. The
//! keyboard's next online report is the new channel, often the probe's own
//! rebroadcast, before the registry publishes that channel. The resume writes
//! there after reading the unit id again. A rebroadcast on the channel the
//! lease already holds is not a resume: the probe asks for it on every pass.
//!
//! Left as they are:
//!
//! - A reconciliation that is already inside its probe can claim once more
//!   before this resume's stamp is visible. The later claim finds control
//!   already held.
//! - A type `00` can arrive after the claim and before the idle listener is
//!   armed. That notice is not what switches events to `02`.
//! - The link queue holds eight notices. One past that is dropped; the
//!   reconciliation still paints.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use openlogi_core::config::Lighting;
use openlogi_hid::inventory::events::RgbLinkNotice;
use openlogi_hid::write::{
    CachedResume, HostLighting, LightingMethod, LightingWrite, host_lighting,
};
use openlogi_hid::{DeviceRoute, SharedChannel};
use tracing::debug;

use super::rgb_control::{self, SESSION};
use super::rgb_wake;
use super::{DeviceAccess, set_lighting_in_background};

struct Known {
    route: DeviceRoute,
    wpid: u16,
}

struct Products {
    by_route: HashMap<String, Known>,
}

impl Products {
    fn note(&mut self, route: &DeviceRoute, wpid: u16) {
        self.by_route.insert(
            route.to_string(),
            Known {
                route: route.clone(),
                wpid,
            },
        );
    }
}

static PRODUCTS: LazyLock<Mutex<Products>> = LazyLock::new(|| {
    Mutex::new(Products {
        by_route: HashMap::new(),
    })
});

static ACCESS: LazyLock<Mutex<Option<DeviceAccess>>> = LazyLock::new(|| Mutex::new(None));

enum Phase {
    Running,
    Done,
    Failed,
}

struct Stamp {
    generation: u64,
    lighting: Lighting,
    phase: Phase,
    /// The reconciliation that follows this resume has not decided yet.
    pending_reconcile: bool,
    /// That reconciliation already skipped its paint.
    skipped: bool,
}

struct Stamps {
    next: u64,
    by_route: HashMap<String, Stamp>,
}

static STAMPS: LazyLock<Mutex<Stamps>> = LazyLock::new(|| {
    Mutex::new(Stamps {
        next: 1,
        by_route: HashMap::new(),
    })
});

fn products() -> MutexGuard<'static, Products> {
    PRODUCTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn access() -> MutexGuard<'static, Option<DeviceAccess>> {
    ACCESS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn stamps() -> MutexGuard<'static, Stamps> {
    STAMPS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn route_key(route: &DeviceRoute) -> String {
    route.to_string()
}

fn slot_of(route: &DeviceRoute) -> Option<u8> {
    match route {
        DeviceRoute::Bolt { slot, .. } | DeviceRoute::Unifying { slot, .. } => Some(*slot),
        DeviceRoute::Direct { .. } | DeviceRoute::RawHid { .. } => None,
    }
}

/// Remember `wpid` for `route` so a later connection notice can be the same
/// device. A snapshot is what reports it.
pub(crate) fn note_product(route: &DeviceRoute, wpid: u16) {
    products().note(route, wpid);
}

/// Keep the access a resume uses to find the receiver channel and, if it
/// fails after the reconciliation already skipped, to paint the ordinary way.
pub(crate) fn install(installed: DeviceAccess) {
    *access() = Some(installed);
}

struct Choice {
    route: DeviceRoute,
    feature_index: u8,
    lighting: Lighting,
    /// Unit ID on the lease already held. `None` is a device with no `0x0003`.
    unit: Option<[u8; 4]>,
}

/// The known keyboard `link` names, when this session already has its
/// `0x8071` index and a host effect to put back.
fn select(
    link_slot: u8,
    link_wpid: u16,
    known: &[(DeviceRoute, u16)],
    feature_index: impl Fn(&DeviceRoute) -> Option<u8>,
    same_channel: impl Fn(&DeviceRoute) -> bool,
    lighting_of: impl Fn(&DeviceRoute) -> Option<Lighting>,
) -> Option<(DeviceRoute, u8, Lighting)> {
    for (route, wpid) in known {
        if *wpid != link_wpid || slot_of(route) != Some(link_slot) {
            continue;
        }
        if !same_channel(route) {
            continue;
        }
        let Some(feature_index) = feature_index(route) else {
            continue;
        };
        let Some(lighting) = lighting_of(route) else {
            continue;
        };
        if matches!(host_lighting(&lighting), HostLighting::HandBack) {
            continue;
        }
        return Some((route.clone(), feature_index, lighting));
    }
    None
}

fn choose(link: &RgbLinkNotice, installed: &DeviceAccess) -> Option<Choice> {
    let known: Vec<(DeviceRoute, u16)> = products()
        .by_route
        .values()
        .map(|known| (known.route.clone(), known.wpid))
        .collect();
    let (route, feature_index, lighting) = select(
        link.slot,
        link.wpid,
        &known,
        rgb_control::cached_feature_index,
        |route| connection_for(link, route, installed).is_some(),
        rgb_wake::latest,
    )?;
    // No lease means there is no unit to compare, so the fast path does not
    // write. `Held(None)` is a real lease for a device without `0x0003`.
    let rgb_control::CachedUnit::Held(unit) = rgb_control::cached_unit(&route) else {
        return None;
    };
    Some(Choice {
        route,
        feature_index,
        lighting,
        unit,
    })
}

/// What the registry currently publishes for the route.
#[derive(Clone, Copy)]
enum Published {
    /// The notice arrived on this connection.
    This,
    /// A different connection is up.
    OtherLive,
    /// Nothing is published, or the published connection has gone.
    Gone,
}

/// Whether a resume may write for this notice.
fn notice_writable(
    rebroadcast: bool,
    same_lease: bool,
    published: Published,
    notice_open: bool,
) -> bool {
    // The probe rebroadcasts every online slot. On the channel we already
    // hold, that is not a replug and must not claim again.
    if rebroadcast && same_lease {
        return false;
    }
    match published {
        Published::This => true,
        Published::OtherLive => false,
        Published::Gone => notice_open,
    }
}

/// The connection a resume may write, when `link` names a keyboard this
/// session already drives at `route`.
fn connection_for(
    link: &RgbLinkNotice,
    route: &DeviceRoute,
    installed: &DeviceAccess,
) -> Option<SharedChannel> {
    let (published, current) = match installed.registry.lookup(route) {
        Some(current) if current.same_connection(&link.channel) => (Published::This, Some(current)),
        Some(current) if current.is_connected() => (Published::OtherLive, None),
        Some(_) | None => (Published::Gone, None),
    };
    let open = link.channel.strong_count() > 0;
    if !notice_writable(
        link.rebroadcast,
        rgb_control::lease_matches_channel(route, link),
        published,
        open,
    ) {
        return None;
    }
    if let Some(current) = current {
        return Some(current);
    }
    let channel = link.channel.upgrade()?;
    Some(SharedChannel::addressing(channel, route.clone()))
}

/// Whether `channel` is still the one to write. A replug's channel is not in
/// the registry until the probe publishes it; a later live publication of a
/// different connection means this resume lost.
fn channel_is_current(registry: &openlogi_hid::ChannelRegistry, channel: &SharedChannel) -> bool {
    if registry.is_current(channel) {
        return true;
    }
    match registry.lookup(channel.route()) {
        Some(published) if published.same_allocation(channel) => true,
        Some(published) if published.is_connected() => false,
        Some(_) | None => channel.is_connected(),
    }
}

fn begin_stamp(route: &DeviceRoute, lighting: Lighting) -> u64 {
    let mut table = stamps();
    let generation = table.next;
    table.next = table.next.wrapping_add(1);
    table.by_route.insert(
        route_key(route),
        Stamp {
            generation,
            lighting,
            phase: Phase::Running,
            pending_reconcile: true,
            skipped: false,
        },
    );
    generation
}

/// Whether the reconciliation should not paint `lighting` on `route`.
///
/// A resume that is still running, or that finished this lighting and has
/// not yet been asked, owns the paint. A failed resume does not. The skip is
/// consumed, so a later wake still paints.
pub(crate) fn covers(route: &DeviceRoute, lighting: &Lighting) -> bool {
    let mut table = stamps();
    let Some(stamp) = table.by_route.get_mut(&route_key(route)) else {
        return false;
    };
    if &stamp.lighting != lighting {
        return false;
    }
    match stamp.phase {
        Phase::Failed => false,
        Phase::Running => {
            stamp.skipped = true;
            stamp.pending_reconcile = false;
            true
        }
        Phase::Done => {
            if stamp.pending_reconcile {
                stamp.pending_reconcile = false;
                true
            } else {
                false
            }
        }
    }
}

/// Record the resume's outcome. `true` when the reconciliation already
/// skipped and this resume failed, so the caller paints the ordinary way.
fn finish_stamp(route: &DeviceRoute, generation: u64, ok: bool) -> bool {
    let mut table = stamps();
    let Some(stamp) = table.by_route.get_mut(&route_key(route)) else {
        return false;
    };
    if stamp.generation != generation {
        return false;
    }
    let skipped = stamp.skipped;
    stamp.phase = if ok { Phase::Done } else { Phase::Failed };
    !ok && skipped
}

fn lighting_write(lighting: &Lighting) -> Option<LightingWrite> {
    Some(match host_lighting(lighting) {
        HostLighting::HandBack => return None,
        HostLighting::Paint(color) => LightingWrite {
            method: LightingMethod::Auto,
            color,
            animation: None,
        },
        HostLighting::Animate(animation) => LightingWrite {
            method: LightingMethod::Auto,
            color: animation.primary.color,
            animation: Some(animation),
        },
    })
}

async fn drive(access: &DeviceAccess, choice: &Choice, channel: &SharedChannel) -> bool {
    let Some(turn) = SESSION.begin(&choice.route) else {
        return false;
    };
    let Some(write) = lighting_write(&choice.lighting) else {
        return false;
    };
    let device_io = access.device_io.clone();
    let registry = access.registry.clone();
    let current = channel.clone();
    let available = move || device_io.allows_io() && channel_is_current(&registry, &current);
    if !available() {
        return false;
    }
    rgb_wake::stop_for_replace(&choice.route).await;
    let _guard = access.receiver_access.acquire_for_io().await;
    if !available() {
        return false;
    }
    let (lease, painted) = match write
        .resume_at_index(
            channel,
            choice.feature_index,
            choice.unit,
            || false,
            &available,
        )
        .await
    {
        Ok(CachedResume::Painted(lease)) => (lease, true),
        // The claim is on the device and the restore write failed. Record
        // the lease even when reconciliation already skipped its paint:
        // leaving restores the previous flags, and `false` makes
        // [`finish_stamp`] paint the ordinary way.
        Ok(CachedResume::ClaimHeld(lease)) => (lease, false),
        Err(error) => {
            debug!(?error, "rgb resume skipped");
            return false;
        }
    };
    let previous = lease.previous();
    let feature_index = lease.feature_index();
    let current_turn = turn.is_current();
    turn.record(&choice.route, channel.downgrade(), lease);
    if painted && current_turn {
        rgb_wake::arm(&choice.route, channel, feature_index, previous);
    }
    painted
}

/// Resume control of the keyboard `link` names, when this session already
/// knows it. Returns immediately. A miss does nothing: the reconciliation
/// paints as it does today.
pub(crate) fn on_link(link: &RgbLinkNotice) {
    let Some(installed) = access().as_ref().cloned() else {
        return;
    };
    let Some(choice) = choose(link, &installed) else {
        return;
    };
    let Some(channel) = connection_for(link, &choice.route, &installed) else {
        return;
    };
    let generation = begin_stamp(&choice.route, choice.lighting.clone());
    debug!(
        slot = link.slot,
        wpid = format_args!("{:04x}", link.wpid),
        feature_index = choice.feature_index,
        "rgb resume"
    );
    let route = choice.route.clone();
    let lighting = choice.lighting.clone();
    tokio::spawn(async move {
        let ok = drive(&installed, &choice, &channel).await;
        if finish_stamp(&route, generation, ok) {
            set_lighting_in_background(installed.op(&route), &lighting);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(slot: u8) -> DeviceRoute {
        DeviceRoute::Unifying {
            receiver_uid: format!("resume-{slot}"),
            slot,
        }
    }

    fn lit() -> Lighting {
        Lighting::default()
    }

    #[test]
    fn an_online_known_slot_is_resumed_and_a_mismatch_is_not() {
        let keyboard = route(1);
        let known = [(keyboard.clone(), 0x40b6_u16)];
        let index = |route: &DeviceRoute| (route == &keyboard).then_some(9);
        let same = |route: &DeviceRoute| route == &keyboard;
        let lighting = |route: &DeviceRoute| (route == &keyboard).then(lit);
        let resumed = select(1, 0x40b6, &known, index, same, lighting);
        assert_eq!(resumed.map(|(_, index, _)| index), Some(9));

        assert!(select(1, 0x40b7, &known, index, same, lighting).is_none());
        assert!(select(2, 0x40b6, &known, index, same, lighting).is_none());
        assert!(select(1, 0x40b6, &known, |_| None, same, lighting).is_none());
        assert!(select(1, 0x40b6, &known, index, |_| false, lighting).is_none());
        let off = |_: &DeviceRoute| {
            Some(Lighting {
                enabled: false,
                ..lit()
            })
        };
        assert!(select(1, 0x40b6, &known, index, same, off).is_none());
    }

    #[test]
    fn a_successful_resume_covers_one_reconcile_paint() {
        let route = route(3);
        let lighting = lit();
        let generation = begin_stamp(&route, lighting.clone());
        assert!(!finish_stamp(&route, generation, true));
        assert!(covers(&route, &lighting), "the following reconcile skips");
        assert!(!covers(&route, &lighting), "a later wake still paints");
    }

    #[test]
    fn a_resume_still_running_covers_the_reconcile_that_arrives_first() {
        let route = route(7);
        let lighting = lit();
        let generation = begin_stamp(&route, lighting.clone());
        assert!(covers(&route, &lighting));
        assert!(
            !finish_stamp(&route, generation, true),
            "success after the skip does not paint again"
        );
    }

    #[test]
    fn a_failed_resume_does_not_cover_the_reconcile_paint() {
        let route = route(4);
        let lighting = lit();
        let generation = begin_stamp(&route, lighting.clone());
        assert!(!finish_stamp(&route, generation, false));
        assert!(!covers(&route, &lighting));
    }

    #[test]
    fn a_resume_already_skipped_by_reconcile_paints_when_it_fails() {
        // Also the path after `CachedResume::ClaimHeld`: the claim is
        // recorded for the exit guard, and this still asks for a paint
        // when the skip was already consumed.
        let route = route(5);
        let lighting = lit();
        let generation = begin_stamp(&route, lighting.clone());
        assert!(covers(&route, &lighting));
        assert!(finish_stamp(&route, generation, false));
    }

    #[test]
    fn a_probe_rebroadcast_on_the_same_lease_is_not_resumed() {
        assert!(!notice_writable(true, true, Published::This, true));
    }

    #[test]
    fn a_probe_rebroadcast_on_a_new_receiver_is_resumed() {
        assert!(notice_writable(true, false, Published::Gone, true));
        assert!(
            !notice_writable(true, false, Published::OtherLive, true),
            "a live channel that is not this notice owns the route"
        );
        assert!(!notice_writable(true, false, Published::Gone, false));
    }

    #[test]
    fn an_unsolicited_notice_on_the_open_channel_is_resumed() {
        assert!(notice_writable(false, true, Published::This, true));
    }

    #[test]
    fn a_resume_of_different_lighting_does_not_cover() {
        let route = route(6);
        let lighting = lit();
        let _generation = begin_stamp(&route, lighting);
        let other = Lighting {
            brightness: 40,
            ..lit()
        };
        assert!(!covers(&route, &other));
    }
}
