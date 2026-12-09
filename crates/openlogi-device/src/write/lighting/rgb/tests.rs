use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use openlogi_core::color::Rgb;

use crate::channel::scripted::{ScriptedRawHidChannel, feature_error, scripted_channel};
use crate::write::lighting::rgb::RgbControlLease;
use crate::write::{
    CachedResume, HidppFeatureErrorKind, HidppOperation, LightingMethod, LightingWrite,
    RgbAnimation, RgbClaimBytes, RgbClusterEffect, WriteError, apply_lighting_off,
    period_for_effect, release_rgb_control,
};
use crate::{DeviceRoute, SharedChannel};
use hidpp::feature::rgb_effects::{EventsNotificationFlags, SwControlFlags};
use openlogi_core::config::LightingEffect;

fn write() -> LightingWrite {
    LightingWrite {
        method: LightingMethod::Auto,
        color: Rgb::new(0x17, 0x82, 0xc4),
        animation: None,
    }
}

async fn device(
    respond: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static,
) -> (SharedChannel, crate::replay::ReplayChannelHandle) {
    let (raw, handle) = ScriptedRawHidChannel::with_dynamic_responder(respond);
    let channel = scripted_channel(raw).await;
    (
        SharedChannel::new(
            channel,
            DeviceRoute::Unifying {
                receiver_uid: "rgb-test".into(),
                slot: 3,
            },
        ),
        handle,
    )
}

// Nonzero pre-existing control/event flags catch restoring zero, clearing
// unrelated bits on claim, or mistakenly treating the claim as the snapshot.
const PREVIOUS: [u8; 3] = [1, 0x82, 0x45];
/// `ALL_CLUSTERS` and `POWER_MODES`, events `0x04` (the idle notice only).
const CLAIM: [u8; 3] = [1, 0x83, 0x04];

fn is_control(request: &[u8], payload: [u8; 3]) -> bool {
    request[2] == 8 && request[3] >> 4 == 5 && request[4..7] == payload
}

fn is_effect(request: &[u8]) -> bool {
    request[2] == 8 && request[3] >> 4 == 1
}

fn control_writes(reports: &[Vec<u8>]) -> Vec<&[u8]> {
    reports
        .iter()
        .filter(|r| r[2] == 8 && r[3] >> 4 == 5 && r[4] == 1)
        .map(|r| &r[4..7])
        .collect()
}

fn assert_no_fallback(reports: &[Vec<u8>]) {
    assert!(
        reports
            .iter()
            .all(|r| !(r[2] == 0 && r[3] >> 4 == 0 && r[4..6] == [0x80, 0x81])),
        "must not fall back after a claim"
    );
}

fn is_paint(request: &[u8]) -> bool {
    request[2] == 7 && request[3] >> 4 == 6
}

fn is_frame_end(request: &[u8]) -> bool {
    request[2] == 7 && request[3] >> 4 == 7
}

/// The unit ID [`response`] reports through `0x0003`.
const UNIT: [u8; 4] = [0xa1, 0xb2, 0xc3, 0xd4];
/// The unit ID of another device paired to the same receiver slot.
const OTHER_UNIT: [u8; 4] = [1, 2, 3, 4];

fn lease(control: u8, device: Option<[u8; 4]>) -> RgbControlLease {
    RgbControlLease {
        control: SwControlFlags::from_bits_retain(control),
        events: EventsNotificationFlags::from_bits_retain(PREVIOUS[2]),
        device,
        feature_index: 8,
    }
}

#[test]
fn ripple_outside_2_to_200_ms_asks_the_device_for_its_period() {
    assert_eq!(period_for_effect(LightingEffect::Ripple, 5000), 0);
    assert_eq!(period_for_effect(LightingEffect::Ripple, 1), 0);
    assert_eq!(period_for_effect(LightingEffect::Ripple, 50), 50);
    assert_eq!(period_for_effect(LightingEffect::Ripple, 0), 0);
    assert_eq!(period_for_effect(LightingEffect::Wave, 5000), 5000);
}

#[test]
fn claim_takes_power_modes_and_the_idle_notice() {
    assert_eq!(CLAIM[1] & !PREVIOUS[1], SwControlFlags::ALL_CLUSTERS.bits());
    assert_ne!(CLAIM[1] & SwControlFlags::POWER_MODES.bits(), 0);
    assert_eq!(
        CLAIM[2],
        EventsNotificationFlags::NO_USER_ACTIVITY_TIMEOUT.bits()
    );
}

fn is_unit_id_read(request: &[u8]) -> bool {
    request[2] == 9 && request[3] >> 4 == 0
}

