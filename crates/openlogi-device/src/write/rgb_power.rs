//! Live idle and sleep timeouts of HID++ `0x8071` (`manageRgbPowerModeConfig`).
//!
//! The write sends the flags the device just reported and the two timeouts.
//! It does not call `set_power_mode` and it does not call `set_nv_config`, so
//! the firmware keeps owning power modes and nothing is asked of EEPROM.

use std::sync::Arc;

use hidpp::channel::HidppChannel;
use hidpp::device::Device;
use hidpp::feature::rgb_effects::{RgbEffectsFeature, RgbPowerMode, RgbPowerModeConfig};
use tracing::{info, warn};

use super::{HidppOperation, WriteError, classify_hidpp_error, open_feature, with_route};
use crate::SharedChannel;
use crate::backend::HidBackend;
use crate::channel::route::DeviceRoute;

const FEATURE: u16 = 0x8071;

/// The live power-mode configuration, plus the current mode when the device
/// answered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbPowerTimeouts {
    /// Flags the device reported. A write sends these back unchanged.
    pub flags: u16,
    /// Seconds from the last key until the lights dim. `0xFFFF` is never.
    pub idle_s: u16,
    /// Seconds from the last key until the lights go off. `0xFFFF` is never.
    /// A finite value has to be at least [`Self::idle_s`].
    pub sleep_s: u16,
    /// `full`, `power-save`, or `off` when function 8 answered.
    pub mode: Option<&'static str>,
}

/// Read the live idle and sleep timeouts of `route`.
pub async fn get_rgb_power_timeouts(
    backend: &dyn HidBackend,
    route: &DeviceRoute,
) -> Result<RgbPowerTimeouts, WriteError> {
    let index = route.device_index();
    with_route(backend, route, move |channel| async move {
        read(&channel, index).await
    })
    .await
}

/// Read the live idle and sleep timeouts on an open channel.
pub async fn get_rgb_power_timeouts_on(
    shared: &SharedChannel,
) -> Result<RgbPowerTimeouts, WriteError> {
    read(shared.channel(), shared.device_index()).await
}

/// Replace the timeouts `idle_s` and `sleep_s` name. `None` keeps the value
/// the device has. Flags are written back as read.
pub async fn set_rgb_power_timeouts(
    backend: &dyn HidBackend,
    route: &DeviceRoute,
    idle_s: Option<u16>,
    sleep_s: Option<u16>,
) -> Result<RgbPowerTimeouts, WriteError> {
    let index = route.device_index();
    with_route(backend, route, move |channel| async move {
        write(&channel, index, idle_s, sleep_s).await
    })
    .await
}

/// [`set_rgb_power_timeouts`] on an open channel.
pub async fn set_rgb_power_timeouts_on(
    shared: &SharedChannel,
    idle_s: Option<u16>,
    sleep_s: Option<u16>,
) -> Result<RgbPowerTimeouts, WriteError> {
    write(shared.channel(), shared.device_index(), idle_s, sleep_s).await
}

async fn read(channel: &Arc<HidppChannel>, index: u8) -> Result<RgbPowerTimeouts, WriteError> {
    let feature = open(channel, index).await?;
    let config = feature
        .get_power_mode_config()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    Ok(timeouts(config, mode_of(&feature).await))
}

async fn write(
    channel: &Arc<HidppChannel>,
    index: u8,
    idle_s: Option<u16>,
    sleep_s: Option<u16>,
) -> Result<RgbPowerTimeouts, WriteError> {
    check(idle_s, "idle")?;
    check(sleep_s, "sleep")?;
    let feature = open(channel, index).await?;
    let current = feature
        .get_power_mode_config()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    let resolved_idle = idle_s.unwrap_or(current.no_activity_timeout_to_power_save);
    let resolved_sleep = sleep_s.unwrap_or(current.no_activity_timeout_to_off);
    if !openlogi_core::config::power_timeouts_ordered(resolved_idle, resolved_sleep) {
        return Err(WriteError::Hidpp(
            "sleep timeout must be at least the idle timeout, counting from the last key; idle never requires sleep never"
                .to_string(),
        ));
    }
    let next = current.with_timeouts(idle_s, sleep_s);
    if next != current {
        info!(
            feature = "0x8071",
            function = "set_power_mode_config",
            idle = next.no_activity_timeout_to_power_save,
            sleep = next.no_activity_timeout_to_off,
            "lighting write"
        );
        let result = feature.set_power_mode_config(next).await;
        match &result {
            Ok(()) => info!(
                feature = "0x8071",
                function = "set_power_mode_config",
                "lighting write ok"
            ),
            Err(error) => warn!(
                feature = "0x8071",
                function = "set_power_mode_config",
                ?error,
                "lighting write failed"
            ),
        }
        result.map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    }
    Ok(timeouts(next, mode_of(&feature).await))
}

fn check(seconds: Option<u16>, name: &str) -> Result<(), WriteError> {
    if seconds.is_some_and(|seconds| !RgbPowerModeConfig::timeout_accepted(seconds)) {
        return Err(WriteError::Hidpp(format!(
            "{name} timeout must be 1..=65534 seconds, or 65535 for never"
        )));
    }
    Ok(())
}

async fn mode_of(feature: &RgbEffectsFeature) -> Option<&'static str> {
    feature.get_power_mode().await.ok().map(|mode| match mode {
        RgbPowerMode::FullRgb => "full",
        RgbPowerMode::PowerSave => "power-save",
        RgbPowerMode::PowerOff => "off",
        _ => "other",
    })
}

