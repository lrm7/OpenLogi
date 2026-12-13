//! Keyboard drawing format for the G915 X lighting panel.
//!
//! The desktop draws either the tenkeyless board or the full-size board. Auto
//! picks from the name and the model ids the device already reports. A manual
//! choice wins. Nothing here talks to the keyboard.

use serde::{Deserialize, Serialize};

/// `65535`: the firmware's "never" for both power timeouts.
pub const TIMEOUT_NEVER: u16 = 65535;

/// Which board the lighting tab draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardFormat {
    /// Tenkeyless, including the top media strip.
    Tkl,
    /// Full size, with the G column and the numeric pad.
    Full,
}

/// Saved choice for [`KeyboardFormat`]. `auto` is the default and is omitted
/// from `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyboardLayoutSetting {
    /// Detect the board. An unrecognized keyboard is drawn tenkeyless.
    #[default]
    Auto,
    /// Draw the tenkeyless board.
    Tkl,
    /// Draw the full-size board.
    Full,
}

impl KeyboardLayoutSetting {
    /// `skip_serializing_if`: the default stays out of the file.
    #[must_use]
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// The board a manual choice draws.
    #[must_use]
    pub const fn format(self) -> Option<KeyboardFormat> {
        match self {
            Self::Auto => None,
            Self::Tkl => Some(KeyboardFormat::Tkl),
            Self::Full => Some(KeyboardFormat::Full),
        }
    }
}

/// What the layout card says, and which board to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutResolution {
    /// Auto matched a known board.
    Recognized(KeyboardFormat),
    /// The user picked `chosen`. `auto` is what detection would have said.
    Manual {
        /// The board the user picked.
        chosen: KeyboardFormat,
        /// What Auto would draw, when the device is recognized.
        auto: Option<KeyboardFormat>,
    },
    /// Auto found nothing. The board is drawn tenkeyless.
    Unrecognized,
}

impl LayoutResolution {
    /// The board to draw.
    #[must_use]
    pub const fn format(self) -> KeyboardFormat {
        match self {
            Self::Recognized(format) | Self::Manual { chosen: format, .. } => format,
            Self::Unrecognized => KeyboardFormat::Tkl,
        }
    }
}

/// Names and ids the desktop already has for one keyboard. Borrowed so a
/// caller can pass the record's fields without copying them.
#[derive(Debug, Clone, Copy)]
pub struct KeyboardIdentity<'a> {
    /// Device name from feature `0x0005`, when the agent reported one.
    pub codename: Option<&'a str>,
    /// The model name the window shows.
    pub model_name: Option<&'a str>,
    /// Wireless product id, when the receiver reported one.
    pub wpid: Option<u16>,
    /// Model ids from feature `0x0003`, plus a direct USB product id.
    pub model_ids: &'a [u16],
    /// `Some(true)` when a `0x8081` read listed any id from 180 through 188.
    /// `None` when that page was not read. Only consulted after the name and
    /// the ids miss.
    pub g_key_ids_present: Option<bool>,
}

const TKL_NAMES: &[&str] = &["G915 X LS TKL", "G915 X LIGHTSPEED TKL"];
const FULL_NAMES: &[&str] = &["G915 X LS", "G915 X LIGHTSPEED"];
const TKL_IDS: &[u16] = &[0x40B6, 0xB38B, 0xC357];
const FULL_IDS: &[u16] = &[0x40B5, 0xB38A, 0xC356];

/// Collapse spaces and compare in uppercase, so `"G915 X LS"` is not treated
/// as a prefix of `"G915 X LS TKL"`.
fn normalize_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase()
}

fn name_matches(identity: &KeyboardIdentity<'_>, names: &[&str]) -> bool {
    [identity.codename, identity.model_name]
        .into_iter()
        .flatten()
        .any(|name| {
            let normalized = normalize_name(name);
            names.iter().any(|candidate| normalized == *candidate)
        })
}