/// `respond`, but the device reports `unit` as its unit ID, or has no
/// `0x0003` at all with `None`.
fn unit(
    respond: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static,
    unit: Option<[u8; 4]>,
) -> impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static {
    move |request| {
        let mut reply = respond(request)?;
        match unit {
            None if request[2] == 0 && request[3] >> 4 == 0 && request[4..6] == [0, 3] => {
                reply[4] = 0;
            }
            Some(unit) if is_unit_id_read(request) => reply[5..9].copy_from_slice(&unit),
            _ => {}
        }
        Some(reply)
    }
}

/// Cluster 1 offers no Static effect, so `0x8071` alone cannot colour the
/// device; with `empty`, the device reports no clusters at all.
fn partial(empty: bool) -> impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static {
    move |request| {
        let mut reply = response(request)?;
        if request[2] == 8 && request[3] >> 4 == 0 {
            if empty && request[4..6] == [0xff, 0xff] {
                reply[6] = 0;
            }
            if !empty && request[4..6] == [1, 0] {
                reply[6..8].copy_from_slice(&2u16.to_be_bytes());
            }
        }
        Some(reply)
    }
}

/// `respond`, but the device already reports cluster control as held.
fn held(
    respond: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static,
) -> impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static {
    move |request| {
        let mut reply = respond(request)?;
        if request[2] == 8 && request[3] >> 4 == 5 && request[4] == 0 {
            reply[5] |= 1;
        }
        Some(reply)
    }
}

#[tokio::test]
async fn rgb_success_preflights_every_cluster_and_keeps_software_control() {
    let (shared, handle) = device(response).await;
    write().apply_on(&shared, || false, || true).await.unwrap();
    let reports = handle.written_reports();
    assert!(
        reports.iter().all(|r| r[1] == 3),
        "receiver slot is not the direct index"
    );
    assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
    let claim = reports.iter().position(|r| is_control(r, CLAIM)).unwrap();
    let last_info = reports
        .iter()
        .rposition(|r| r[2] == 8 && r[3] >> 4 == 0)
        .unwrap();
    assert!(
        last_info < claim,
        "all discovery precedes the first mutation"
    );
    let effects: Vec<_> = reports.iter().filter(|r| is_effect(r)).collect();
    assert_eq!(effects.len(), 2);
    for (report, (cluster, effect)) in effects.iter().zip([(0, 1), (1, 0)]) {
        assert_eq!(&report[4..9], &[cluster, effect, 0x17, 0x82, 0xc4]);
        assert_eq!(report[16], 1, "volatile, full-power effects only");
    }
    assert_no_fallback(&reports);
}

#[tokio::test]
async fn rgb_per_key_paints_under_a_compensated_claim_with_a_static_base() {
    for (method, empty) in [
        (LightingMethod::Auto, false),
        (LightingMethod::Auto, true),
        (LightingMethod::PerKeyV2, false),
    ] {
        let (shared, handle) = device(partial(empty)).await;
        let lease = LightingWrite { method, ..write() }
            .apply_on(&shared, || false, || true)
            .await
            .unwrap();
        assert_eq!(lease, Some(self::lease(PREVIOUS[1], Some(UNIT))));
        let reports = handle.written_reports();
        assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
        let claim = reports.iter().position(|r| is_control(r, CLAIM)).unwrap();
        let last_read = reports
            .iter()
            .rposition(|r| r[3] >> 4 == 0 && matches!(r[2], 7 | 8))
            .unwrap();
        assert!(
            last_read < claim,
            "zone and cluster discovery precede the claim"
        );

        // The Static base goes only on the cluster that offers it.
        let effects: Vec<_> = reports.iter().filter(|r| is_effect(r)).collect();
        let expected: &[[u8; 5]] = if empty {
            &[]
        } else {
            &[[0, 1, 0x17, 0x82, 0xc4]]
        };
        assert_eq!(
            effects.iter().map(|r| &r[4..9]).collect::<Vec<_>>(),
            expected.iter().map(<[u8; 5]>::as_slice).collect::<Vec<_>>()
        );

        // A fresh claim replays the first frame once.
        let paints: Vec<_> = reports.iter().filter(|r| is_paint(r)).collect();
        assert_eq!(paints.len(), 2);
        assert!(paints.iter().all(|r| r[4..9] == [0x17, 0x82, 0xc4, 1, 4]));
        let frame_ends: Vec<_> = reports.iter().filter(|r| is_frame_end(r)).collect();
        assert_eq!(frame_ends.len(), 2);
        assert!(
            frame_ends.iter().all(|r| r[4..7] == [0, 0, 0]),
            "0x8081 frameEnd uses persistence 0 for RAM only"
        );
        let first_paint = reports.iter().position(|r| is_paint(r)).unwrap();
        assert!(claim < first_paint, "per-key frames follow the claim");
    }
}

