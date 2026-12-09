//! A one-shot `0x8071` observation for `openlogi diag rgb-events`.
//!
//! The agent is not this path. This module sets whatever claim the diagnostic
//! asked for, paints one volatile Static, and reports every unmatched `0x8071`
//! frame. [`RgbEventProbe::finish`] puts the snapshot back. Dropping the probe
//! first does the same write, so a cancelled command still releases the claim.

use std::sync::Arc;
use std::time::Duration;

use hidpp::channel::HidppChannel;
use hidpp::device::Device;
use hidpp::feature::rgb_effects::{
    CLUSTER_EFFECT_PARAM_COUNT, EFFECT_ID_FIXED, EventsNotificationFlags, PowerModeTarget,
    RgbEffectsFeature, RgbPersistence, RgbPowerMode, RgbSwControl, SwControlFlags,
};
use hidpp::protocol::v20;
use openlogi_core::color::Rgb;
use tokio::sync::mpsc;

use super::{HidppOperation, WriteError, classify_hidpp_error, open_feature, with_route};
use crate::backend::HidBackend;
use crate::channel::route::DeviceRoute;

const FEATURE: u16 = 0x8071;
const FRAME_GAP: Duration = Duration::from_millis(8);
const PAINT_PERSISTENCE: RgbPersistence = RgbPersistence::VOLATILE;
const PAINT_TARGET: PowerModeTarget = PowerModeTarget::FullPower;

/// The two `manageSwControl` bytes, as the device reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbClaimBytes {
    /// Software-control flags.
    pub control: u8,
    /// Event-notification flags.
    pub events: u8,
}

/// Which claim a diagnostic writes, and which claim it puts back.
///
/// The restore is the snapshot. It is not the claim under test, and it is
/// not a power-mode config write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbEventPlan {
    /// `set_sw_control` for the observation window.
    pub claim: RgbClaimBytes,
    /// `set_sw_control` when the window ends.
    pub restore: RgbClaimBytes,
}

/// The claim to try, and the claim to put back.
#[must_use]
pub fn event_plan(snapshot: RgbClaimBytes, requested: RgbClaimBytes) -> RgbEventPlan {
    RgbEventPlan {
        claim: requested,
        restore: snapshot,
    }
}

/// The flags a finished diagnostic writes back.
#[must_use]
pub fn restored_claim(snapshot: RgbSwControl) -> RgbClaimBytes {
    RgbClaimBytes {
        control: snapshot.control.bits(),
        events: snapshot.events.bits(),
    }
}

/// One unmatched `0x8071` report.
///
/// `function` is the HID++ function. `sub_id` is the first payload byte: the
/// activity type on function 1, the cluster on functions 0 and 2. `software_id`
/// is the header nibble beside the function. `payload` is the bytes the
/// report carried, not zero-extended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbFrame {
    /// HID++ function id.
    pub function: u8,
    /// Software id from the report header.
    pub software_id: u8,
    /// First payload byte.
    pub sub_id: u8,
    /// Payload bytes the report carried.
    pub payload: Vec<u8>,
}

/// An unmatched `0x8071` frame for this device, or `None` for a reply or
/// any other report.
#[must_use]
pub fn rgb_unsolicited_frame(
    message: hidpp::channel::HidppMessage,
    matched: bool,
    device_index: u8,
    feature_index: u8,
) -> Option<RgbFrame> {
    if matched {
        return None;
    }
    let message = v20::Message::from(message);
    let header = message.header();
    if header.device_index != device_index || header.feature_index != feature_index {
        return None;
    }
    let payload = message.extend_payload();
    let len = message.payload_len();
    Some(RgbFrame {
        function: header.function_id.to_lo(),
        software_id: header.software_id.to_lo(),
        sub_id: payload[0],
        payload: payload[..len].to_vec(),
    })
}

/// `getRgbPowerMode` after the claim was put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbPowerModeRead {
    /// The raw mode byte.
    pub raw: u8,
    /// `full`, `power-save`, `off`, or `other`.
    pub name: &'static str,
}

