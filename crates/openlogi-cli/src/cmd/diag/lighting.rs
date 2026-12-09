//! `openlogi diag lighting <RRGGBB>` — set an online RGB device to a colour
//! or an `0x8071` effect via the same HID++ lighting write path the GUI uses.

use anyhow::{Result, bail};
use clap::{Args, ValueEnum};
use openlogi_core::color::Rgb;
use openlogi_core::config::{Lighting, LightingEffect, LightingZone};
use openlogi_hid::LightingMethod;
use openlogi_hid::write::{
    HostLighting, LightingWrite, RIPPLE_PERIOD_MAX, RIPPLE_PERIOD_MIN, host_lighting,
    period_for_effect,
};

use super::select_device;

const LIGHTING_FEATURES: &[u16] = &[0x8070, 0x8071, 0x8080, 0x8081];

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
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
    /// Colour as `RRGGBB` hex (e.g. `ff0000` for red). Required for `static`,
    /// `disabled`, `breathe`, and `ripple`. `cycle`, `wave`, and `onboard`
    /// do not use one.
    pub color: Option<String>,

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

/// Validate the flags and build the lighting they name. No device I/O.
fn prepare(args: &LightingArgs) -> Result<Lighting> {
    let logo_color = match args.logo_color.as_deref() {
        Some(color) => Some(color.trim_start_matches('#').parse()?),
        None => None,
    };
    check_range(args.intensity, 100, "intensity")?;
    check_range(args.direction, 8, "direction")?;
    check_range(args.form, 6, "form")?;
    check_range(args.ramp, 2, "ramp")?;
    if args.method != Method::Auto && args.color.is_none() {
        bail!("a forced lighting method paints a colour, so RRGGBB is required");
    }
    let color = color_for(args)?;
    if let Some(period) = args.period_ms
        && args.effect == LightingEffect::Ripple
        && period != 0
        && period_for_effect(args.effect, period) == 0
    {
        bail!(
            "ripple --period-ms must be {RIPPLE_PERIOD_MIN}..={RIPPLE_PERIOD_MAX} \
             (got {period}). Omit it to use the period the keyboard reports; \
             5000 is the default for other effects and is not valid for ripple"
        );
    }

    let mut lighting = Lighting {
        enabled: true,
        color,
        effect: args.effect,
        ..Lighting::default()
    };
    if let Some(period) = args.period_ms {
        lighting.effect_period_ms = period_for_effect(args.effect, period);
    } else if args.effect == LightingEffect::Ripple {
        lighting.effect_period_ms = 0;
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
    Ok(lighting)
}

fn color_for(args: &LightingArgs) -> Result<Rgb> {
    let needs_color = matches!(
        args.effect,
        LightingEffect::Static
            | LightingEffect::Disabled
            | LightingEffect::Breathe
            | LightingEffect::Ripple
    );
    match args.color.as_deref() {
        Some(color) => Ok(color.trim_start_matches('#').parse()?),
        None if needs_color => bail!(
            "{:?} needs a colour (RRGGBB). cycle, wave, and onboard do not",
            args.effect
        ),
        None => Ok(Lighting::default().color),
    }
}

pub async fn run(args: LightingArgs) -> Result<()> {
    let lighting = prepare(&args)?;
    let method: LightingMethod = args.method.into();
    let (route, name) = select_device(args.device.as_deref(), LIGHTING_FEATURES).await?;
    if method != LightingMethod::Auto {
        let (r, g, b) = lighting.color.components();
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

    use super::{LightingArgs, LightingEffect, Method, prepare, run};

    fn args(color: &str) -> LightingArgs {
        LightingArgs {
            color: Some(color.to_string()),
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

    #[test]
    fn cycle_wave_and_onboard_do_not_need_a_colour() {
        for effect in [
            LightingEffect::Cycle,
            LightingEffect::Wave,
            LightingEffect::Onboard,
        ] {
            let mut args = args("ignored");
            args.color = None;
            args.effect = effect;
            let lighting = prepare(&args).expect("colour is optional");
            assert_eq!(lighting.effect, effect);
        }
    }

    #[test]
    fn static_breathe_ripple_and_disabled_need_a_colour() {
        for effect in [
            LightingEffect::Static,
            LightingEffect::Breathe,
            LightingEffect::Ripple,
            LightingEffect::Disabled,
        ] {
            let mut args = args("ff0000");
            args.color = None;
            args.effect = effect;
            let error = prepare(&args).expect_err("colour is required");
            assert!(error.to_string().contains("needs a colour"), "{error}");
        }
    }

    #[test]
    fn ripple_rejects_the_5000ms_default_and_omitting_it_asks_the_device() {
        let mut args = args("ff0000");
        args.effect = LightingEffect::Ripple;
        args.period_ms = Some(5000);
        let error = prepare(&args).expect_err("5000 ms is not a ripple period");
        assert!(error.to_string().contains("2..=200"), "{error}");

        args.period_ms = Some(50);
        let lighting = prepare(&args).expect("50 ms is in range");
        assert_eq!(lighting.effect_period_ms, 50);

        args.period_ms = None;
        let lighting = prepare(&args).expect("omitted period uses the device");
        assert_eq!(lighting.effect_period_ms, 0);
    }
}