#[tokio::test]
async fn rgb_per_key_under_held_control_paints_once() {
    let (shared, handle) = device(held(partial(false))).await;
    let lease = write().apply_on(&shared, || false, || true).await.unwrap();
    assert_eq!(lease, Some(self::lease(CLAIM[1], Some(UNIT))));
    let reports = handle.written_reports();
    assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
    assert_eq!(reports.iter().filter(|r| is_paint(r)).count(), 1);
    assert_eq!(reports.iter().filter(|r| is_frame_end(r)).count(), 1);
}

#[tokio::test]
async fn rgb_per_key_failure_restores_the_snapshot() {
    let respond = partial(false);
    let (shared, handle) = device(move |request| {
        if is_paint(request) {
            return Some(feature_error(request, 9));
        }
        respond(request)
    })
    .await;
    let error = write()
        .apply_on(&shared, || false, || true)
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            WriteError::HidppFeature {
                feature_hex: 0x8081,
                ..
            }
        ),
        "{error:?}"
    );
    let reports = handle.written_reports();
    assert_eq!(
        control_writes(&reports),
        [CLAIM.as_slice(), PREVIOUS.as_slice()]
    );
    assert!(
        reports
            .iter()
            .all(|r| !(r[2] == 0 && r[4..6] == [0x80, 0x80])),
        "a failure after the claim must not fall back to 0x8080"
    );
}

#[tokio::test]
async fn rgb_per_key_without_an_effect_engine_never_claims() {
    let (shared, handle) = device(|request| {
        let mut reply = response(request)?;
        if request[2] == 0 && request[3] >> 4 == 0 && request[4..6] == [0x80, 0x71] {
            reply[4] = 0;
        }
        Some(reply)
    })
    .await;
    let lease = write().apply_on(&shared, || false, || true).await.unwrap();
    assert_eq!(lease, None);
    let reports = handle.written_reports();
    assert!(
        reports.iter().all(|r| r[2] != 8),
        "no 0x8071 request at all"
    );
    assert_eq!(reports.iter().filter(|r| is_paint(r)).count(), 1);
}

#[tokio::test]
async fn rgb_per_key_retirement_stops_the_frame_between_requests() {
    for engine in [true, false] {
        let current = Arc::new(AtomicBool::new(true));
        let retire = Arc::clone(&current);
        let respond = partial(false);
        let (shared, handle) = device(move |request| {
            if is_paint(request) {
                retire.store(false, Ordering::Release);
            }
            let mut reply = respond(request)?;
            if !engine && request[2] == 0 && request[3] >> 4 == 0 && request[4..6] == [0x80, 0x71] {
                reply[4] = 0;
            }
            Some(reply)
        })
        .await;
        let error = write()
            .apply_on(&shared, || false, || current.load(Ordering::Acquire))
            .await
            .unwrap_err();
        assert_eq!(error, WriteError::DeviceNotFound);
        let reports = handle.written_reports();
        assert_eq!(reports.iter().filter(|r| is_paint(r)).count(), 1);
        assert!(
            !reports.iter().any(|r| is_frame_end(r)),
            "no request after retirement, engine={engine}"
        );
        let claims: &[&[u8]] = if engine { &[&CLAIM] } else { &[] };
        assert_eq!(
            control_writes(&reports),
            claims,
            "no cleanup through a retired channel"
        );
    }
}

#[tokio::test]
async fn rgb_partial_engine_without_per_key_falls_back_before_claiming() {
    let respond = partial(false);
    let (shared, handle) = device(move |request| {
        let mut reply = respond(request)?;
        if request[2] == 0 && request[3] >> 4 == 0 && request[4..6] == [0x80, 0x81] {
            reply[4] = 0;
        }
        Some(reply)
    })
    .await;
    let error = write()
        .apply_on(&shared, || false, || true)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        WriteError::FeatureUnsupported {
            feature_hex: 0x8080
        }
    );
    let reports = handle.written_reports();
    assert!(control_writes(&reports).is_empty());
    assert!(reports.iter().all(|r| !is_effect(r)));
}

#[tokio::test]
async fn rgb_release_clears_only_cluster_control_and_keeps_the_events() {
    for already_held in [false, true] {
        let (shared, handle) = if already_held {
            device(held(response)).await
        } else {
            device(response).await
        };
        let lease = write()
            .apply_on(&shared, || false, || true)
            .await
            .unwrap()
            .unwrap();
        // Every write identifies the device, held control or not.
        let previous = if already_held { CLAIM[1] } else { PREVIOUS[1] };
        assert_eq!(lease, self::lease(previous, Some(UNIT)));

        release_rgb_control(&shared, lease, || true).await.unwrap();
        let reports = handle.written_reports();
        assert_eq!(
            control_writes(&reports),
            [CLAIM.as_slice(), PREVIOUS.as_slice()],
            "a lease taken over a stale claim still hands the clusters back"
        );
    }
}

