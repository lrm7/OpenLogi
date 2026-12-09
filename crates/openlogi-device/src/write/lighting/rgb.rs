//! Preflight and compensated ownership for `0x8071` software control: solid
//! Static effects, `0x8081` per-key frames painted under the same claim, and
//! the hand-back a long-lived host owes on exit and when lighting is turned off.

use std::sync::Arc;
use std::time::Duration;

use hidpp::channel::{ChannelError, HidppChannel};
use hidpp::device::Device;
use hidpp::feature::CreatableFeature;
use hidpp::feature::rgb_effects::{
    CLUSTER_EFFECT_PARAM_COUNT, ClusterEffectParams, EFFECT_ID_BREATHING, EFFECT_ID_CYCLE,
    EFFECT_ID_DISABLED, EFFECT_ID_FIXED, EFFECT_ID_RIPPLE, EFFECT_ID_WAVE, EventsNotificationFlags,
    LOCATION_LOGO, PowerModeTarget, RgbEffectsFeature, RgbPersistence, SwControlFlags,
    encode_cluster_effect,
};
use hidpp::protocol::v20::Hidpp20Error;
use openlogi_core::color::Rgb;
use openlogi_core::config::LightingEffect;
use tracing::{debug, info, warn};

use super::{
    FRAME_GAP, HidppOperation, LightingWrite, WriteError, WriteScope, classify_hidpp_error,
    open_feature,
};
use crate::write::unit_id::unit_id;

pub(super) const FEATURE: u16 = 0x8071;

/// How long the cached-index read waits. One attempt: a device that just
/// came online answers in well under this, and a miss returns so the full
/// reconciliation can paint. Not a retry.
const RESUME_ATTEMPT: Duration = Duration::from_millis(750);

#[cfg(test)]
mod tests;

/// `0x8071` software control a lighting write left asserted, with the
/// control and event flags the device reported before that claim.
///
/// A volatile effect shows only while software control is held, so a
/// successful write keeps it. A long-lived host that leaves owes it back
/// through [`release_rgb_control`](super::release_rgb_control): G HUB and
/// Solaar both return LED control to the firmware on exit. Disconnects and
/// crashes cannot send it; the firmware drops volatile state on power loss.
///
/// Every write also records the unit ID the device reported (`0x0003`), so a
/// later write and the release can tell the claimed device from another one
/// paired to the same receiver slot since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbControlLease {
    control: SwControlFlags,
    events: EventsNotificationFlags,
    device: Option<[u8; 4]>,
    feature_index: u8,
}

impl RgbControlLease {
    /// Whether this lease, from a later write through the same connection,
    /// continues `earlier`'s claim: both writes reached the same device. A
    /// write to another device does not, even one that found control already
    /// held, and its flags replace the recorded ones so that device is still
    /// handed back.
    #[must_use]
    pub fn continues(&self, earlier: &Self) -> bool {
        self.device == earlier.device
    }

    /// Index of `0x8071` on the device this claim was taken from.
    #[must_use]
    pub fn feature_index(self) -> u8 {
        self.feature_index
    }

    /// The software-control flags the device had before this claim.
    #[must_use]
    pub fn previous(self) -> crate::write::RgbClaimBytes {
        crate::write::RgbClaimBytes {
            control: self.control.bits(),
            events: self.events.bits(),
        }
    }

    /// Unit ID (`0x0003`) of the device this claim was taken from.
    ///
    /// `None` when that device has no `0x0003`. A resume compares it with the
    /// device now answering before it writes.
    #[must_use]
    pub fn unit(self) -> Option<[u8; 4]> {
        self.device
    }
}

/// What a cached-index resume left asserted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachedResume {
    /// The claim and the volatile effect are on the device.
    Painted(RgbControlLease),
    /// The claim is on the device and putting the previous flags back failed.
    ///
    /// The caller records the lease, so leaving still restores those flags,
    /// and still paints through the ordinary path. The effect was not applied.
    ClaimHeld(RgbControlLease),
}