fn timeouts(config: RgbPowerModeConfig, mode: Option<&'static str>) -> RgbPowerTimeouts {
    RgbPowerTimeouts {
        flags: config.flags,
        idle_s: config.no_activity_timeout_to_power_save,
        sleep_s: config.no_activity_timeout_to_off,
        mode,
    }
}

async fn open(
    channel: &Arc<HidppChannel>,
    index: u8,
) -> Result<Arc<RgbEffectsFeature>, WriteError> {
    let mut device = Device::new(Arc::clone(channel), index)
        .await
        .map_err(|_| WriteError::DeviceUnreachable { index })?;
    open_feature(&mut device).await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::channel::scripted::{ScriptedRawHidChannel, scripted_channel};

    const INDEX: u8 = 8;

    struct Keyboard {
        flags: u16,
        idle_s: u16,
        sleep_s: u16,
        /// Function ids of writes (a set, not a get).
        writes: Vec<u8>,
    }

    impl Keyboard {
        fn g915() -> Self {
            Self {
                flags: 0,
                idle_s: 60,
                sleep_s: 300,
                writes: Vec::new(),
            }
        }

        fn respond(&mut self, request: &[u8]) -> Option<Vec<u8>> {
            if request.len() < 7 || !matches!(request[0], 0x10 | 0x11) {
                return None;
            }
            let function = request[3] >> 4;
            let mut payload = [0u8; 16];
            match (request[2], function) {
                (0x00, 0x01) => payload[0] = 4,
                (0x00, 0x00) if u16::from_be_bytes([request[4], request[5]]) == FEATURE => {
                    payload[0] = INDEX;
                }
                (INDEX, 0x07) if request[4] == 0 => {
                    let [flags_hi, flags_lo] = self.flags.to_be_bytes();
                    let [idle_hi, idle_lo] = self.idle_s.to_be_bytes();
                    let [sleep_hi, sleep_lo] = self.sleep_s.to_be_bytes();
                    payload[..7].copy_from_slice(&[
                        0, flags_hi, flags_lo, idle_hi, idle_lo, sleep_hi, sleep_lo,
                    ]);
                }
                (INDEX, 0x07) if request[4] == 1 => {
                    self.writes.push(0x07);
                    self.flags = u16::from_be_bytes([request[5], request[6]]);
                    self.idle_s = u16::from_be_bytes([request[7], request[8]]);
                    self.sleep_s = u16::from_be_bytes([request[9], request[10]]);
                    payload[..7].copy_from_slice(&request[4..11]);
                }
                (INDEX, 0x08) if request[4] == 0 => payload[1] = 1,
                _ => return None,
            }
            let mut response = vec![0u8; 20];
            response[0] = 0x11;
            response[1..4].copy_from_slice(&request[1..4]);
            response[4..].copy_from_slice(&payload);
            Some(response)
        }
    }

    async fn channel(keyboard: &Arc<Mutex<Keyboard>>) -> SharedChannel {
        let keyboard = Arc::clone(keyboard);
        let (raw, _handle) = ScriptedRawHidChannel::with_dynamic_responder(move |request| {
            keyboard.lock().expect("keyboard lock").respond(request)
        });
        SharedChannel::new(
            scripted_channel(raw).await,
            DeviceRoute::Direct {
                vendor_id: 0x046d,
                product_id: 0xc547,
            },
        )
    }

    #[tokio::test]
    async fn reads_60s_idle_and_300s_sleep_without_writing() {
        let keyboard = Arc::new(Mutex::new(Keyboard::g915()));
        let shared = channel(&keyboard).await;

        let reading = get_rgb_power_timeouts_on(&shared).await.unwrap();

        assert_eq!(reading.flags, 0);
        assert_eq!(reading.idle_s, 60);
        assert_eq!(reading.sleep_s, 300);
        assert_eq!(reading.mode, Some("full"));
        assert!(keyboard.lock().unwrap().writes.is_empty());
    }

    #[tokio::test]
    async fn writes_the_timeouts_and_the_flags_it_just_read() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            flags: 0x0004,
            idle_s: 60,
            sleep_s: 300,
            writes: Vec::new(),
        }));
        let shared = channel(&keyboard).await;

        let reading = set_rgb_power_timeouts_on(&shared, Some(90), None)
            .await
            .unwrap();

        assert_eq!(reading.idle_s, 90);
        assert_eq!(reading.sleep_s, 300);
        assert_eq!(reading.flags, 0x0004);
        assert_eq!(keyboard.lock().unwrap().writes, [0x07]);
    }

    #[tokio::test]
    async fn rejects_zero_without_writing() {
        let keyboard = Arc::new(Mutex::new(Keyboard::g915()));
        let shared = channel(&keyboard).await;

        let error = set_rgb_power_timeouts_on(&shared, Some(0), None)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("idle"), "{error}");
        assert!(keyboard.lock().unwrap().writes.is_empty());
    }

    #[tokio::test]
    async fn rejects_sleep_shorter_than_idle_without_writing() {
        let keyboard = Arc::new(Mutex::new(Keyboard::g915()));
        let shared = channel(&keyboard).await;

        let error = set_rgb_power_timeouts_on(&shared, None, Some(30))
            .await
            .unwrap_err();

        assert!(error.to_string().contains("sleep"), "{error}");
        assert!(keyboard.lock().unwrap().writes.is_empty());
        assert_eq!(keyboard.lock().unwrap().sleep_s, 300);
    }
}