#[tokio::test]
async fn rgb_release_never_writes_through_a_retired_channel() {
    let (shared, handle) = device(response).await;
    let lease = write()
        .apply_on(&shared, || false, || true)
        .await
        .unwrap()
        .unwrap();
    let error = release_rgb_control(&shared, lease, || false)
        .await
        .unwrap_err();
    assert_eq!(error, WriteError::DeviceNotFound);
    assert_eq!(
        control_writes(&handle.written_reports()),
        [CLAIM.as_slice()]
    );
}

#[tokio::test]
async fn rgb_cancellation_after_claim_or_last_effect_restores_the_snapshot() {
    for after_claim in [true, false] {
        let cancel = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&cancel);
        let (shared, handle) = device(move |request| {
            if (after_claim && is_control(request, CLAIM))
                || (!after_claim && is_effect(request) && request[4] == 1)
            {
                trigger.store(true, Ordering::Release);
            }
            response(request)
        })
        .await;
        let error = write()
            .apply_on(&shared, || cancel.load(Ordering::Acquire), || true)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            WriteError::RequestTimedOut {
                operation: HidppOperation::Lighting
            }
        );
        let reports = handle.written_reports();
        assert_eq!(
            control_writes(&reports),
            [CLAIM.as_slice(), PREVIOUS.as_slice()]
        );
        assert_no_fallback(&reports);
    }
}

#[tokio::test]
async fn rgb_lost_claim_reply_still_requires_rollback() {
    let (shared, handle) = device(|request| {
        if is_control(request, CLAIM) {
            None
        } else {
            response(request)
        }
    })
    .await;
    let error = write()
        .apply_on(&shared, || false, || true)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        WriteError::RequestTimedOut {
            operation: HidppOperation::Lighting
        }
    );
    let reports = handle.written_reports();
    assert_eq!(
        control_writes(&reports),
        [CLAIM.as_slice(), PREVIOUS.as_slice()]
    );
    assert!(reports.iter().all(|r| !is_effect(r)));
    assert_no_fallback(&reports);
}

#[tokio::test]
async fn rgb_write_failure_restores_and_cleanup_failure_is_not_hidden() {
    for restore_fails in [false, true] {
        let (shared, handle) = device(move |request| {
            if is_effect(request) {
                return Some(feature_error(request, 9));
            }
            if restore_fails && is_control(request, PREVIOUS) {
                return Some(feature_error(request, 8));
            }
            response(request)
        })
        .await;
        let error = write()
            .apply_on(&shared, || false, || true)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            WriteError::HidppFeature {
                operation: HidppOperation::Lighting,
                feature_hex: 0x8071,
                kind: if restore_fails {
                    HidppFeatureErrorKind::Busy
                } else {
                    HidppFeatureErrorKind::Unsupported
                },
            }
        );
        let reports = handle.written_reports();
        assert_eq!(
            control_writes(&reports),
            [CLAIM.as_slice(), PREVIOUS.as_slice()]
        );
        assert_no_fallback(&reports);
    }
}

#[tokio::test]
async fn rgb_retirement_stops_further_writes_including_stale_cleanup() {
    let current = Arc::new(AtomicBool::new(true));
    let retire = Arc::clone(&current);
    let (shared, handle) = device(move |request| {
        if is_effect(request) {
            retire.store(false, Ordering::Release);
        }
        response(request)
    })
    .await;
    let error = write()
        .apply_on(&shared, || false, || current.load(Ordering::Acquire))
        .await
        .unwrap_err();
    assert_eq!(error, WriteError::DeviceNotFound);
    let reports = handle.written_reports();
    assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
    assert_eq!(reports.iter().filter(|r| is_effect(r)).count(), 1);
    assert_no_fallback(&reports);
}

