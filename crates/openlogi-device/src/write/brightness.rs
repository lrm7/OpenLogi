//! HID++ `0x8040` brightness. This is the keyboard's own brightness, not the
//! host colour scale in `lighting.brightness`.
//!
//! The write is function 2. It is not `set_nv_config`, and illumination is
//! left alone. Function 2 has no volatile flag: when the capabilities omit
//! `TRANSIENT`, the device stores the value, so the write is refused.

use std::sync::Arc;

use hidpp::channel::HidppChannel;
use hidpp::device::Device;
use hidpp::feature::brightness_control::{BrightnessCapabilities, BrightnessControlFeature};
use tracing::{info, warn};

use super::{HidppOperation, WriteError, classify_hidpp_error, open_feature, with_route};
use crate::SharedChannel;
use crate::backend::HidBackend;
use crate::channel::route::DeviceRoute;

const FEATURE: u16 = 0x8040;

/// The brightness range a device reported, and the value it is using.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HardwareBrightness {
    /// Minimum the device accepts.
    pub min: u16,
    /// Maximum the device accepts.
    pub max: u16,
    /// Step advertised by the device. `0` or `1` means every value in range.
    pub steps: u16,
    /// The value the device reports now.
    pub current: u16,
    /// The device said this value is not stored. When this is false, function
    /// 2 would store the value, so the write is refused.
    pub transient: bool,
}

/// Read the `0x8040` range and the current brightness of `route`.
pub async fn get_hardware_brightness(
    backend: &dyn HidBackend,
    route: &DeviceRoute,
) -> Result<HardwareBrightness, WriteError> {
    let index = route.device_index();
    with_route(backend, route, move |channel| async move {
        read(&channel, index).await
    })
    .await
}

/// Read the `0x8040` range and the current brightness on an open channel.
pub async fn get_hardware_brightness_on(
    shared: &SharedChannel,
) -> Result<HardwareBrightness, WriteError> {
    read(shared.channel(), shared.device_index()).await
}

/// Write `value` when brightness is transient and `get_info` accepts it, and
/// return what the device reports afterwards. A value it already has is not
/// written again. When the device does not mark brightness transient, function
/// 2 is not called, because that call would store the value.
pub async fn set_hardware_brightness(
    backend: &dyn HidBackend,
    route: &DeviceRoute,
    value: u16,
) -> Result<HardwareBrightness, WriteError> {
    let index = route.device_index();
    with_route(backend, route, move |channel| async move {
        write(&channel, index, value).await
    })
    .await
}

/// [`set_hardware_brightness`] on an open channel.
pub async fn set_hardware_brightness_on(
    shared: &SharedChannel,
    value: u16,
) -> Result<HardwareBrightness, WriteError> {
    write(shared.channel(), shared.device_index(), value).await
}

async fn read(channel: &Arc<HidppChannel>, index: u8) -> Result<HardwareBrightness, WriteError> {
    let feature = open(channel, index).await?;
    let info = feature
        .get_info()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    let current = feature
        .get_brightness()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    Ok(reading(info, current))
}

async fn write(
    channel: &Arc<HidppChannel>,
    index: u8,
    value: u16,
) -> Result<HardwareBrightness, WriteError> {
    let feature = open(channel, index).await?;
    let info = feature
        .get_info()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    if !info
        .capabilities
        .contains(BrightnessCapabilities::TRANSIENT)
    {
        info!(
            feature = "0x8040",
            function = "set_brightness",
            "refused: the device would store function 2"
        );
        return Err(WriteError::Hidpp(
            "0x8040 brightness is not transient on this device, so function 2 would change the stored value. There is no volatile brightness write".to_owned(),
        ));
    }
    if !info.accepts(value) {
        return Err(WriteError::Hidpp(format!(
            "brightness {value} is outside {}..={} step {}",
            info.min_brightness, info.max_brightness, info.steps
        )));
    }
    let current = feature
        .get_brightness()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    if current != value {
        info!(
            feature = "0x8040",
            function = "set_brightness",
            value,
            "lighting write"
        );
        let result = feature.set_brightness(value).await;
        match &result {
            Ok(()) => info!(
                feature = "0x8040",
                function = "set_brightness",
                value,
                "lighting write ok"
            ),
            Err(error) => warn!(
                feature = "0x8040",
                function = "set_brightness",
                value,
                ?error,
                "lighting write failed"
            ),
        }
        result.map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    }
    let current = feature
        .get_brightness()
        .await
        .map_err(|error| classify_hidpp_error(error, HidppOperation::Lighting, FEATURE))?;
    Ok(reading(info, current))
}