/// A diagnostic that holds one open `0x8071` channel until [`RgbEventProbe::finish`].
pub struct RgbEventProbe {
    /// Claim the device had before this diagnostic wrote one.
    pub snapshot: RgbClaimBytes,
    /// Idle timeout the device reported, in seconds. Not written back.
    pub idle_s: u16,
    /// Sleep timeout the device reported, in seconds. Not written back.
    pub sleep_s: u16,
    /// Power-mode flags the device reported. Not written back.
    pub flags: u16,
    /// Clusters that received the volatile Static.
    pub painted: u8,
    feature: Arc<RgbEffectsFeature>,
    frames: mpsc::UnboundedReceiver<RgbFrame>,
    _listener: hidpp::channel::MessageListenerGuard,
    /// Snapshot still owed. [`Self::finish`] and [`Drop`] both take it.
    restore: Option<RgbClaimBytes>,
}

impl RgbEventProbe {
    /// The next unmatched `0x8071` frame, or `None` when the channel closes.
    pub async fn recv(&mut self) -> Option<RgbFrame> {
        self.frames.recv().await
    }

    /// Put the saved claim back and read the power mode. Does not write
    /// function 7 or non-volatile config.
    pub async fn finish(mut self) -> Result<RgbPowerModeRead, WriteError> {
        self.restore_claim().await?;
        let mode = self
            .feature
            .get_power_mode()
            .await
            .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
        Ok(mode_read(mode))
    }

    async fn restore_claim(&mut self) -> Result<(), WriteError> {
        let Some(snapshot) = self.restore else {
            return Ok(());
        };
        set_claim(&self.feature, snapshot).await?;
        self.restore = None;
        Ok(())
    }
}

impl Drop for RgbEventProbe {
    fn drop(&mut self) {
        let Some(snapshot) = self.restore.take() else {
            return;
        };
        let feature = Arc::clone(&self.feature);
        super::rgb_host::drive_rgb_guard(
            async move {
                if let Err(error) = set_claim(&feature, snapshot).await {
                    tracing::warn!(?error, "rgb-events claim restore failed");
                }
            },
            false,
        );
    }
}

/// Open `route`, save the claim and the power-mode config, write `requested`,
/// and paint one volatile Static on every cluster that lists it.
pub async fn watch_rgb_events(
    backend: &dyn HidBackend,
    route: &DeviceRoute,
    requested: RgbClaimBytes,
    color: Rgb,
) -> Result<RgbEventProbe, WriteError> {
    let index = route.device_index();
    with_route(backend, route, |channel| async move {
        watch_on_channel(channel, index, requested, color).await
    })
    .await
}

async fn watch_on_channel(
    channel: Arc<HidppChannel>,
    index: u8,
    requested: RgbClaimBytes,
    color: Rgb,
) -> Result<RgbEventProbe, WriteError> {
    let mut device = Device::new(Arc::clone(&channel), index)
        .await
        .map_err(|_| WriteError::DeviceUnreachable { index })?;
    let feature = open_feature::<RgbEffectsFeature>(&mut device).await?;
    let snapshot_flags = feature
        .get_sw_control()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    let config = feature
        .get_power_mode_config()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    let snapshot = restored_claim(snapshot_flags);
    let plan = event_plan(snapshot, requested);
    set_claim(&feature, plan.claim).await?;
    let painted = match paint_static(&feature, color).await {
        Ok(painted) => painted,
        Err(error) => {
            set_claim(&feature, plan.restore).await?;
            return Err(error);
        }
    };
    let (sender, frames) = mpsc::unbounded_channel();
    let feature_index = feature.feature_index();
    let listener = channel.add_msg_listener_guarded(move |message, matched| {
        if let Some(frame) = rgb_unsolicited_frame(message, matched, index, feature_index) {
            let _ = sender.send(frame);
        }
    });
    Ok(RgbEventProbe {
        snapshot,
        idle_s: config.no_activity_timeout_to_power_save,
        sleep_s: config.no_activity_timeout_to_off,
        flags: config.flags,
        painted,
        restore: Some(snapshot),
        feature,
        frames,
        _listener: listener,
    })
}

