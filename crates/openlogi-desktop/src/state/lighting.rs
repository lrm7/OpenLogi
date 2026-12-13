//! Per-device RGB keyboard lighting settings.

use openlogi_core::color::Rgb;
use openlogi_core::config::{KeyboardLayoutSetting, Lighting};
use openlogi_core::device_order::PhysicalDeviceKey;
use openlogi_core::hid::WriteError;
use openlogi_ipc::KeyboardLightingReading;
use tracing::debug;

use super::events::StateEvents;
use super::{AppState, StateEvent};

/// The last brightness and power-timeout read for one keyboard.
#[derive(Clone, Debug, Default)]
pub(crate) struct KeyboardLightingCache {
    /// Present once a read has succeeded.
    pub reading: Option<KeyboardLightingReading>,
    /// Why the last read failed.
    pub read_error: Option<String>,
    /// Why the last timeout write was refused.
    pub write_error: Option<String>,
    /// A read is in flight or already stored, so a refresh does not stack.
    requested: bool,
}

impl AppState {
    /// The lighting config for the active device, or the default when none is
    /// stored / no device is selected.
    #[must_use]
    pub fn lighting(&self) -> Lighting {
        self.current_record()
            .and_then(|record| {
                let key = record.persistent_config_key()?;
                self.lighting_for(key, &record.route_key)
            })
            .unwrap_or_default()
    }
    /// The stored lighting config for `key` on `route_key`, or `None` when
    /// unset (or overridden to unset on that link).
    #[must_use]
    pub fn lighting_for(&self, key: &str, route_key: &str) -> Option<Lighting> {
        if PhysicalDeviceKey::is_transient(key)
            || self
                .devices
                .records
                .iter()
                .any(|record| record.config_key == key && !record.is_persistent())
        {
            return None;
        }
        self.config
            .devices
            .get(key)
            .and_then(|device| device.effective_lighting(route_key))
            .cloned()
    }
    /// Persist a new lighting config for the active device and push it to the
    /// hardware (best-effort). No-op when no device is selected.
    pub fn commit_lighting(&mut self, lighting: Lighting) -> StateEvents {
        let events = self.for_current_device(StateEvent::LightingChanged);
        let Some(record) = self.current_record() else {
            debug!("no active device — lighting change ignored");
            return events;
        };
        let key = record.persistent_config_key().map(str::to_string);
        let target = record.route.clone();
        if let Some(key) = key {
            self.config
                .edit(|config| config.set_lighting(&key, lighting.clone()));
            // Keep the agent's config copy fresh: it re-applies the saved colour
            // when the keyboard reconnects, and without the reload it would
            // replay whatever was saved the last time something *else* reloaded.
            if !self.persist_and_reload("lighting") {
                return events;
            }
        } else {
            debug!("transient device lighting applied without persistence");
        }
        if let Some(route) = target {
            self.send_ipc(crate::services::ipc::SetLighting { route, lighting });
        }
        events
    }

    /// Config key of the active device, when its settings can be stored.
    #[must_use]
    pub fn current_persistent_key(&self) -> Option<&str> {
        self.current_record()
            .and_then(|record| record.persistent_config_key())
    }

    /// Saved idle and sleep timeouts. `None` leaves the keyboard's value.
    #[must_use]
    pub fn power_timeouts(&self) -> (Option<u16>, Option<u16>) {
        let Some(key) = self.current_persistent_key() else {
            return (None, None);
        };
        self.config.devices.get(key).map_or((None, None), |device| {
            (device.idle_timeout_s, device.sleep_timeout_s)
        })
    }

    /// The board choice for the active device.
    #[must_use]
    pub fn keyboard_layout(&self) -> KeyboardLayoutSetting {
        self.current_record()
            .and_then(|record| record.persistent_config_key())
            .and_then(|key| self.config.devices.get(key))
            .map_or_else(KeyboardLayoutSetting::default, |device| device.layout)
    }

    /// Persist the board choice. Drawing it needs no device write.
    pub fn commit_keyboard_layout(&mut self, layout: KeyboardLayoutSetting) -> StateEvents {
        let events = self.for_current_device(StateEvent::DeviceConfigChanged);
        let Some(key) = self
            .current_record()
            .and_then(|record| record.persistent_config_key())
            .map(str::to_string)
        else {
            return events;
        };
        self.config
            .edit(|config| config.devices.entry(key).or_default().layout = layout);
        self.persist_and_reload("keyboard layout");
        events
    }

