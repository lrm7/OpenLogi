//! Domain types for the `RgbEffects` feature (`0x8071`).

use num_enum::{FromPrimitive, IntoPrimitive, TryFromPrimitive};

/// Number of effect parameters carried by `setRgbClusterEffect`.
pub const CLUSTER_EFFECT_PARAM_COUNT: usize = 10;
/// Number of raw parameters returned for onboard-stored effect info.
pub const ONBOARD_INFO_PARAM_COUNT: usize = 13;
/// Number of raw parameters carried by the LED-bin functions.
pub const LED_BIN_PARAM_COUNT: usize = 8;

/// `0xFF` cluster index — refers to all clusters / the multi-cluster context.
pub const ALL_CLUSTERS: u8 = 0xff;
/// `0xFF` effect index — queries the cluster or device level in `getInfo`.
pub const ALL_EFFECTS: u8 = 0xff;

/// Reads a big-endian `u16` at `offset` of a payload.
pub(super) fn be16(payload: &[u8; 16], offset: usize) -> u16 {
    u16::from_be_bytes([payload[offset], payload[offset + 1]])
}

/// Whether a `manage*` call reads or writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive)]
#[repr(u8)]
pub(super) enum GetOrSet {
    Get = 0,
    Set = 1,
}

/// The kind of slot information requested for an onboard-stored effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive, TryFromPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
#[repr(u8)]
pub enum SlotInfoType {
    /// Slot state (validity, length).
    SlotState = 0,
    /// Default playback parameters.
    Defaults = 1,
    /// UUID bytes 0..=10.
    Uuid0To10 = 2,
    /// UUID bytes 11..=16.
    Uuid11To16 = 3,
    /// Effect name characters 0..=10.
    EffectName0To10 = 4,
    /// Effect name characters 11..=21.
    EffectName11To21 = 5,
    /// Effect name characters 21..=31.
    EffectName21To31 = 6,
}

/// An overall RGB power mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive, TryFromPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
#[repr(u8)]
pub enum RgbPowerMode {
    /// Full RGB.
    FullRgb = 1,
    /// Power-save.
    PowerSave = 2,
    /// Power-off.
    PowerOff = 3,
}

/// The power-mode target an effect applies to, packed into `setRgbClusterEffect`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive, TryFromPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
#[repr(u8)]
pub enum PowerModeTarget {
    /// Full-power mode.
    FullPower = 0,
    /// Power-save mode.
    PowerSave = 1,
}

/// Selects which LED bin parameter a LED-bin call addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive, TryFromPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
#[repr(u8)]
pub enum LedBinIndex {
    /// Bin value: brightness.
    BinValueBrightness = 0,
    /// Bin value: color.
    BinValueColor = 1,
    /// Calibration factors.
    CalibrationFactors = 2,
    /// Brightness.
    Brightness = 3,
    /// Colorimetric X.
    ColorimetricX = 4,
    /// Colorimetric Y.
    ColorimetricY = 5,
}

/// The kind of user-activity event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive, FromPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
#[repr(u8)]
pub enum ActivityEventType {
    /// The no-activity timeout was reached.
    NoActivityTimeoutReached = 0,
    /// User activity was detected.
    UserActivityDetected = 1,
    /// A type this crate does not model; carries the raw byte.
    #[num_enum(catch_all)]
    Other(u8),
}

bitflags::bitflags! {
    /// Persistence of a cluster effect, packed into the low two bits of the
    /// `setRgbClusterEffect` flags byte.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    pub struct RgbPersistence: u8 {
        /// Apply to volatile RAM.
        const VOLATILE = 1 << 0;
        /// Store in non-volatile EEPROM.
        const NON_VOLATILE = 1 << 1;
    }
}

bitflags::bitflags! {
    /// Extended device capabilities from `getInfo` (device mode).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    pub struct RgbExtCapabilities: u16 {
        /// `getInfo` for stored effects is supported.
        const GET_ZONE_EFFECT = 1 << 0;
        /// Setting LED bin info is supported.
        const SET_LED_BIN_INFO = 1 << 2;
        /// Only monochrome effects are supported.
        const MONOCHROME_ONLY = 1 << 3;
        /// Effect-sync correction / events are *not* supported.
        const NO_EFFECT_SYNC = 1 << 4;
        /// The shutdown function is supported.
        const SHUTDOWN = 1 << 5;
        /// The cluster-changed event is supported.
        const CLUSTER_CHANGED_EVENT = 1 << 6;
    }
}