fn reading(
    info: hidpp::feature::brightness_control::BrightnessInfo,
    current: u16,
) -> HardwareBrightness {
    HardwareBrightness {
        min: info.min_brightness,
        max: info.max_brightness,
        steps: info.steps,
        current,
        transient: info
            .capabilities
            .contains(BrightnessCapabilities::TRANSIENT),
    }
}

async fn open(
    channel: &Arc<HidppChannel>,
    index: u8,
) -> Result<Arc<BrightnessControlFeature>, WriteError> {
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
    use hidpp::feature::brightness_control::BrightnessCapabilities;

    const INDEX: u8 = 13;

    struct Keyboard {
        current: u16,
        writes: u8,
        capabilities: u8,
    }

    impl Keyboard {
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
                (INDEX, 0x00) => {
                    payload[..5].copy_from_slice(&[0x00, 0x64, 0x05, self.capabilities, 0x00]);
                }
                (INDEX, 0x01) => {
                    let [hi, lo] = self.current.to_be_bytes();
                    payload[0] = hi;
                    payload[1] = lo;
                }
                (INDEX, 0x02) => {
                    self.writes += 1;
                    self.current = u16::from_be_bytes([request[4], request[5]]);
                    payload[0] = request[4];
                    payload[1] = request[5];
                }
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
    async fn reads_the_g915_range_and_does_not_write() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            current: 25,
            writes: 0,
            capabilities: 0x03,
        }));
        let shared = channel(&keyboard).await;

        let reading = get_hardware_brightness_on(&shared).await.unwrap();

        assert_eq!(reading.min, 0);
        assert_eq!(reading.max, 100);
        assert_eq!(reading.steps, 5);
        assert_eq!(reading.current, 25);
        assert!(!reading.transient);
        assert_eq!(keyboard.lock().unwrap().writes, 0);
    }

    #[tokio::test]
    async fn rejects_a_value_off_the_step_without_writing() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            current: 25,
            writes: 0,
            capabilities: BrightnessCapabilities::TRANSIENT.bits(),
        }));
        let shared = channel(&keyboard).await;

        let error = set_hardware_brightness_on(&shared, 26).await.unwrap_err();

        assert!(error.to_string().contains("26"), "{error}");
        assert_eq!(keyboard.lock().unwrap().writes, 0);
        assert_eq!(keyboard.lock().unwrap().current, 25);
    }

    #[tokio::test]
    async fn writes_a_value_the_device_accepts_when_brightness_is_transient() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            current: 25,
            writes: 0,
            capabilities: BrightnessCapabilities::TRANSIENT.bits() | 0x05,
        }));
        let shared = channel(&keyboard).await;

        let reading = set_hardware_brightness_on(&shared, 50).await.unwrap();

        assert!(reading.transient);
        assert_eq!(reading.current, 50);
        assert_eq!(keyboard.lock().unwrap().writes, 1);
    }

    #[tokio::test]
    async fn refuses_a_write_that_would_change_the_stored_value() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            current: 50,
            writes: 0,
            capabilities: 0x03,
        }));
        let shared = channel(&keyboard).await;

        let error = set_hardware_brightness_on(&shared, 25).await.unwrap_err();

        assert!(error.to_string().contains("stored"), "{error}");
        assert_eq!(keyboard.lock().unwrap().writes, 0);
        assert_eq!(keyboard.lock().unwrap().current, 50);
    }

    #[tokio::test]
    async fn leaves_the_current_value_unwritten() {
        let keyboard = Arc::new(Mutex::new(Keyboard {
            current: 25,
            writes: 0,
            capabilities: BrightnessCapabilities::TRANSIENT.bits(),
        }));
        let shared = channel(&keyboard).await;

        let reading = set_hardware_brightness_on(&shared, 25).await.unwrap();

        assert_eq!(reading.current, 25);
        assert_eq!(keyboard.lock().unwrap().writes, 0);
    }
}
