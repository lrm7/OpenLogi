//! Keyboard RGB and standalone light settings, including colour parsing and its legacy form.

use super::*;

#[test]
fn per_key_colors_roundtrip_with_string_toml_keys() {
    let mut cfg = Config::default();
    let mut per_key = PerKeyLighting::default();
    per_key.keys.insert(1, "ff3b30".parse().expect("valid hex"));
    per_key.base = PerKeyBase::Off;
    cfg.set_lighting(
        "g915x",
        Lighting {
            per_key: Some(per_key),
            ..Lighting::default()
        },
    );
    let restored = write_and_read(&cfg);
    let color: crate::color::Rgb = "ff3b30".parse().expect("valid hex");
    let keys = &restored
        .lighting("g915x")
        .expect("lighting")
        .per_key
        .expect("per key")
        .keys;
    assert_eq!(keys.get(&1), Some(&color));
}

#[test]
fn lighting_roundtrips_per_device() {
    let mut cfg = Config::default();
    cfg.set_lighting(
        "g513",
        Lighting {
            enabled: true,
            color: "00aabb".parse().expect("valid hex"),
            brightness: 75,
            ..Lighting::default()
        },
    );
    let restored = write_and_read(&cfg);
    assert_eq!(
        restored.lighting("g513"),
        Some(Lighting {
            enabled: true,
            color: "00aabb".parse().expect("valid hex"),
            brightness: 75,
            ..Lighting::default()
        })
    );
    assert_eq!(restored.lighting("absent"), None);
}

#[test]
fn standalone_light_settings_roundtrip_per_device() {
    let mut cfg = Config::default();
    cfg.set_light(
        "raw:046d:c900:ff43:0202:serial:glow",
        LightSettings {
            enabled: false,
            auto_camera: false,
            brightness_percent: 65,
            temperature_kelvin: Some(4600),
            color: None,
        },
    );
    let restored = write_and_read(&cfg);
    assert_eq!(
        restored.light("raw:046d:c900:ff43:0202:serial:glow"),
        Some(LightSettings {
            enabled: false,
            auto_camera: false,
            brightness_percent: 65,
            temperature_kelvin: Some(4600),
            color: None,
        })
    );
    assert_eq!(restored.light("absent"), None);
}

#[test]
fn standalone_light_brightness_outside_percentage_range_is_rejected() {
    let error = toml::from_str::<Config>(
        r"
            schema_version = 3
            [devices.glow.light]
            enabled = true
            brightness_percent = 255
        ",
    )
    .expect_err("out-of-range brightness must fail");
    assert!(error.to_string().contains("between 0 and 100"));
}

#[test]
fn standalone_light_camera_automation_roundtrips() {
    let mut cfg = Config::default();
    cfg.set_light(
        "raw:046d:c900:ff43:0202:serial:glow",
        LightSettings {
            enabled: true,
            auto_camera: true,
            brightness_percent: 80,
            temperature_kelvin: Some(5000),
            color: None,
        },
    );

    let restored = write_and_read(&cfg);
    assert_eq!(
        restored
            .light("raw:046d:c900:ff43:0202:serial:glow")
            .map(|light| light.auto_camera),
        Some(true)
    );
}

#[test]
fn a_lighting_effect_and_logo_zone_roundtrip() {
    let source = r##"
        schema_version = 12
        [devices.g915.lighting]
        enabled = true
        color = "62A0EA"
        brightness = 100
        effect = "wave"
        effect_period_ms = 5000
        effect_intensity = 100
        effect_saturation = 255
        effect_direction = 1
        effect_form = 1
        effect_ramp = 0

        [devices.g915.lighting.zones.logo]
        effect = "static"
        color = "#1A5FB4"
        period_ms = 4000
    "##;
    let cfg: Config = toml::from_str(source).expect("effect config");
    let lighting = cfg.lighting("g915").expect("g915");
    assert_eq!(lighting.effect, LightingEffect::Wave);
    assert_eq!(lighting.effect_form, 1);
    let logo = lighting.zones.logo.expect("logo");
    assert_eq!(logo.effect, Some(LightingEffect::Static));
    assert_eq!(logo.color, Some(crate::color::Rgb::new(0x1a, 0x5f, 0xb4)));
    assert_eq!(logo.period_ms, Some(4000));
}

#[test]
fn an_old_lighting_block_stays_a_static_colour() {
    let cfg: Config = toml::from_str(
        r#"
            schema_version = 11
            [devices.g513.lighting]
            enabled = true
            color = "ff0000"
            brightness = 40
        "#,
    )
    .expect("v11 lighting");
    let lighting = cfg.lighting("g513").expect("g513");
    assert_eq!(lighting.effect, LightingEffect::Static);
    assert_eq!(lighting.effect_period_ms, 5000);
    assert!(lighting.zones.logo.is_none());
}

#[test]
fn lighting_effect_parameters_outside_range_are_rejected() {
    let error = toml::from_str::<Config>(
        r"
            schema_version = 12
            [devices.g915.lighting]
            effect_intensity = 101
        ",
    )
    .expect_err("intensity above 100");
    assert!(error.to_string().contains("intensity"));
}

#[test]
fn unparseable_lighting_color_is_rejected() {
    let error = toml::from_str::<Config>(
        r#"
            schema_version = 3
            [devices.g513.lighting]
            enabled = true
            color = "red"
            brightness = 50
        "#,
    )
    .expect_err("invalid RGB must fail");
    assert!(error.to_string().contains("invalid RGB color"));
}