bitflags::bitflags! {
    /// Supported non-volatile capabilities from `getInfo` (device mode).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    pub struct RgbNvCapabilities: u16 {
        /// Boot-up effect.
        const BOOT_UP_EFFECT = 1 << 0;
        /// Demo mode.
        const DEMO = 1 << 1;
        /// User demo mode.
        const USER_DEMO_MODE = 1 << 2;
        /// Events display.
        const EVENTS_DISPLAY = 1 << 3;
        /// Active dimming.
        const ACTIVE_DIMMING = 1 << 4;
        /// Ramp down to off.
        const RAMP_DOWN_TO_OFF = 1 << 5;
        /// Shutdown effect.
        const SHUTDOWN_EFFECT = 1 << 6;
    }
}

bitflags::bitflags! {
    /// Software-control flags for `manageSwControl`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    pub struct SwControlFlags: u8 {
        /// Software controls all RGB clusters (required before `setRgbClusterEffect`).
        const ALL_CLUSTERS = 1 << 0;
        /// Software controls power modes (required before `setRgbPowerMode`).
        const POWER_MODES = 1 << 1;
    }
}

bitflags::bitflags! {
    /// Event-notification flags for `manageSwControl`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    pub struct EventsNotificationFlags: u8 {
        /// Emit effect-sync events.
        const EFFECTS_SYNC = 1 << 0;
        /// Emit user-activity events.
        const USER_ACTIVITY = 1 << 1;
        /// Emit no-user-activity-timeout events.
        const NO_USER_ACTIVITY_TIMEOUT = 1 << 2;
    }
}

bitflags::bitflags! {
    /// Display-persistency capabilities of a cluster from `getInfo` (cluster mode).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize))]
    pub struct DisplayPersistencyCapabilities: u8 {
        /// Can persist an "always on" state.
        const ALWAYS_ON = 1 << 0;
        /// Can persist an "always off" state.
        const ALWAYS_OFF = 1 << 1;
        /// Can persist an "on then off" state.
        const ON_THEN_OFF = 1 << 2;
    }
}

/// Device-level information from
/// [`get_device_info`](super::RgbEffectsFeature::get_device_info).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RgbDeviceInfo {
    /// Number of RGB clusters.
    pub cluster_count: u8,
    /// Supported non-volatile capabilities.
    pub nv_capabilities: RgbNvCapabilities,
    /// Extended capabilities.
    pub ext_capabilities: RgbExtCapabilities,
    /// Number of multi-cluster effects.
    pub multicluster_effect_count: u8,
}

impl RgbDeviceInfo {
    pub(super) fn from_payload(payload: &[u8; 16]) -> Self {
        Self {
            cluster_count: payload[2],
            nv_capabilities: RgbNvCapabilities::from_bits_retain(be16(payload, 3)),
            ext_capabilities: RgbExtCapabilities::from_bits_retain(be16(payload, 5)),
            multicluster_effect_count: payload[7],
        }
    }
}

/// Cluster-level information from
/// [`get_cluster_info`](super::RgbEffectsFeature::get_cluster_info).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RgbClusterInfo {
    /// Index of the cluster.
    pub cluster_index: u8,
    /// Physical location of the cluster (raw `locationEffect` value).
    pub location: u16,
    /// Number of effects the cluster supports.
    pub effects_number: u8,
    /// Display persistency capabilities.
    pub display_persistency: DisplayPersistencyCapabilities,
    /// Whether effect persistency to EEPROM is supported.
    pub effect_persistency: bool,
    /// Whether multi-LED patterns are supported.
    pub multiled_pattern: bool,
}

impl RgbClusterInfo {
    pub(super) fn from_payload(payload: &[u8; 16]) -> Self {
        Self {
            cluster_index: payload[0],
            location: be16(payload, 2),
            effects_number: payload[4],
            display_persistency: DisplayPersistencyCapabilities::from_bits_retain(payload[5]),
            effect_persistency: payload[6] != 0,
            multiled_pattern: payload[7] != 0,
        }
    }
}

