//! `openlogi diag lighting <RRGGBB>` — set an online RGB device to a colour
//! or an `0x8071` effect via the same HID++ lighting write path the GUI uses.

use anyhow::{Result, bail};
use clap::{Args, ValueEnum};
use openlogi_core::color::Rgb;
use openlogi_core::config::{Lighting, LightingEffect, LightingZone};
use openlogi_hid::LightingMethod;
use openlogi_hid::write::{HostLighting, LightingWrite, host_lighting};

use super::select_device;

const LIGHTING_FEATURES: &[u16] = &[0x8070, 0x8071, 0x8080, 0x8081];

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Method {
    /// Prefer 0x8070 then 0x8071 effects, falling back to 0x8081 then 0x8080.
    Auto,
    /// Force 0x8070 ColorLedEffects (the fixed-effect onboard override).
    Effects,
    /// Force 0x8080 PerKeyLighting (the raw per-key stream).
    Perkey,
    /// Force 0x8081 PerKeyLighting2 (the zone-addressed successor).
    Perkeyv2,
}

impl From<Method> for LightingMethod {
    fn from(m: Method) -> Self {
        match m {
            Method::Auto => Self::Auto,
            Method::Effects => Self::Effects,
            Method::Perkey => Self::PerKey,
            Method::Perkeyv2 => Self::PerKeyV2,
        }
    }
}

#[derive(Debug, Args)]
pub struct LightingArgs {
    /// Colour as `RRGGBB` hex (e.g. `ff0000` for red).
    pub color: String,

    /// Run against the online device whose name contains this string
    /// (case-insensitive). Useful when several devices are connected.
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,

    /// Which HID++ lighting path to drive. A forced path paints the colour;
    /// `--effect` other than `static` is applied on `auto`.
    #[arg(long, value_enum, default_value_t = Method::Auto)]
    pub method: Method,

    /// Host effect, or `onboard` for the effect stored on the keyboard.
    /// `static` is a solid colour.
    #[arg(long, value_parser = parse_effect, default_value = "static")]
    pub effect: LightingEffect,

    /// Effect period in milliseconds. `0` uses the period the device reports.
    #[arg(long)]
    pub period_ms: Option<u16>,

    /// Intensity, `0`–`100`. `0` is the firmware default (full).
    #[arg(long)]
    pub intensity: Option<u8>,

    /// Saturation, `0`–`255`.
    #[arg(long)]
    pub saturation: Option<u8>,

    /// Wave direction, `0`–`8`. `1` is horizontal.
    #[arg(long)]
    pub direction: Option<u8>,

    /// Breathing waveform, `0`–`6`.
    #[arg(long)]
    pub form: Option<u8>,

    /// Fixed-colour ramp, `0`–`2`.
    #[arg(long)]
    pub ramp: Option<u8>,

    /// Effect for the logo cluster. `onboard` here is ignored.
    #[arg(long, value_parser = parse_effect)]
    pub logo_effect: Option<LightingEffect>,

    /// Colour for the logo cluster, as `RRGGBB`.
    #[arg(long)]
    pub logo_color: Option<String>,
}

fn parse_effect(name: &str) -> Result<LightingEffect, String> {
    LightingEffect::parse(name).ok_or_else(|| {
        format!("unknown effect {name:?} (static, onboard, disabled, breathe, cycle, wave, ripple)")
    })
}