fn id_matches(identity: &KeyboardIdentity<'_>, ids: &[u16]) -> bool {
    identity.wpid.is_some_and(|id| ids.contains(&id))
        || identity.model_ids.iter().any(|id| ids.contains(id))
}

/// Steps 1 and 2 of detection: the name, then the wireless and model ids.
/// This is what decides the new lighting panel. Step 3 needs a `0x8081` read
/// the desktop does not have yet.
fn by_name_or_ids(identity: &KeyboardIdentity<'_>) -> Option<KeyboardFormat> {
    // Tenkeyless names first: "G915 X LS" is a prefix of "G915 X LS TKL".
    if name_matches(identity, TKL_NAMES) {
        return Some(KeyboardFormat::Tkl);
    }
    if name_matches(identity, FULL_NAMES) {
        return Some(KeyboardFormat::Full);
    }
    if id_matches(identity, TKL_IDS) {
        return Some(KeyboardFormat::Tkl);
    }
    if id_matches(identity, FULL_IDS) {
        return Some(KeyboardFormat::Full);
    }
    None
}

/// The board Auto would pick, including the optional `0x8081` step.
#[must_use]
pub fn detect_keyboard_format(identity: &KeyboardIdentity<'_>) -> Option<KeyboardFormat> {
    if let Some(format) = by_name_or_ids(identity) {
        return Some(format);
    }
    match identity.g_key_ids_present {
        Some(true) => Some(KeyboardFormat::Full),
        Some(false) => Some(KeyboardFormat::Tkl),
        None => None,
    }
}

/// Whether this keyboard is a known G915 X, the devices that ship `0x8071`
/// version 4. Other RGB keyboards keep the existing lighting panel.
#[must_use]
pub fn shows_rgb_effects_v4_panel(identity: &KeyboardIdentity<'_>) -> bool {
    by_name_or_ids(identity).is_some()
}

/// Apply `setting` on top of detection.
#[must_use]
pub fn resolve_keyboard_layout(
    identity: &KeyboardIdentity<'_>,
    setting: KeyboardLayoutSetting,
) -> LayoutResolution {
    let auto = detect_keyboard_format(identity);
    match setting.format() {
        Some(chosen) => LayoutResolution::Manual { chosen, auto },
        None => match auto {
            Some(format) => LayoutResolution::Recognized(format),
            None => LayoutResolution::Unrecognized,
        },
    }
}