/// Effect-level information from
/// [`get_effect_info`](super::RgbEffectsFeature::get_effect_info).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RgbEffectInfo {
    /// Index of the cluster.
    pub cluster_index: u8,
    /// Index of the effect within the cluster.
    pub cluster_effect_index: u8,
    /// The effect type identifier (raw `effectID`).
    pub effect_id: u16,
    /// Effect capability bitmask (meaning depends on `effect_id`; `0` means
    /// Raptor-compatibility defaults).
    pub effect_capabilities: u16,
    /// Effect period in milliseconds, or `0` when not available.
    pub effect_period: u16,
}

impl RgbEffectInfo {
    pub(super) fn from_payload(payload: &[u8; 16]) -> Self {
        Self {
            cluster_index: payload[0],
            cluster_effect_index: payload[1],
            effect_id: be16(payload, 2),
            effect_capabilities: be16(payload, 4),
            effect_period: be16(payload, 6),
        }
    }
}

/// Software-control state from
/// [`get_sw_control`](super::RgbEffectsFeature::get_sw_control).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RgbSwControl {
    /// Software-control flags.
    pub control: SwControlFlags,
    /// Event-notification flags.
    pub events: EventsNotificationFlags,
}

/// A non-volatile configuration entry from
/// [`get_nv_config`](super::RgbEffectsFeature::get_nv_config).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RgbNvConfig {
    /// The capability this entry addresses.
    pub capability: RgbNvCapabilities,
    /// The capability state. The meaning varies per capability (commonly
    /// `0` = no change, `1` = enabled, `2` = disabled).
    pub state: u8,
    /// The six capability-specific parameters (reply bytes 4..10).
    ///
    /// Logi Options+ reads and writes all six. None is named here, so a write
    /// built from a read hands every one back unchanged.
    pub params: [u8; 6],
}

/// Power-mode configuration from
/// [`get_power_mode_config`](super::RgbEffectsFeature::get_power_mode_config).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RgbPowerModeConfig {
    /// Power-mode flags (raw).
    pub flags: u16,
    /// No-activity timeout before entering power-save, in seconds.
    pub no_activity_timeout_to_power_save: u16,
    /// No-activity timeout before turning off, in seconds.
    pub no_activity_timeout_to_off: u16,
}

impl RgbPowerModeConfig {
    /// A timeout the v4 spec accepts. `0` is not a documented value.
    /// `0xFFFF` means the device never enters that power mode.
    #[must_use]
    pub const fn timeout_accepted(seconds: u16) -> bool {
        seconds != 0
    }

    /// The same flags, with each timeout replaced when it is `Some`.
    #[must_use]
    pub const fn with_timeouts(self, idle_s: Option<u16>, sleep_s: Option<u16>) -> Self {
        Self {
            flags: self.flags,
            no_activity_timeout_to_power_save: match idle_s {
                Some(seconds) => seconds,
                None => self.no_activity_timeout_to_power_save,
            },
            no_activity_timeout_to_off: match sleep_s {
                Some(seconds) => seconds,
                None => self.no_activity_timeout_to_off,
            },
        }
    }

    pub(super) fn from_payload(payload: &[u8; 16]) -> Self {
        Self {
            flags: be16(payload, 1),
            no_activity_timeout_to_power_save: be16(payload, 3),
            no_activity_timeout_to_off: be16(payload, 5),
        }
    }
}

/// `locationEffect` for the main key cluster (`getInfo` cluster mode).
pub const LOCATION_PRIMARY: u16 = 0x0001;
/// `locationEffect` for the logo cluster.
pub const LOCATION_LOGO: u16 = 0x0002;

/// `effectId` values from the HID++ 2.0 `rgbEffects` v4 `setRgbClusterEffect`
/// table. A cluster's *index* for one of these ids comes from `getEffectInfo`,
/// not from this list.
pub const EFFECT_ID_DISABLED: u16 = 0;
/// Fixed colour. Parameter 4 is the ramp: 0 default, 1 ramp, 2 no smoothing.
pub const EFFECT_ID_FIXED: u16 = 1;
/// Pulsing / breathing with a waveform and a 16-bit period (`effectId` 10).
pub const EFFECT_ID_BREATHING: u16 = 10;
/// Configurable colour cycle (`effectId` 21). Not the `0x8070` cycle id `3`.
pub const EFFECT_ID_CYCLE: u16 = 21;
/// Configurable colour wave (`effectId` 22). Not the `0x8070` wave id `4`.
pub const EFFECT_ID_WAVE: u16 = 22;
/// Configurable ripple (`effectId` 23). Not the `0x8070` ripple id `11`.
pub const EFFECT_ID_RIPPLE: u16 = 23;