fn response(request: &[u8]) -> Option<Vec<u8>> {
    let mut reply = vec![0; 20];
    reply[..4].copy_from_slice(&request[..4]);
    reply[0] = 0x11;
    match (request[2], request[3] >> 4) {
        (0, 1) => reply[4] = 4,
        (0, 0) => {
            reply[4] = match &request[4..6] {
                [0x80, 0x71] => 8,
                [0x80, 0x81] => 7,
                [0x00, 0x03] => 9,
                _ => 0,
            }
        }
        (9, 0) => {
            reply[4] = 1;
            reply[5..9].copy_from_slice(&UNIT);
        }
        (8, 0) => {
            reply[4..7].copy_from_slice(&request[4..7]);
            match (request[4], request[5]) {
                (0xff, 0xff) => reply[6] = 2,
                (0, 0xff) => reply[8] = 2,
                (1, 0xff) => reply[8] = 1,
                (cluster @ (0 | 1), effect) => {
                    let id: u16 = if (cluster, effect) == (0, 1) || (cluster, effect) == (1, 0) {
                        1
                    } else {
                        2
                    };
                    reply[6..8].copy_from_slice(&id.to_be_bytes());
                }
                _ => return None,
            }
        }
        (8, 5) => {
            if request[4] == 0 {
                reply[4..7].copy_from_slice(&[0, 0x82, 0x45]);
            } else {
                reply[4..7].copy_from_slice(&request[4..7]);
            }
        }
        // setRgbClusterEffect returns no payload (v4 spec, p. 18).
        (8, 1) => {}
        (7, 0) => {
            if request[5] == 0 {
                reply[6] = 0b0001_0010;
            }
        }
        (7, 6 | 7) => reply[4..].copy_from_slice(&request[4..]),
        _ => return None,
    }
    Some(reply)
}

#[tokio::test]
async fn lighting_off_on_0x8071_releases_held_control_and_does_not_paint() {
    let (shared, handle) = device(held(response)).await;
    apply_lighting_off(&shared, || false, || true)
        .await
        .unwrap();
    let reports = handle.written_reports();
    assert_eq!(control_writes(&reports), [[1, 0x82, 0x45].as_slice()]);
    assert!(
        reports
            .iter()
            .all(|report| !is_effect(report) && !is_paint(report)),
        "off must not paint a black effect or per-key frame"
    );
}

#[tokio::test]
async fn lighting_off_on_0x8071_sends_nothing_when_firmware_already_has_control() {
    let (shared, handle) = device(response).await;
    apply_lighting_off(&shared, || false, || true)
        .await
        .unwrap();
    let reports = handle.written_reports();
    assert!(
        control_writes(&reports).is_empty(),
        "cluster control is already with the firmware"
    );
    assert!(
        reports
            .iter()
            .all(|report| !is_effect(report) && !is_paint(report))
    );
}

#[tokio::test]
async fn rgb_release_leaves_another_device_on_the_route_alone() {
    // Since the claim, another device was paired to the receiver slot behind
    // the same connection: one with another unit ID, one with an ID where the
    // claimed device had none, and one with none where it had UNIT.
    for (claimed, answering) in [
        (Some(UNIT), Some(OTHER_UNIT)),
        (None, Some(UNIT)),
        (Some(UNIT), None),
    ] {
        let (shared, handle) = device(unit(response, answering)).await;
        let error = release_rgb_control(&shared, lease(PREVIOUS[1], claimed), || true)
            .await
            .unwrap_err();

        assert_eq!(error, WriteError::DeviceNotFound);
        assert!(
            control_writes(&handle.written_reports()).is_empty(),
            "control is never handed back on a device the lease did not claim"
        );
    }
}

#[tokio::test]
async fn rgb_held_writes_identify_the_device_they_reached() {
    // A device paired into the slot since the session's first claim, and
    // already under software control: the write must not pass for a
    // continuation of the departed device's claim.
    let (shared, handle) = device(held(unit(response, Some(OTHER_UNIT)))).await;
    let lease = write()
        .apply_on(&shared, || false, || true)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(lease, self::lease(CLAIM[1], Some(OTHER_UNIT)));
    assert_eq!(
        handle
            .written_reports()
            .iter()
            .filter(|r| is_unit_id_read(r))
            .count(),
        1
    );
    assert!(!lease.continues(&self::lease(PREVIOUS[1], Some(UNIT))));
    assert!(lease.continues(&self::lease(PREVIOUS[1], Some(OTHER_UNIT))));

    // Its own lease hands it back.
    release_rgb_control(&shared, lease, || true).await.unwrap();
    assert_eq!(
        control_writes(&handle.written_reports()),
        [CLAIM.as_slice(), PREVIOUS.as_slice()]
    );
}

#[tokio::test]
async fn rgb_without_device_information_claims_and_releases_unchecked() {
    let (shared, handle) = device(unit(response, None)).await;
    let lease = write()
        .apply_on(&shared, || false, || true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lease, self::lease(PREVIOUS[1], None));
    // Nor does it pass for a continuation of a device that had a unit ID.
    assert!(!lease.continues(&self::lease(PREVIOUS[1], Some(UNIT))));

    release_rgb_control(&shared, lease, || true).await.unwrap();
    assert_eq!(
        control_writes(&handle.written_reports()),
        [CLAIM.as_slice(), PREVIOUS.as_slice()]
    );
}