#[test]
fn hash_prefixed_lighting_color_migrates_to_canonical_hex() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r##"
            schema_version = 3
            [devices.g513.lighting]
            enabled = true
            color = "#ff0000"
            brightness = 50
        "##,
    )
    .expect("write config");

    let cfg = Config::load_from_path(&path).expect("load hash-prefixed color");
    assert_eq!(
        cfg.lighting("g513").map(|lighting| lighting.color),
        Some(crate::color::Rgb::new(0xff, 0x00, 0x00))
    );

    cfg.save_to_path(&path).expect("save canonical color");
    let saved = fs::read_to_string(path).expect("read saved config");
    assert!(saved.contains("color = \"ff0000\""));
    assert!(!saved.contains("color = \"#"));
}

/// A light that takes a command outside the settings app keeps it in the
/// settings saved for it. A light with none stays without: the agent writes
/// nothing to it when it reconnects, so saving defaults alongside the one
/// command would change the controls the user left alone.
#[test]
fn a_light_command_is_saved_only_in_settings_the_light_already_has() {
    use crate::device_order::{DeviceIdentity as Identity, DeviceStableId};
    use crate::hid::{DIRECT_DEVICE_INDEX, DeviceRoute, LightCommand};

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let route = DeviceRoute::RawHid {
        vendor_id: 0x046d,
        product_id: 0xc900,
        usage_page: 0xff43,
        usage_id: 0x0202,
        identity: "serial:glow".to_owned(),
    };
    let stable =
        DeviceStableId::from_parts(Some(&route), DIRECT_DEVICE_INDEX, Some("glow"), [0; 4]);
    let identity = Identity::from_parts(Some("glow"), [0; 4]);
    let key = Config::default()
        .resolve_device_key(&stable, Some(&identity))
        .expect("a serial names the light");
    let dim = |path: &std::path::Path| {
        let mut edit = DeviceEdit::load(path, &stable, Some(&identity)).expect("load");
        edit.set(DeviceSetting::Light(LightCommand::BrightnessPercent(40)))
            .expect("a light command is never refused");
        edit.commit().expect("save");
        Config::load_from_path(path)
            .expect("reload")
            .light(key.as_str())
    };

    Config::default().save_to_path(&path).expect("save");
    assert_eq!(dim(&path), None);

    let mut config = Config::default();
    config.set_light(key.as_str(), LightSettings::new(false, 80, Some(4000)));
    config.save_to_path(&path).expect("save");
    assert_eq!(dim(&path), Some(LightSettings::new(false, 40, Some(4000))));
}

const KEYBOARD: &str = "serial:keyboard";

fn wave() -> Lighting {
    Lighting {
        enabled: true,
        effect: LightingEffect::Wave,
        effect_period_ms: 5000,
        effect_intensity: 100,
        effect_saturation: 255,
        effect_direction: 1,
        color: "62a0ea".parse().expect("colour"),
        brightness: 100,
        ..Lighting::default()
    }
}

#[test]
fn short_lighting_field_names_load() {
    let source = r#"
schema_version = 13

[devices."serial:keyboard".lighting]
enabled = true
effect = "wave"
period = 5000
intensity = 100
saturation = 255
direction = 1
color = "62A0EA"
brightness = 100
"#;
    let config: Config = toml::from_str(source).expect("short names are the same fields");
    let LightingConfigMatch::Matched {
        key,
        lighting,
        via_identity,
        link_override,
    } = config.match_lighting(KEYBOARD, "", Some("keyboard"), [0; 4])
    else {
        panic!("lighting should match");
    };
    assert_eq!(key, KEYBOARD);
    assert!(!via_identity);
    assert!(!link_override);
    assert_eq!(lighting, &wave());
}

#[test]
fn an_unknown_lighting_field_is_still_rejected() {
    let source = r#"
schema_version = 13

[devices."serial:keyboard".lighting]
effect = "wave"
tempo = 1
"#;
    assert!(
        toml::from_str::<Config>(source).is_err(),
        "an unknown field still rejects the file"
    );
}

#[test]
fn lighting_matches_a_different_case_and_the_identity_key() {
    let mut config = Config::default();
    config.set_lighting("serial:Keyboard", wave());
    let LightingConfigMatch::Matched {
        key, via_identity, ..
    } = config.match_lighting(KEYBOARD, "", Some("Keyboard"), [0; 4])
    else {
        panic!("case must not hide the block");
    };
    assert_eq!(key, "serial:Keyboard");
    assert!(!via_identity);

    let mut config = Config::default();
    config.set_device_enabled("receiver:abc:slot:1", true);
    config.set_lighting("unit:01020304", wave());
    let LightingConfigMatch::Matched {
        key, via_identity, ..
    } = config.match_lighting("receiver:abc:slot:1", "", None, [1, 2, 3, 4])
    else {
        panic!("the unit key is the same device");
    };
    assert_eq!(key, "unit:01020304");
    assert!(via_identity);
}

#[test]
fn lighting_misses_say_why() {
    let config = Config::default();
    assert_eq!(
        config
            .match_lighting(KEYBOARD, "", Some("keyboard"), [0; 4])
            .reason(),
        "no device entry"
    );

    let mut config = Config::default();
    config.set_device_enabled(KEYBOARD, true);
    assert_eq!(
        config
            .match_lighting(KEYBOARD, "", Some("keyboard"), [0; 4])
            .reason(),
        "entry has no lighting block"
    );

    config.set_lighting(KEYBOARD, wave());
    config.set_device_enabled(KEYBOARD, false);
    assert_eq!(
        config
            .match_lighting(KEYBOARD, "", Some("keyboard"), [0; 4])
            .reason(),
        "device disabled"
    );
}