    /// The saved per-key colors, newest first, at most twelve.
    #[must_use]
    pub fn lighting_saved_colors(&self) -> Vec<Rgb> {
        self.app_settings().lighting_saved_colors.clone()
    }

    /// Remember `color` for the per-key page. A duplicate moves to the front.
    pub fn save_lighting_color(&mut self, color: Rgb) -> StateEvents {
        self.config.edit(|config| {
            let colors = &mut config.app_settings.lighting_saved_colors;
            colors.retain(|saved| *saved != color);
            colors.insert(0, color);
            colors.truncate(12);
        });
        self.persist_config("saved lighting color");
        StateEvent::SettingsChanged.into()
    }

    /// Idle and sleep seconds to store. `None` on a side leaves the keyboard's
    /// own value. Both `None` does not write the keyboard.
    pub fn commit_power_timeouts(
        &mut self,
        idle_s: Option<u16>,
        sleep_s: Option<u16>,
    ) -> StateEvents {
        let events = self.for_current_device(StateEvent::DeviceConfigChanged);
        let Some(record) = self.current_record() else {
            return events;
        };
        let Some(key) = record.persistent_config_key().map(str::to_string) else {
            return events;
        };
        let route = record.route.clone();
        self.config.edit(|config| {
            let device = config.devices.entry(key.clone()).or_default();
            device.idle_timeout_s = idle_s;
            device.sleep_timeout_s = sleep_s;
        });
        if !self.persist_and_reload("power timeouts") {
            return events;
        }
        self.keyboard_lighting
            .entry(key.clone())
            .or_default()
            .write_error = None;
        if (idle_s.is_some() || sleep_s.is_some())
            && let Some(route) = route
        {
            self.send_ipc(crate::services::ipc::SetRgbPowerTimeouts {
                key,
                route,
                idle_s,
                sleep_s,
            });
        }
        events
    }

    /// The cached brightness and timeouts for `key`.
    #[must_use]
    pub fn keyboard_lighting(&self, key: &str) -> Option<&KeyboardLightingCache> {
        self.keyboard_lighting.get(key)
    }

    /// Ask the agent for the active keyboard's brightness and timeouts once.
    pub fn load_keyboard_lighting(&mut self) {
        let Some(record) = self.current_record() else {
            return;
        };
        if !crate::features::lighting::g915::shows_panel(record) {
            return;
        }
        let Some(key) = record.persistent_config_key().map(str::to_string) else {
            return;
        };
        let Some(route) = record.route.clone() else {
            return;
        };
        let cache = self.keyboard_lighting.entry(key.clone()).or_default();
        if cache.requested {
            return;
        }
        cache.requested = true;
        self.send_ipc(crate::services::ipc::ReadKeyboardLighting { key, route });
    }

    /// Try the brightness and timeout read again.
    pub fn retry_keyboard_lighting(&mut self) -> StateEvents {
        let events = self.for_current_device(StateEvent::KeyboardLightingChanged);
        let key = self
            .current_record()
            .and_then(|record| record.persistent_config_key().map(str::to_owned));
        if let Some(key) = key.as_deref()
            && let Some(cache) = self.keyboard_lighting.get_mut(key)
        {
            cache.requested = false;
            cache.read_error = None;
        }
        self.load_keyboard_lighting();
        events
    }

    pub(crate) fn apply_keyboard_lighting_read(
        &mut self,
        key: &str,
        result: Result<KeyboardLightingReading, WriteError>,
    ) -> StateEvents {
        let events = if self
            .current_record()
            .is_some_and(|record| record.persistent_config_key() == Some(key))
        {
            self.for_current_device(StateEvent::KeyboardLightingChanged)
        } else {
            StateEvents::default()
        };
        let cache = self.keyboard_lighting.entry(key.to_string()).or_default();
        cache.requested = true;
        match result {
            Ok(reading) => {
                cache.reading = Some(reading);
                cache.read_error = None;
            }
            Err(error) => cache.read_error = Some(error.to_string()),
        }
        events
    }

    pub(crate) fn apply_rgb_power_written(
        &mut self,
        key: &str,
        result: Result<(), WriteError>,
    ) -> StateEvents {
        let events = if self
            .current_record()
            .is_some_and(|record| record.persistent_config_key() == Some(key))
        {
            self.for_current_device(StateEvent::KeyboardLightingChanged)
        } else {
            StateEvents::default()
        };
        let cache = self.keyboard_lighting.entry(key.to_string()).or_default();
        cache.write_error = result.err().map(|error| error.to_string());
        events
    }
}