#[tokio::test]
async fn rgb_unreadable_unit_id_fails_before_claiming() {
    for already_held in [false, true] {
        let unreadable = |request: &[u8]| {
            if is_unit_id_read(request) {
                return Some(feature_error(request, 0x05));
            }
            response(request)
        };
        let (shared, handle) = if already_held {
            device(held(unreadable)).await
        } else {
            device(unreadable).await
        };
        let error = write()
            .apply_on(&shared, || false, || true)
            .await
            .unwrap_err();

        assert!(
            matches!(
                error,
                WriteError::HidppFeature {
                    operation: HidppOperation::Lighting,
                    feature_hex: 0x0003,
                    ..
                }
            ),
            "unexpected error: {error:?}"
        );
        let reports = handle.written_reports();
        assert!(control_writes(&reports).is_empty(), "nothing was claimed");
        assert!(reports.iter().all(|r| !is_effect(r)));
    }
}

fn effect_params(kind: LightingEffect, color: Rgb, period_ms: u16) -> RgbClusterEffect {
    RgbClusterEffect {
        kind,
        color,
        period_ms,
        intensity: 100,
        saturation: 255,
        direction: 1,
        form: 0,
        ramp: 0,
    }
}

fn animated(primary: RgbClusterEffect, logo: Option<RgbClusterEffect>) -> LightingWrite {
    LightingWrite {
        method: LightingMethod::Auto,
        color: primary.color,
        animation: Some(RgbAnimation { primary, logo }),
    }
}

/// Two clusters shaped like the G915 dump. `wave_at` is the primary index of
/// effect id 22, so a test can show the index is read, not assumed.
fn g915_like(wave_at: u8) -> impl Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync {
    move |request| {
        if request.len() >= 7 && request[2] == 8 && request[3] >> 4 == 0 {
            return Some(g915_info(request, wave_at));
        }
        response(request)
    }
}

fn g915_info(request: &[u8], wave_at: u8) -> Vec<u8> {
    let mut reply = vec![0; 20];
    reply[..4].copy_from_slice(&request[..4]);
    reply[0] = 0x11;
    reply[4..7].copy_from_slice(&request[4..7]);
    match (request[4], request[5]) {
        (0xff, 0xff) => reply[6] = 2,
        (0, 0xff) => {
            reply[6..8].copy_from_slice(&1u16.to_be_bytes());
            reply[8] = 6;
        }
        (1, 0xff) => {
            reply[6..8].copy_from_slice(&2u16.to_be_bytes());
            reply[8] = 4;
        }
        (0, index) => {
            let mut effects = [
                (0u16, 0u16),
                (1, 0),
                (10, 7691),
                (21, 992),
                (22, 30),
                (23, 50),
            ];
            let wave = effects.iter().position(|effect| effect.0 == 22).unwrap();
            effects.swap(wave, usize::from(wave_at.min(5)));
            let (id, period) = effects[usize::from(index)];
            reply[6..8].copy_from_slice(&id.to_be_bytes());
            reply[10..12].copy_from_slice(&period.to_be_bytes());
        }
        (1, index) => {
            let effects = [(0u16, 0u16), (1, 0), (10, 7691), (21, 992)];
            let (id, period) = effects[usize::from(index)];
            reply[6..8].copy_from_slice(&id.to_be_bytes());
            reply[10..12].copy_from_slice(&period.to_be_bytes());
        }
        _ => {}
    }
    reply
}

fn written_effects(reports: &[Vec<u8>]) -> Vec<(u8, u8, Vec<u8>, u8)> {
    reports
        .iter()
        .filter(|report| is_effect(report))
        .map(|report| (report[4], report[5], report[6..16].to_vec(), report[16]))
        .collect()
}

fn assert_discovered_before_claim(reports: &[Vec<u8>]) {
    let claim = reports
        .iter()
        .position(|report| is_control(report, CLAIM))
        .expect("software control was claimed");
    assert!(
        reports[..claim]
            .iter()
            .any(|report| report[2] == 8 && report[3] >> 4 == 0),
        "clusters are read before the claim"
    );
    assert!(
        reports[claim..]
            .iter()
            .all(|report| !(report[2] == 8 && report[3] >> 4 == 0))
    );
}

#[tokio::test]
async fn wave_is_written_at_the_index_the_device_lists() {
    let primary = Rgb::new(0x62, 0xa0, 0xea);
    let logo = Rgb::new(0x1a, 0x5f, 0xb4);
    let write = animated(
        effect_params(LightingEffect::Wave, primary, 5000),
        Some(effect_params(LightingEffect::Static, logo, 0)),
    );
    let (shared, handle) = device(g915_like(4)).await;
    write.apply_on(&shared, || false, || true).await.unwrap();
    let reports = handle.written_reports();
    assert_discovered_before_claim(&reports);
    assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
    let effects = vec![
        (0, 4, vec![0, 255, 0, 0, 0, 0, 0x13, 0x88, 100, 1], 1),
        (1, 1, vec![0x1a, 0x5f, 0xb4, 0, 0, 0, 0, 0, 0, 0], 1),
    ];
    let mut twice = effects.clone();
    twice.extend(effects);
    assert_eq!(written_effects(&reports), twice);
}