async fn set_claim(feature: &RgbEffectsFeature, claim: RgbClaimBytes) -> Result<(), WriteError> {
    feature
        .set_sw_control(
            SwControlFlags::from_bits_retain(claim.control),
            EventsNotificationFlags::from_bits_retain(claim.events),
        )
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))
}

async fn paint_static(feature: &RgbEffectsFeature, color: Rgb) -> Result<u8, WriteError> {
    let (r, g, b) = color.components();
    let mut params = [0; CLUSTER_EFFECT_PARAM_COUNT];
    params[..3].copy_from_slice(&[r, g, b]);
    let info = feature
        .get_device_info()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    let mut painted = 0u8;
    for cluster in 0..info.cluster_count {
        let cluster_info = feature
            .get_cluster_info(cluster)
            .await
            .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
        let mut effect = None;
        for index in 0..cluster_info.effects_number {
            let listed = feature
                .get_effect_info(cluster, index)
                .await
                .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
            if listed.effect_id == EFFECT_ID_FIXED {
                effect = Some(index);
                break;
            }
        }
        let Some(effect) = effect else {
            continue;
        };
        feature
            .set_rgb_cluster_effect(cluster, effect, params, PAINT_PERSISTENCE, PAINT_TARGET)
            .await
            .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
        painted = painted.saturating_add(1);
        tokio::time::sleep(FRAME_GAP).await;
    }
    if painted == 0 {
        return Err(WriteError::Hidpp(
            "0x8071 lists no Static effect to paint".to_owned(),
        ));
    }
    Ok(painted)
}