/// Both timeouts count from the last key. Sleep may be never. A finite sleep
/// has to be at least the idle time, and "idle never" only pairs with
/// "sleep never". `0` is rejected by the writer before this runs.
#[must_use]
pub const fn power_timeouts_ordered(idle_s: u16, sleep_s: u16) -> bool {
    sleep_s == TIMEOUT_NEVER || (idle_s != TIMEOUT_NEVER && sleep_s >= idle_s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(codename: &str) -> KeyboardIdentity<'_> {
        KeyboardIdentity {
            codename: Some(codename),
            model_name: None,
            wpid: None,
            model_ids: &[],
            g_key_ids_present: None,
        }
    }

    #[test]
    fn tenkeyless_name_wins_over_the_full_size_prefix() {
        assert_eq!(
            detect_keyboard_format(&named("G915 X LS TKL")),
            Some(KeyboardFormat::Tkl)
        );
        assert_eq!(
            detect_keyboard_format(&named("  g915   x lightspeed tkl ")),
            Some(KeyboardFormat::Tkl)
        );
        assert_eq!(
            detect_keyboard_format(&named("G915 X LS")),
            Some(KeyboardFormat::Full)
        );
        assert_eq!(
            detect_keyboard_format(&named("G915 X LIGHTSPEED")),
            Some(KeyboardFormat::Full)
        );
    }

    #[test]
    fn known_ids_detect_each_board() {
        let tkl = KeyboardIdentity {
            codename: None,
            model_name: None,
            wpid: Some(0x40B6),
            model_ids: &[0xB38B, 0x40B6, 0xC357],
            g_key_ids_present: None,
        };
        assert_eq!(detect_keyboard_format(&tkl), Some(KeyboardFormat::Tkl));
        assert!(shows_rgb_effects_v4_panel(&tkl));

        let full = KeyboardIdentity {
            codename: Some("something else"),
            model_name: None,
            wpid: None,
            model_ids: &[0xC356],
            g_key_ids_present: None,
        };
        assert_eq!(detect_keyboard_format(&full), Some(KeyboardFormat::Full));
    }

    #[test]
    fn g_key_ids_are_only_the_third_step() {
        let unknown = KeyboardIdentity {
            codename: Some("Other keyboard"),
            model_name: None,
            wpid: Some(0x407C),
            model_ids: &[0xB354, 0x407C, 0xC33E],
            g_key_ids_present: Some(true),
        };
        assert_eq!(detect_keyboard_format(&unknown), Some(KeyboardFormat::Full));
        assert!(!shows_rgb_effects_v4_panel(&unknown));

        let tkl_by_absence = KeyboardIdentity {
            g_key_ids_present: Some(false),
            ..unknown
        };
        assert_eq!(
            detect_keyboard_format(&tkl_by_absence),
            Some(KeyboardFormat::Tkl)
        );
    }

    #[test]
    fn the_original_g915_is_not_this_panel() {
        let original = named("G915 TKL LIGHTSPEED Wireless RGB Mechanical Gaming Keyboard");
        assert_eq!(detect_keyboard_format(&original), None);
        assert!(!shows_rgb_effects_v4_panel(&original));
    }

    #[test]
    fn manual_choice_wins_and_unrecognized_draws_tenkeyless() {
        let unknown = KeyboardIdentity {
            codename: None,
            model_name: None,
            wpid: None,
            model_ids: &[],
            g_key_ids_present: None,
        };
        assert_eq!(
            resolve_keyboard_layout(&unknown, KeyboardLayoutSetting::Auto),
            LayoutResolution::Unrecognized
        );
        assert_eq!(
            resolve_keyboard_layout(&unknown, KeyboardLayoutSetting::Auto).format(),
            KeyboardFormat::Tkl
        );
        let known = named("G915 X LS");
        assert_eq!(
            resolve_keyboard_layout(&known, KeyboardLayoutSetting::Tkl),
            LayoutResolution::Manual {
                chosen: KeyboardFormat::Tkl,
                auto: Some(KeyboardFormat::Full),
            }
        );
    }

    #[test]
    fn layout_defaults_to_auto_and_stays_out_of_the_file() {
        let device: crate::config::DeviceConfig = toml::from_str("dpi = 800").expect("device");
        assert_eq!(device.layout, KeyboardLayoutSetting::Auto);
        let stored = toml::to_string(&device).expect("toml");
        assert!(
            !stored.contains("layout"),
            "auto is the default and is omitted, got {stored}"
        );

        let chosen: crate::config::DeviceConfig = toml::from_str("layout = \"tkl\"").expect("tkl");
        assert_eq!(chosen.layout, KeyboardLayoutSetting::Tkl);
        assert!(
            toml::to_string(&chosen)
                .expect("toml")
                .contains("layout = \"tkl\"")
        );
    }

    #[test]
    fn sleep_must_be_at_least_idle_unless_it_is_never() {
        assert!(power_timeouts_ordered(60, 600));
        assert!(power_timeouts_ordered(60, 60));
        assert!(power_timeouts_ordered(60, TIMEOUT_NEVER));
        assert!(power_timeouts_ordered(TIMEOUT_NEVER, TIMEOUT_NEVER));
        assert!(!power_timeouts_ordered(120, 60));
        assert!(!power_timeouts_ordered(TIMEOUT_NEVER, 60));
    }
}
