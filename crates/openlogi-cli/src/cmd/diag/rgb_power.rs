//! `openlogi diag rgb-power` — read or set the live 0x8071 idle and sleep
//! timeouts. The flags the keyboard reports are written back unchanged.
//! `set_nv_config` is not called, and power-mode control stays with the firmware.

use anyhow::{Context, Result};
use clap::Args;

use super::select_device;

#[derive(Debug, Args)]
pub struct RgbPowerArgs {
    /// Seconds from the last activity until power-save. 65535 means never.
    #[arg(long)]
    pub idle_s: Option<u16>,

    /// Seconds in power-save until the lights go off. 65535 means never.
    #[arg(long)]
    pub sleep_s: Option<u16>,

    /// Run against the device whose name contains this string
    /// (case-insensitive) instead of auto-selecting.
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,
}

pub async fn run(args: RgbPowerArgs) -> Result<()> {
    let (route, name) = select_device(args.device.as_deref(), &[0x8071]).await?;
    println!("device: {name} ({route})");
    let before = openlogi_hid::get_rgb_power_timeouts(&route)
        .await
        .context("read power timeouts")?;
    print_timeouts("current", &before);
    if args.idle_s.is_none() && args.sleep_s.is_none() {
        return Ok(());
    }
    let after = openlogi_hid::set_rgb_power_timeouts(&route, args.idle_s, args.sleep_s)
        .await
        .context("set power timeouts")?;
    print_timeouts("confirmed", &after);
    Ok(())
}

fn print_timeouts(label: &str, timeouts: &openlogi_hid::write::RgbPowerTimeouts) {
    println!(
        "  {label}: idle {}s  sleep {}s  flags {:#06x}  mode {}",
        timeouts.idle_s,
        timeouts.sleep_s,
        timeouts.flags,
        timeouts.mode.unwrap_or("unread")
    );
}