pub async fn run(args: LightingArgs) -> Result<()> {
    let color: Rgb = args.color.trim_start_matches('#').parse()?;
    let logo_color = match args.logo_color.as_deref() {
        Some(color) => Some(color.trim_start_matches('#').parse()?),
        None => None,
    };
    check_range(args.intensity, 100, "intensity")?;
    check_range(args.direction, 8, "direction")?;
    check_range(args.form, 6, "form")?;
    check_range(args.ramp, 2, "ramp")?;

    let mut lighting = Lighting {
        enabled: true,
        color,
        effect: args.effect,
        ..Lighting::default()
    };
    if let Some(period) = args.period_ms {
        lighting.effect_period_ms = period;
    }
    if let Some(intensity) = args.intensity {
        lighting.effect_intensity = intensity;
    }
    if let Some(saturation) = args.saturation {
        lighting.effect_saturation = saturation;
    }
    if let Some(direction) = args.direction {
        lighting.effect_direction = direction;
    }
    if let Some(form) = args.form {
        lighting.effect_form = form;
    }
    if let Some(ramp) = args.ramp {
        lighting.effect_ramp = ramp;
    }
    if args.logo_effect.is_some() || logo_color.is_some() {
        lighting.zones.logo = Some(LightingZone {
            effect: args.logo_effect,
            color: logo_color,
            ..LightingZone::default()
        });
    }

    let (route, name) = select_device(args.device.as_deref(), LIGHTING_FEATURES).await?;
    let method: LightingMethod = args.method.into();
    if method != LightingMethod::Auto {
        let (r, g, b) = color.components();
        println!("setting {name} ({route}) to #{r:02x}{g:02x}{b:02x} via {method:?}");
        openlogi_hid::set_keyboard_color_with(&route, method, r, g, b).await?;
        println!("done — {name} should now be solid #{r:02x}{g:02x}{b:02x}");
        return Ok(());
    }
    match host_lighting(&lighting) {
        HostLighting::HandBack => {
            println!("handing {name} ({route}) back to its stored effect");
            openlogi_hid::hand_back_keyboard_lighting(&route).await?;
            println!("done — {name} should show the effect stored on it");
        }
        HostLighting::Paint(color) => {
            let (r, g, b) = color.components();
            println!("setting {name} ({route}) to #{r:02x}{g:02x}{b:02x} via {method:?}");
            openlogi_hid::set_keyboard_color_with(&route, method, r, g, b).await?;
            println!("done — {name} should now be solid #{r:02x}{g:02x}{b:02x}");
        }
        HostLighting::Animate(animation) => {
            println!(
                "setting {name} ({route}) to {:?} via 0x8071",
                animation.primary.kind
            );
            openlogi_hid::apply_keyboard_lighting(
                &route,
                LightingWrite {
                    method,
                    color: animation.primary.color,
                    animation: Some(animation),
                },
            )
            .await?;
            println!("done — {name} should now play {:?}", animation.primary.kind);
        }
    }
    Ok(())
}

fn check_range(value: Option<u8>, max: u8, name: &str) -> Result<()> {
    if value.is_some_and(|value| value > max) {
        bail!("{name} must be between 0 and {max}");
    }
    Ok(())
}

#[cfg(test)]
mod color_validation_tests {
    use openlogi_core::color::RgbParseError;

    use super::{LightingArgs, LightingEffect, Method, run};

    fn args(color: &str) -> LightingArgs {
        LightingArgs {
            color: color.to_string(),
            device: None,
            method: Method::Auto,
            effect: LightingEffect::Static,
            period_ms: None,
            intensity: None,
            saturation: None,
            direction: None,
            form: None,
            ramp: None,
            logo_effect: None,
            logo_color: None,
        }
    }

    /// Invalid colours are rejected before any device I/O, so `run` is safe to
    /// call in-process here. Valid colours proceed to hardware enumeration and
    /// are deliberately not exercised.
    #[tokio::test]
    async fn rejects_malformed_colors_before_touching_hardware() {
        for bad in ["zzz", "ff000", "ff00001", "gg0000", ""] {
            let err = run(args(bad)).await.unwrap_err();
            assert!(
                err.downcast_ref::<RgbParseError>().is_some(),
                "{bad:?} should fail Rgb parsing, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn hash_prefix_is_stripped_before_validation() {
        // `#zzzzzz` still fails, and the rejected input the error reports is
        // `zzzzzz` — proving the `#` is stripped rather than counted toward
        // the 6-digit length.
        let err = run(args("#zzzzzz")).await.unwrap_err();
        let parse = err
            .downcast_ref::<RgbParseError>()
            .expect("Rgb parse error");
        assert_eq!(
            parse.to_string(),
            r#"invalid RGB color "zzzzzz": expected 6 hex digits ("RRGGBB", no '#')"#
        );
    }
}