/// Values a host can place in the ten `setRgbClusterEffect` parameter bytes.
///
/// Each effect uses a different slice of these. Unused bytes stay zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClusterEffectParams {
    /// Red, green, and blue.
    pub color: [u8; 3],
    /// Period in milliseconds. `0` is what the caller asked to send.
    pub period_ms: u16,
    /// `0` is the firmware default (full). `1`–`100` are explicit.
    pub intensity: u8,
    /// Saturation, `0`–`255`.
    pub saturation: u8,
    /// Wave direction, `0`–`8` in the v4 table (`0` plays every direction).
    pub direction: u8,
    /// Breathing waveform, `0`–`6` (`0` is the firmware default).
    pub form: u8,
    /// Fixed-colour ramp, `0`–`2`.
    pub ramp: u8,
}

/// The ten parameter bytes for `effect_id`, or `None` when this crate has no
/// layout for that id.
///
/// The layout is the HID++ 2.0 `rgbEffects` v4 `effectId` table: fixed colour
/// is red/green/blue/ramp, breathing is colour then a big-endian period,
/// waveform and intensity, and the configurable cycle, wave and ripple put
/// saturation and the big-endian period in the columns that table gives them.
/// `0x8070` zone effects use different ids and a different layout.
#[must_use]
pub fn encode_cluster_effect(effect_id: u16, params: &ClusterEffectParams) -> Option<[u8; 10]> {
    let mut bytes = [0; CLUSTER_EFFECT_PARAM_COUNT];
    let [period_hi, period_lo] = params.period_ms.to_be_bytes();
    let [red, green, blue] = params.color;
    let intensity = if params.intensity > 100 {
        0
    } else {
        params.intensity
    };
    match effect_id {
        EFFECT_ID_DISABLED => {}
        EFFECT_ID_FIXED => {
            bytes[0] = red;
            bytes[1] = green;
            bytes[2] = blue;
            bytes[3] = params.ramp.min(2);
        }
        EFFECT_ID_BREATHING => {
            bytes[0] = red;
            bytes[1] = green;
            bytes[2] = blue;
            bytes[3] = period_hi;
            bytes[4] = period_lo;
            bytes[5] = params.form.min(6);
            bytes[6] = intensity;
        }
        EFFECT_ID_CYCLE => {
            bytes[1] = params.saturation;
            bytes[6] = period_hi;
            bytes[7] = period_lo;
            bytes[8] = intensity;
        }
        EFFECT_ID_WAVE => {
            bytes[1] = params.saturation;
            bytes[6] = period_hi;
            bytes[7] = period_lo;
            bytes[8] = intensity;
            bytes[9] = params.direction.min(8);
        }
        EFFECT_ID_RIPPLE => {
            bytes[0] = red;
            bytes[1] = green;
            bytes[2] = blue;
            bytes[3] = params.saturation;
            bytes[6] = period_hi;
            bytes[7] = period_lo;
        }
        _ => return None,
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::RgbPowerModeConfig;

    /// Live `manageRgbPowerModeConfig` get from a G915 X:
    /// `00 00 00 00 3c 01 2c 00`.
    #[test]
    fn g915_x_live_timeouts_are_60s_then_300s() {
        let mut payload = [0; 16];
        payload[..8].copy_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x3c, 0x01, 0x2c, 0x00]);

        let config = RgbPowerModeConfig::from_payload(&payload);

        assert_eq!(config.flags, 0);
        assert_eq!(config.no_activity_timeout_to_power_save, 60);
        assert_eq!(config.no_activity_timeout_to_off, 300);
        assert!(RgbPowerModeConfig::timeout_accepted(60));
        assert!(RgbPowerModeConfig::timeout_accepted(300));
        assert!(RgbPowerModeConfig::timeout_accepted(0xffff));
        assert!(!RgbPowerModeConfig::timeout_accepted(0));
        let next = config.with_timeouts(Some(90), None);
        assert_eq!(next.flags, 0);
        assert_eq!(next.no_activity_timeout_to_power_save, 90);
        assert_eq!(next.no_activity_timeout_to_off, 300);
    }
}