#[tokio::test]
async fn an_already_held_claim_writes_the_effect_once() {
    let write = animated(
        effect_params(LightingEffect::Wave, Rgb::new(0x62, 0xa0, 0xea), 5000),
        None,
    );
    let (shared, handle) = device(held(g915_like(4))).await;
    write.apply_on(&shared, || false, || true).await.unwrap();
    let effects = written_effects(&handle.written_reports());
    assert_eq!(effects.len(), 2, "control was already held");
    assert_eq!(effects[0].1, 4);
}

#[tokio::test]
async fn wave_follows_the_index_when_the_device_lists_it_earlier() {
    let write = animated(
        effect_params(LightingEffect::Wave, Rgb::new(0x62, 0xa0, 0xea), 5000),
        None,
    );
    let (shared, handle) = device(g915_like(2)).await;
    write.apply_on(&shared, || false, || true).await.unwrap();
    let effects = written_effects(&handle.written_reports());
    assert_eq!(effects[0].0, 0);
    assert_eq!(effects[0].1, 2, "the index comes from getEffectInfo");
    // The logo lists no wave, so it keeps a fixed colour.
    assert_eq!(effects[1].1, 1);
    assert_eq!(&effects[1].2[..3], &[0x62, 0xa0, 0xea]);
}

#[tokio::test]
async fn a_zero_period_uses_the_period_the_cluster_reported() {
    let write = animated(
        effect_params(LightingEffect::Wave, Rgb::new(1, 2, 3), 0),
        None,
    );
    let (shared, handle) = device(g915_like(4)).await;
    write.apply_on(&shared, || false, || true).await.unwrap();
    let effects = written_effects(&handle.written_reports());
    assert_eq!(&effects[0].2[6..8], &[0x00, 0x1e]);
}

#[tokio::test]
async fn a_missing_effect_falls_back_to_the_solid_colour() {
    let write = animated(
        effect_params(LightingEffect::Ripple, Rgb::new(0x11, 0x22, 0x33), 50),
        None,
    );
    let (shared, handle) = device(response).await;
    write.apply_on(&shared, || false, || true).await.unwrap();
    let reports = handle.written_reports();
    assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
    let effects = written_effects(&reports);
    assert_eq!(effects.len(), 2);
    assert_eq!((effects[0].0, effects[0].1), (0, 1));
    assert_eq!((effects[1].0, effects[1].1), (1, 0));
    assert_eq!(&effects[0].2[..3], &[0x11, 0x22, 0x33]);
    assert_eq!(effects[0].3, 1);
}

fn looks_up_rgb(report: &[u8]) -> bool {
    report.len() >= 6 && report[2] == 0 && report[3] >> 4 == 0 && report[4..6] == [0x80, 0x71]
}

fn is_cluster_info(report: &[u8]) -> bool {
    report.len() >= 4 && report[2] == 8 && report[3] >> 4 == 0
}

#[tokio::test]
async fn cached_index_claims_before_the_cluster_walk() {
    let (shared, handle) = device(response).await;
    let resumed = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect("cached index");
    assert!(matches!(resumed, CachedResume::Painted(_)));
    let reports = handle.written_reports();
    assert!(
        reports.iter().all(|report| !looks_up_rgb(report)),
        "the cached index is not resolved again"
    );
    let claim_at = reports
        .iter()
        .position(|report| is_control(report, CLAIM))
        .expect("claim");
    let info_at = reports
        .iter()
        .position(|report| is_cluster_info(report))
        .expect("cluster info");
    assert!(claim_at < info_at, "the claim precedes the cluster walk");
    assert_eq!(control_writes(&reports), [CLAIM.as_slice()]);
    assert!(reports.iter().any(|report| is_effect(report)));
    assert!(
        reports
            .iter()
            .filter(|report| is_effect(report))
            .all(|report| report[16] == 1),
        "volatile effects only"
    );
    assert!(
        reports
            .iter()
            .all(|report| !(report[2] == 8 && matches!(report[3] >> 4, 7 | 8))),
        "no power-config or power-mode write"
    );
}