/// The `0x8071` effect engine and the Static effect each cluster offers,
/// read before any mutation.
pub(super) struct RgbEngine {
    feature: Arc<RgbEffectsFeature>,
    unit: Option<[u8; 4]>,
    clusters: Vec<Cluster>,
    statics: Vec<(u8, u8)>,
    complete: bool,
}

/// One cluster and the effects `getEffectInfo` listed for it.
struct Cluster {
    index: u8,
    /// `locationEffect` from `getInfo`. `0` is a device that did not name one.
    location: u16,
    effects: Vec<ListedEffect>,
}

/// An effect index discovered on a cluster. The index is per cluster; `id` is
/// the stable `effectId`.
struct ListedEffect {
    index: u8,
    id: u16,
    /// Default period from `getEffectInfo`, or `0` when the device has none.
    period_ms: u16,
}

/// Open `0x8071`, identify the device, and read every cluster's Static
/// effect. `None` when the device has no RGB effect engine.
///
/// Every write reads the unit ID, including one that will find control
/// already held: a device paired into the slot since the last write may be
/// held by this session's earlier claim or by another host, and its lease
/// must name it. The read is part of the read-only preflight, so a failure
/// leaves nothing to roll back.
pub(super) async fn probe(
    channel: &Arc<HidppChannel>,
    index: u8,
    scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
) -> Result<Option<RgbEngine>, WriteError> {
    let opened = scope
        .read(async {
            let mut device = device(channel, index).await?;
            let feature = open_feature::<RgbEffectsFeature>(&mut device).await?;
            Ok((device, feature))
        })
        .await;
    let (mut device, feature) = match opened {
        Ok(opened) => opened,
        Err(WriteError::FeatureUnsupported {
            feature_hex: FEATURE,
        }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let unit = scope
        .read(unit_id(&mut device, HidppOperation::Lighting))
        .await?;
    let clusters = discover(&feature, scope).await?;
    let (statics, complete) = static_effects(&clusters);
    Ok(Some(RgbEngine {
        feature,
        unit,
        clusters,
        statics,
        complete,
    }))
}

impl RgbEngine {
    /// Whether every cluster offers a Static effect, so one claim colours the
    /// whole device without a per-key frame.
    pub(super) fn is_complete(&self) -> bool {
        self.complete
    }

    /// Colour every cluster with its Static effect. Callers check
    /// [`Self::is_complete`] first: a partial engine cannot colour the device
    /// by itself and must fall back before claiming.
    pub(super) async fn apply(
        &self,
        index: u8,
        color: Rgb,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
    ) -> Result<RgbControlLease, WriteError> {
        debug_assert!(self.complete, "a partial engine must not claim alone");
        self.under_control(index, scope, async |_| {
            self.paint_statics(color, scope).await
        })
        .await
    }

    /// Paint a `0x8081` frame under software control. Per-key paint is a
    /// sub-mode of the Static effect: while the firmware owns a cluster, it
    /// draws its own effect over host frames. Every cluster that offers Static
    /// gets it as the base colour first. The first frame after a fresh claim
    /// can land before the firmware leaves onboard mode, so it is replayed
    /// once. Solaar's per-key setting follows the same order.
    pub(super) async fn apply_per_key(
        &self,
        index: u8,
        color: Rgb,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
        paint: impl AsyncFn() -> Result<(), WriteError>,
    ) -> Result<RgbControlLease, WriteError> {
        self.under_control(index, scope, async |fresh| {
            self.paint_statics(color, scope).await?;
            paint().await?;
            if fresh {
                scope.check()?;
                paint().await?;
            }
            Ok(())
        })
        .await
    }

    /// Run `body` under software control, with every cluster that offers
    /// Static set to `base` first, for host frames that outlive one paint.
    /// The returned lease is the caller's to hand back with [`release`].
    pub(super) async fn under_per_key_control(
        &self,
        index: u8,
        base: Rgb,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
        body: impl AsyncFnOnce() -> Result<(), WriteError>,
    ) -> Result<RgbControlLease, WriteError> {
        self.under_control(index, scope, async |_| {
            self.paint_statics(base, scope).await?;
            body().await
        })
        .await
    }

    async fn paint_statics(
        &self,
        color: Rgb,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
    ) -> Result<(), WriteError> {
        let (r, g, b) = color.components();
        let mut params = [0; CLUSTER_EFFECT_PARAM_COUNT];
        params[..3].copy_from_slice(&[r, g, b]);
        for &(cluster, effect) in &self.statics {
            scope.check()?;
            info!(
                feature = "0x8071",
                function = "set_rgb_cluster_effect",
                cluster,
                effect,
                "lighting write"
            );
            let result = self
                .feature
                .set_rgb_cluster_effect(
                    cluster,
                    effect,
                    params,
                    RgbPersistence::VOLATILE,
                    PowerModeTarget::FullPower,
                )
                .await;
            match &result {
                Ok(()) => info!(
                    feature = "0x8071",
                    function = "set_rgb_cluster_effect",
                    cluster,
                    effect,
                    "lighting write ok"
                ),
                Err(error) => warn!(
                    feature = "0x8071",
                    function = "set_rgb_cluster_effect",
                    cluster,
                    effect,
                    ?error,
                    "lighting write failed"
                ),
            }
            result.map_err(classify)?;
            tokio::time::sleep(FRAME_GAP).await;
        }
        scope.check()
    }

    /// Snapshot the control flags, claim every cluster, run `body`, and on any
    /// failure restore the snapshot. `body` learns whether this claim took
    /// control from the firmware rather than finding it already held.
    async fn under_control(
        &self,
        index: u8,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
        body: impl AsyncFnOnce(bool) -> Result<(), WriteError>,
    ) -> Result<RgbControlLease, WriteError> {
        let feature = &self.feature;
        let previous = scope
            .read(async { feature.get_sw_control().await.map_err(classify) })
            .await?;
        scope.check()?;
        let fresh = !previous.control.contains(SwControlFlags::ALL_CLUSTERS);
        // With the host holding power modes the firmware only notifies. The
        // active claim asks for the idle notice. The wake listener switches
        // the events byte when that notice arrives, and restores `previous`
        // on the way out.
        let control = crate::write::claimed_control(previous.control);
        let events = crate::write::active_events();

        // Recovery is owed from BEFORE sending the claim: losing its reply does
        // not mean firmware ignored it. The owner retains this future until all
        // submitted native writes and any compensation finish; no async Drop task.
        info!(
            feature = "0x8071",
            function = "set_sw_control",
            control = control.bits(),
            events = events.bits(),
            fresh,
            "lighting write"
        );
        let result = async {
            let set = feature.set_sw_control(control, events).await;
            match &set {
                Ok(()) => info!(
                    feature = "0x8071",
                    function = "set_sw_control",
                    "lighting write ok"
                ),
                Err(error) => warn!(
                    feature = "0x8071",
                    function = "set_sw_control",
                    ?error,
                    "lighting write failed"
                ),
            }
            set.map_err(classify)?;
            body(fresh).await?;
            scope.check()
        }
        .await;

        if let Err(error) = result {
            // Cancellation/deadline does not cancel compensation. Retirement or
            // suspension does: never send an old snapshot through a replacement.
            let restored = async {
                scope.check_available()?;
                feature
                    .set_sw_control(previous.control, previous.events)
                    .await
                    .map_err(classify)
            }
            .await;
            if let Err(restore_error) = restored {
                warn!(
                    index,
                    ?error,
                    ?restore_error,
                    "RGB control restoration incomplete"
                );
                return Err(restore_error);
            }
            return Err(error);
        }
        // A successful volatile effect needs software control to remain asserted.
        Ok(RgbControlLease {
            control: previous.control,
            events: previous.events,
            device: self.unit,
            feature_index: self.feature.feature_index(),
        })
    }
}

/// Return the cluster control in `lease` to the firmware. Clears only
/// [`SwControlFlags::ALL_CLUSTERS`] and keeps the other flags the device had
/// before the claim. A lease taken while an earlier process still held
/// control, such as an agent that never handed it back, therefore still
/// releases it.
///
/// The lease is released only to the device that still reports the unit ID
/// it recorded. Another device on the route, such as one paired to the same
/// receiver slot since, is not one this lease claimed; it is left alone with
/// [`WriteError::DeviceNotFound`]. A lease from a device without `0x0003`
/// goes to a device that still has none.
pub(super) async fn release(
    channel: &Arc<HidppChannel>,
    index: u8,
    lease: RgbControlLease,
    scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
) -> Result<(), WriteError> {
    let mut device = scope.read(device(channel, index)).await?;
    if scope
        .read(unit_id(&mut device, HidppOperation::Lighting))
        .await?
        != lease.device
    {
        debug!(
            index,
            "another device answers on the route; leaving its RGB control"
        );
        return Err(WriteError::DeviceNotFound);
    }
    scope.check()?;
    let feature = scope
        .read(open_feature::<RgbEffectsFeature>(&mut device))
        .await?;
    scope.check()?;
    feature
        .set_sw_control(
            lease.control.difference(SwControlFlags::ALL_CLUSTERS),
            lease.events,
        )
        .await
        .map_err(classify)?;
    debug!(index, "returned 0x8071 cluster control to the firmware");
    Ok(())
}

/// Clear [`SwControlFlags::ALL_CLUSTERS`] when the device currently holds it,
/// and leave every other control and event flag as reported. Sends nothing
/// when cluster control is already with the firmware, so an onboard effect
/// stays where it is. `FeatureUnsupported` when the device has no `0x8071`.
///
/// This is the hand-back for a connection this session did not record a lease
/// on (a replug, or lighting that was already off). A lease this session does
/// hold is released with [`release`], which restores the flags from before
/// that claim instead of the flags currently reported.
pub(super) async fn release_cluster_control_if_held(
    channel: &Arc<HidppChannel>,
    index: u8,
    scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
) -> Result<(), WriteError> {
    let feature = scope
        .read(async {
            let mut device = device(channel, index).await?;
            open_feature::<RgbEffectsFeature>(&mut device).await
        })
        .await?;
    let current = scope
        .read(async { feature.get_sw_control().await.map_err(classify) })
        .await?;
    if !current.control.contains(SwControlFlags::ALL_CLUSTERS) {
        debug!(index, "0x8071 cluster control is already with the firmware");
        return Ok(());
    }
    scope.check()?;
    feature
        .set_sw_control(
            current.control.difference(SwControlFlags::ALL_CLUSTERS),
            current.events,
        )
        .await
        .map_err(classify)?;
    debug!(
        index,
        "returned held 0x8071 cluster control to the firmware"
    );
    Ok(())
}

async fn device(channel: &Arc<HidppChannel>, index: u8) -> Result<Device, WriteError> {
    Device::new(Arc::clone(channel), index)
        .await
        .map_err(|_| WriteError::DeviceUnreachable { index })
}

/// Every cluster's location and effect list. Reading stops at the count the
/// cluster reported; the effect index is whatever `getEffectInfo` echoed.
async fn discover(
    feature: &RgbEffectsFeature,
    scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
) -> Result<Vec<Cluster>, WriteError> {
    let info = scope
        .read(async { feature.get_device_info().await.map_err(classify) })
        .await?;
    let mut clusters = Vec::with_capacity(usize::from(info.cluster_count));
    for cluster in 0..info.cluster_count {
        let info = scope
            .read(async { feature.get_cluster_info(cluster).await.map_err(classify) })
            .await?;
        let mut effects = Vec::with_capacity(usize::from(info.effects_number));
        for effect in 0..info.effects_number {
            let info = scope
                .read(async {
                    feature
                        .get_effect_info(cluster, effect)
                        .await
                        .map_err(classify)
                })
                .await?;
            effects.push(ListedEffect {
                index: effect,
                id: info.effect_id,
                period_ms: info.effect_period,
            });
        }
        clusters.push(Cluster {
            index: cluster,
            location: info.location,
            effects,
        });
    }
    Ok(clusters)
}

/// Each cluster's Static effect `(cluster, effect index)`, and whether every
/// cluster has one. A device that reports no clusters is never complete.
fn static_effects(clusters: &[Cluster]) -> (Vec<(u8, u8)>, bool) {
    let mut statics = Vec::with_capacity(clusters.len());
    let mut complete = !clusters.is_empty();
    for cluster in clusters {
        match cluster
            .effects
            .iter()
            .find(|effect| effect.id == EFFECT_ID_FIXED)
        {
            Some(effect) => statics.push((cluster.index, effect.index)),
            None => complete = false,
        }
    }
    (statics, complete)
}

impl RgbEngine {
    /// Play `animation` on the clusters that list it. `Ok(None)` when no
    /// cluster lists the effect it was asked for, so the caller can fall back
    /// to a solid colour without having claimed software control.
    ///
    /// A logo cluster (`locationEffect` 2) uses `animation.logo` when that is
    /// set, and the primary effect otherwise. A cluster that does not list
    /// the requested id gets a fixed colour when it has one, so software
    /// control does not leave that zone on whatever the firmware last drew.
    pub(super) async fn apply_animation(
        &self,
        index: u8,
        animation: &super::RgbAnimation,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
    ) -> Result<Option<RgbControlLease>, WriteError> {
        let Some(writes) = self.plan(animation) else {
            return Ok(None);
        };
        // The claim stops the onboard effect before the first cluster write
        // lands. On a fresh claim that write can be ignored, the same way the
        // first per-key frame can, so it is sent again. Control was already
        // held: one write is enough. The repeat is the same volatile effect.
        self.under_control(index, scope, async |fresh| {
            self.write_effects(&writes, scope).await?;
            if fresh {
                info!(
                    feature = "0x8071",
                    "replaying cluster effects after a fresh claim"
                );
                scope.check()?;
                self.write_effects(&writes, scope).await?;
            }
            Ok(())
        })
        .await
        .map(Some)
    }

    /// Repaint without touching software control. The caller already holds the
    /// claim. `fallback` colours a Static effect when no cluster lists the
    /// animation.
    pub(super) async fn repaint_held(
        &self,
        lighting: &super::HostLighting,
        fallback: Option<Rgb>,
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
    ) -> Result<(), WriteError> {
        match lighting {
            super::HostLighting::HandBack => Ok(()),
            super::HostLighting::Paint(color) => self.paint_statics(*color, scope).await,
            super::HostLighting::Animate(animation) => {
                if let Some(writes) = self.plan(animation) {
                    self.write_effects(&writes, scope).await
                } else if let Some(color) = fallback {
                    self.paint_statics(color, scope).await
                } else {
                    Ok(())
                }
            }
        }
    }

    async fn write_effects(
        &self,
        writes: &[(u8, u8, [u8; 10])],
        scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
    ) -> Result<(), WriteError> {
        for &(cluster, effect, params) in writes {
            scope.check()?;
            info!(
                feature = "0x8071",
                function = "set_rgb_cluster_effect",
                cluster,
                effect,
                "lighting write"
            );
            let result = self
                .feature
                .set_rgb_cluster_effect(
                    cluster,
                    effect,
                    params,
                    RgbPersistence::VOLATILE,
                    PowerModeTarget::FullPower,
                )
                .await;
            match &result {
                Ok(()) => info!(
                    feature = "0x8071",
                    function = "set_rgb_cluster_effect",
                    cluster,
                    effect,
                    "lighting write ok"
                ),
                Err(error) => warn!(
                    feature = "0x8071",
                    function = "set_rgb_cluster_effect",
                    cluster,
                    effect,
                    ?error,
                    "lighting write failed"
                ),
            }
            result.map_err(classify)?;
            tokio::time::sleep(FRAME_GAP).await;
        }
        Ok(())
    }

    fn plan(&self, animation: &super::RgbAnimation) -> Option<Vec<(u8, u8, [u8; 10])>> {
        let mut writes = Vec::new();
        let mut played = false;
        for cluster in &self.clusters {
            let requested = if cluster.location == LOCATION_LOGO {
                animation.logo.unwrap_or(animation.primary)
            } else {
                animation.primary
            };
            if let Some(id) = effect_id(requested.kind)
                && let Some(found) = cluster.effects.iter().find(|effect| effect.id == id)
            {
                let period_ms = if requested.period_ms == 0 && found.period_ms != 0 {
                    found.period_ms
                } else {
                    requested.period_ms
                };
                let Some(params) = encode_cluster_effect(id, &effect_params(requested, period_ms))
                else {
                    continue;
                };
                writes.push((cluster.index, found.index, params));
                played = true;
                continue;
            }
            let Some(found) = cluster
                .effects
                .iter()
                .find(|effect| effect.id == EFFECT_ID_FIXED)
            else {
                continue;
            };
            let params = encode_cluster_effect(
                EFFECT_ID_FIXED,
                &effect_params(
                    super::RgbClusterEffect {
                        kind: LightingEffect::Static,
                        ramp: 0,
                        ..requested
                    },
                    0,
                ),
            );
            if let Some(params) = params {
                writes.push((cluster.index, found.index, params));
            }
        }
        played.then_some(writes)
    }
}

fn effect_id(kind: LightingEffect) -> Option<u16> {
    Some(match kind {
        LightingEffect::Disabled => EFFECT_ID_DISABLED,
        LightingEffect::Static => EFFECT_ID_FIXED,
        LightingEffect::Breathe => EFFECT_ID_BREATHING,
        LightingEffect::Cycle => EFFECT_ID_CYCLE,
        LightingEffect::Wave => EFFECT_ID_WAVE,
        LightingEffect::Ripple => EFFECT_ID_RIPPLE,
        LightingEffect::Onboard => return None,
    })
}

fn effect_params(effect: super::RgbClusterEffect, period_ms: u16) -> ClusterEffectParams {
    let (red, green, blue) = effect.color.components();
    ClusterEffectParams {
        color: [red, green, blue],
        period_ms,
        intensity: effect.intensity,
        saturation: effect.saturation,
        direction: effect.direction,
        form: effect.form,
        ramp: effect.ramp,
    }
}

/// Claim `0x8071` at `feature_index` and paint `write` without asking the
/// root feature for that index.
///
/// `expected_unit` is the unit ID on the lease this session already holds.
/// It is read again, through `0x0003`, before any `0x8071` write. A different
/// ID, or a read that fails, returns before [`RgbEffectsFeature::set_sw_control`].
/// The read that checks the index uses [`RESUME_ATTEMPT`], as does the unit
/// read. A broken pipe, a timeout, or an invalid index returns the same way.
/// After a claim lands, a later failure restores the flags read before it.
/// When that restore also fails, [`CachedResume::ClaimHeld`] carries the
/// lease: the caller records it so the claim still has an owner.
pub(super) async fn resume_cached(
    write: LightingWrite,
    shared: &crate::SharedChannel,
    feature_index: u8,
    expected_unit: Option<[u8; 4]>,
    cancelled: impl Fn() -> bool,
    available: impl Fn() -> bool,
) -> Result<CachedResume, WriteError> {
    let channel = Arc::clone(shared.channel());
    let index = shared.device_index();
    let unit = read_unit(&channel, index).await?;
    if unit != expected_unit {
        debug!(?expected_unit, ?unit, "rgb resume skipped");
        return Err(WriteError::DeviceNotFound);
    }
    let feature = RgbEffectsFeature::new(Arc::clone(&channel), index, feature_index);
    let previous = match feature.get_sw_control_within(RESUME_ATTEMPT).await {
        Ok(previous) => previous,
        Err(error) => {
            debug!(?error, "rgb resume skipped");
            return Err(classify(error));
        }
    };
    let scope = WriteScope {
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        cancelled,
        available,
    };
    scope.check()?;
    let fresh = !previous.control.contains(SwControlFlags::ALL_CLUSTERS);
    let control = crate::write::claimed_control(previous.control);
    let events = crate::write::active_events();
    info!(
        feature = "0x8071",
        function = "set_sw_control",
        control = control.bits(),
        events = events.bits(),
        "lighting write"
    );
    if let Err(error) = feature.set_sw_control(control, events).await {
        debug!(?error, "rgb resume skipped");
        return Err(classify(error));
    }
    info!(
        feature = "0x8071",
        function = "set_sw_control",
        "lighting write ok"
    );
    let color = write.color;
    let host = match write.animation {
        Some(animation) => super::HostLighting::Animate(animation),
        None => super::HostLighting::Paint(color),
    };
    let painted = paint_claimed(&channel, index, feature_index, &host, color, fresh, &scope).await;
    let lease = RgbControlLease {
        control: previous.control,
        events: previous.events,
        device: unit,
        feature_index,
    };
    match painted {
        Ok(()) => Ok(CachedResume::Painted(lease)),
        Err(error) => {
            if let Err(restore_error) = feature
                .set_sw_control(previous.control, previous.events)
                .await
            {
                // The claim is on the device and the previous flags did not
                // go back. Returning the lease is what keeps it owned: the
                // caller records it for the exit guard, and a failed resume
                // still lets reconciliation paint, including when that
                // reconciliation already skipped.
                debug!(?error, ?restore_error, "rgb resume skipped");
                return Ok(CachedResume::ClaimHeld(lease));
            }
            Err(error)
        }
    }
}

/// The unit ID now answering on `index`, read once and bounded by
/// [`RESUME_ATTEMPT`]. `Ok(None)` is a device with no `0x0003`.
async fn read_unit(channel: &Arc<HidppChannel>, index: u8) -> Result<Option<[u8; 4]>, WriteError> {
    let root = hidpp::feature::root::RootFeature::new(Arc::clone(channel), index, 0);
    let found = match root.get_feature_within(0x0003, RESUME_ATTEMPT).await {
        Ok(found) => found,
        Err(error) => {
            debug!(?error, "rgb resume skipped");
            return Err(classify_feature(error, 0x0003));
        }
    };
    let Some(found) = found else {
        return Ok(None);
    };
    let info = hidpp::feature::device_information::DeviceInformationFeature::new(
        Arc::clone(channel),
        index,
        found.index,
    );
    match info.get_device_info_within(RESUME_ATTEMPT).await {
        Ok(info) => Ok(Some(info.unit_id)),
        Err(error) => {
            debug!(?error, "rgb resume skipped");
            Err(classify_feature(error, 0x0003))
        }
    }
}

/// Discover and paint after the claim. The unit ID was already checked.
/// `Err` leaves the caller to restore.
async fn paint_claimed(
    channel: &Arc<HidppChannel>,
    index: u8,
    feature_index: u8,
    host: &super::HostLighting,
    color: Rgb,
    fresh: bool,
    scope: &WriteScope<impl Fn() -> bool, impl Fn() -> bool>,
) -> Result<(), WriteError> {
    let paint_on = RgbEffectsFeature::new(Arc::clone(channel), index, feature_index);
    let clusters = discover(&paint_on, scope).await?;
    let (statics, complete) = static_effects(&clusters);
    if !complete {
        debug!("rgb resume skipped");
        return Err(WriteError::FeatureUnsupported {
            feature_hex: FEATURE,
        });
    }
    let engine = RgbEngine {
        feature: Arc::new(paint_on),
        unit: None,
        clusters,
        statics,
        complete,
    };
    engine.repaint_held(host, Some(color), scope).await?;
    if fresh {
        info!(
            feature = "0x8071",
            "replaying cluster effects after a fresh claim"
        );
        scope.check()?;
        engine.repaint_held(host, Some(color), scope).await?;
    }
    Ok(())
}

fn classify(error: Hidpp20Error) -> WriteError {
    classify_feature(error, FEATURE)
}

fn classify_feature(error: Hidpp20Error, feature_hex: u16) -> WriteError {
    match error {
        Hidpp20Error::Channel(ChannelError::Timeout) => WriteError::RequestTimedOut {
            operation: HidppOperation::Lighting,
        },
        other => classify_hidpp_error(other, HidppOperation::Lighting, feature_hex),
    }
}