fn mode_read(mode: RgbPowerMode) -> RgbPowerModeRead {
    let name = match mode {
        RgbPowerMode::FullRgb => "full",
        RgbPowerMode::PowerSave => "power-save",
        RgbPowerMode::PowerOff => "off",
        _ => "other",
    };
    RgbPowerModeRead {
        raw: u8::from(mode),
        name,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::channel::SharedChannel;
    use crate::channel::route::DeviceRoute;
    use crate::channel::scripted::{ScriptedRawHidChannel, scripted_channel};
    use hidpp::nibble::U4;
    use hidpp::protocol::v20::{Message, MessageHeader};
    use openlogi_core::color::Rgb;

    const FEATURE_INDEX: u8 = 4;

    fn report(function: u8, software: u8, payload: [u8; 3]) -> hidpp::channel::HidppMessage {
        Message::Short(
            MessageHeader {
                device_index: 1,
                feature_index: FEATURE_INDEX,
                function_id: U4::from_lo(function),
                software_id: U4::from_lo(software),
            },
            payload,
        )
        .into()
    }

    #[test]
    fn a_probe_claim_is_restored_to_the_snapshot() {
        let snapshot = RgbClaimBytes {
            control: 0x81,
            events: 0x06,
        };
        let requested = RgbClaimBytes {
            control: 0x03,
            events: 0x04,
        };
        let plan = event_plan(snapshot, requested);
        assert_eq!(plan.claim, requested);
        assert_eq!(plan.restore.control, 0x81);
        assert_eq!(plan.restore.events, 0x06);
        assert_ne!(plan.restore, plan.claim);
    }

    #[test]
    fn an_unmatched_frame_keeps_function_sub_id_and_payload() {
        let idle = rgb_unsolicited_frame(report(1, 0, [0x00, 0x11, 0x22]), false, 1, 4).unwrap();
        assert_eq!(idle.function, 1);
        assert_eq!(idle.software_id, 0);
        assert_eq!(idle.sub_id, 0x00);
        assert_eq!(idle.payload, [0x00, 0x11, 0x22]);

        let sync = rgb_unsolicited_frame(report(0, 0, [0xff, 0x01, 0x00]), false, 1, 4).unwrap();
        assert_eq!(sync.function, 0);
        assert_eq!(sync.sub_id, 0xff);

        let changed = rgb_unsolicited_frame(report(2, 0, [0x01, 0x02, 0x03]), false, 1, 4).unwrap();
        assert_eq!(changed.function, 2);
        assert_eq!(changed.payload[0], 0x01);
    }

    #[test]
    fn a_matched_reply_or_another_feature_is_not_a_frame() {
        assert!(rgb_unsolicited_frame(report(1, 0, [0, 0, 0]), true, 1, 4).is_none());
        assert!(rgb_unsolicited_frame(report(1, 0, [0, 0, 0]), false, 2, 4).is_none());
        assert!(rgb_unsolicited_frame(report(1, 0, [0, 0, 0]), false, 1, 9).is_none());
    }

    #[test]
    fn the_static_paint_stays_volatile() {
        assert_eq!(PAINT_PERSISTENCE, RgbPersistence::VOLATILE);
        assert!(!PAINT_PERSISTENCE.intersects(RgbPersistence::NON_VOLATILE));
        assert_eq!(PAINT_TARGET, PowerModeTarget::FullPower);
    }

    struct Keyboard {
        control: u8,
        events: u8,
        effect_id: u8,
        claims: Vec<(u8, u8)>,
        paints: Vec<u8>,
        sets: Vec<u8>,
    }

    impl Keyboard {
        fn respond(&mut self, request: &[u8]) -> Option<Vec<u8>> {
            if request.len() < 7 || !matches!(request[0], 0x10 | 0x11) {
                return None;
            }
            let function = request[3] >> 4;
            let mut payload = [0u8; 16];
            match request[2] {
                0x00 => root(function, request, &mut payload)?,
                FEATURE_INDEX => self.feature(function, request, &mut payload)?,
                _ => return None,
            }
            let mut response = vec![0u8; 20];
            response[0] = 0x11;
            response[1..4].copy_from_slice(&request[1..4]);
            response[4..].copy_from_slice(&payload);
            Some(response)
        }

        fn feature(&mut self, function: u8, request: &[u8], payload: &mut [u8; 16]) -> Option<()> {
            match function {
                0x05 if request[4] == 0 => {
                    payload[1] = self.control;
                    payload[2] = self.events;
                }
                0x05 if request[4] == 1 => {
                    self.control = request[5];
                    self.events = request[6];
                    self.claims.push((self.control, self.events));
                    self.sets.push(0x05);
                    payload[..3].copy_from_slice(&request[4..7]);
                }
                0x07 if request[4] == 0 => {
                    payload[3] = 0x00;
                    payload[4] = 60;
                    payload[5] = 0x01;
                    payload[6] = 0x2c;
                }
                0x00 if request[4] == 0xff => payload[2] = 1,
                0x00 if request[5] == 0xff => {
                    payload[0] = request[4];
                    payload[4] = 1;
                }
                0x00 => {
                    payload[0] = request[4];
                    payload[1] = request[5];
                    payload[3] = self.effect_id;
                }
                0x01 => {
                    self.paints.push(request[16]);
                    self.sets.push(0x01);
                }
                0x08 if request[4] == 0 => payload[1] = 1,
                0x03 | 0x07 | 0x08 | 0x09 => {
                    self.sets.push(function);
                    return None;
                }
                _ => return None,
            }
            Some(())
        }
    }

    fn root(function: u8, request: &[u8], payload: &mut [u8; 16]) -> Option<()> {
        match function {
            0x01 => payload[0] = 4,
            0x00 if u16::from_be_bytes([request[4], request[5]]) == FEATURE => {
                payload[0] = FEATURE_INDEX;
            }
            _ => return None,
        }
        Some(())
    }

    async fn channel(keyboard: &Arc<Mutex<Keyboard>>) -> SharedChannel {
        let keyboard = Arc::clone(keyboard);
        let (raw, _handle) = ScriptedRawHidChannel::with_dynamic_responder(move |request| {
            keyboard.lock().unwrap().respond(request)
        });
        SharedChannel::new(
            scripted_channel(raw).await,
            DeviceRoute::Direct {
                vendor_id: 0x046d,
                product_id: 0xc547,
            },
        )
    }

    async fn open(
        keyboard: &Arc<Mutex<Keyboard>>,
        requested: RgbClaimBytes,
    ) -> Result<RgbEventProbe, WriteError> {
        let shared = channel(keyboard).await;
        watch_on_channel(
            Arc::clone(shared.channel()),
            shared.device_index(),
            requested,
            Rgb::new(0xff, 0x00, 0x00),
        )
        .await
    }

    #[tokio::test]
    async fn finish_writes_the_snapshot_and_not_function_7() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            control: 0x81,
            events: 0x06,
            effect_id: 1,
            claims: Vec::new(),
            paints: Vec::new(),
            sets: Vec::new(),
        }));
        let requested = RgbClaimBytes {
            control: 0x03,
            events: 0x04,
        };
        let probe = open(&keyboard, requested).await.unwrap();
        assert_eq!(probe.snapshot.control, 0x81);
        assert_eq!(probe.snapshot.events, 0x06);
        assert_eq!(probe.idle_s, 60);
        assert_eq!(probe.sleep_s, 300);
        assert_eq!(probe.painted, 1);
        {
            let keyboard = keyboard.lock().unwrap();
            assert_eq!(keyboard.claims, [(0x03, 0x04)]);
            assert_eq!(keyboard.paints, [RgbPersistence::VOLATILE.bits()]);
            assert_eq!(keyboard.sets, [0x05, 0x01]);
        }

        let mode = probe.finish().await.unwrap();

        assert_eq!(mode.raw, 1);
        assert_eq!(mode.name, "full");
        let keyboard = keyboard.lock().unwrap();
        assert_eq!(keyboard.claims, [(0x03, 0x04), (0x81, 0x06)]);
        assert_eq!(keyboard.control, 0x81);
        assert_eq!(keyboard.events, 0x06);
        assert!(!keyboard.sets.contains(&0x03));
        assert!(!keyboard.sets.contains(&0x07));
        assert!(!keyboard.sets.contains(&0x08));
    }

    #[tokio::test]
    async fn a_paint_failure_restores_the_snapshot() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            control: 0x01,
            events: 0x06,
            effect_id: 0,
            claims: Vec::new(),
            paints: Vec::new(),
            sets: Vec::new(),
        }));
        let Err(error) = open(
            &keyboard,
            RgbClaimBytes {
                control: 0x03,
                events: 0x04,
            },
        )
        .await
        else {
            panic!("a cluster without Static should fail the paint");
        };
        assert!(error.to_string().contains("Static"), "{error}");
        let keyboard = keyboard.lock().unwrap();
        assert_eq!(keyboard.claims, [(0x03, 0x04), (0x01, 0x06)]);
        assert!(keyboard.paints.is_empty());
        assert_eq!(keyboard.sets, [0x05, 0x05]);
    }

    #[tokio::test]
    async fn dropping_the_probe_restores_the_snapshot() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            control: 0x81,
            events: 0x06,
            effect_id: 1,
            claims: Vec::new(),
            paints: Vec::new(),
            sets: Vec::new(),
        }));
        let probe = open(
            &keyboard,
            RgbClaimBytes {
                control: 0x03,
                events: 0x04,
            },
        )
        .await
        .unwrap();
        tokio::task::spawn_blocking(move || drop(probe))
            .await
            .unwrap();
        let keyboard = keyboard.lock().unwrap();
        assert_eq!(keyboard.claims, [(0x03, 0x04), (0x81, 0x06)]);
        assert!(!keyboard.sets.contains(&0x03));
        assert!(!keyboard.sets.contains(&0x07));
        assert!(!keyboard.sets.contains(&0x08));
    }
}