#[tokio::test]
async fn an_invalid_cached_index_does_not_claim() {
    let (shared, handle) = device(|request| {
        if request[2] == 8 && request[3] >> 4 == 5 {
            Some(feature_error(request, 6))
        } else {
            response(request)
        }
    })
    .await;
    let error = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect_err("invalid index");
    assert_eq!(
        error,
        WriteError::HidppFeature {
            operation: HidppOperation::Lighting,
            feature_hex: 0x8071,
            kind: HidppFeatureErrorKind::InvalidFeatureIndex,
        }
    );
    assert!(control_writes(&handle.written_reports()).is_empty());
}

fn fail_write(_: &[u8]) -> bool {
    true
}

fn no_reply(_: &[u8]) -> Option<Vec<u8>> {
    None
}

#[tokio::test]
async fn a_broken_pipe_does_not_claim_or_retry() {
    let (raw, handle) = ScriptedRawHidChannel::with_failing_writes(no_reply, fail_write);
    let channel = scripted_channel(raw).await;
    let shared = SharedChannel::new(
        channel,
        DeviceRoute::Unifying {
            receiver_uid: "rgb-test".into(),
            slot: 3,
        },
    );
    let error = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect_err("broken pipe");
    match error {
        WriteError::Hidpp(text) => assert!(text.contains("BrokenPipe"), "{text}"),
        other => panic!("expected a transport failure, got {other:?}"),
    }
    assert!(control_writes(&handle.written_reports()).is_empty());
    assert_eq!(
        handle.written_reports().len(),
        1,
        "one read, no retry and no claim"
    );
}

fn effect_rejected(request: &[u8]) -> Option<Vec<u8>> {
    if request.len() >= 4 && request[2] == 8 && request[3] >> 4 == 1 {
        return Some(feature_error(request, 2));
    }
    response(request)
}

fn fail_restore(request: &[u8]) -> bool {
    request.len() >= 6
        && request[2] == 8
        && request[3] >> 4 == 5
        && request[4] == 1
        && request[5] == PREVIOUS[1]
}

fn is_sw_control(report: &[u8]) -> bool {
    report.len() >= 4 && report[2] == 8 && report[3] >> 4 == 5
}

#[tokio::test]
async fn a_failed_repaint_restores_the_claim() {
    let (shared, handle) = device(effect_rejected).await;
    let error = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect_err("repaint");
    assert_eq!(
        error,
        WriteError::HidppFeature {
            operation: HidppOperation::Lighting,
            feature_hex: 0x8071,
            kind: HidppFeatureErrorKind::InvalidArgument,
        }
    );
    assert_eq!(
        control_writes(&handle.written_reports()),
        [CLAIM.as_slice(), PREVIOUS.as_slice()]
    );
}

#[tokio::test]
async fn a_failed_restore_keeps_the_claim_owned() {
    let (raw, handle) = ScriptedRawHidChannel::with_failing_writes(effect_rejected, fail_restore);
    let channel = scripted_channel(raw).await;
    let shared = SharedChannel::new(
        channel,
        DeviceRoute::Unifying {
            receiver_uid: "rgb-test".into(),
            slot: 3,
        },
    );
    let resumed = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect("claim stays owned");
    let CachedResume::ClaimHeld(lease) = resumed else {
        panic!("the unrestored claim must stay with the caller");
    };
    assert_eq!(
        lease.previous(),
        RgbClaimBytes {
            control: PREVIOUS[1],
            events: PREVIOUS[2],
        }
    );
    assert!(lease.continues(&self::lease(PREVIOUS[1], Some(UNIT))));
    assert_eq!(lease.feature_index(), 8);
    assert_eq!(
        control_writes(&handle.written_reports()),
        [CLAIM.as_slice(), PREVIOUS.as_slice()]
    );
}

#[tokio::test]
async fn a_different_unit_does_not_claim() {
    let (shared, handle) = device(unit(response, Some(OTHER_UNIT))).await;
    let error = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect_err("different unit");
    assert_eq!(error, WriteError::DeviceNotFound);
    let reports = handle.written_reports();
    assert!(
        reports
            .iter()
            .all(|report| !is_sw_control(report) && !is_effect(report)),
        "a different unit is not written"
    );
}

#[tokio::test]
async fn an_unreadable_unit_does_not_claim() {
    let (shared, handle) = device(|request| {
        if is_unit_id_read(request) {
            Some(feature_error(request, 4))
        } else {
            response(request)
        }
    })
    .await;
    let error = write()
        .resume_at_index(&shared, 8, Some(UNIT), || false, || true)
        .await
        .expect_err("unit unreadable");
    assert_eq!(
        error,
        WriteError::HidppFeature {
            operation: HidppOperation::Lighting,
            feature_hex: 0x0003,
            kind: HidppFeatureErrorKind::HwError,
        }
    );
    assert!(
        handle
            .written_reports()
            .iter()
            .all(|report| !is_sw_control(report)),
        "an unread unit is not claimed"
    );
}
