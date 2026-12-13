//! `openlogi diag brightness` — read or set HID++ 0x8040 brightness.
//!
//! This is the keyboard's brightness, not the host colour scale. Nothing is
//! written to config.toml. Function 2 has no volatile flag. When the device
//! does not mark brightness transient, `--set` is refused so the stored
//! value stays as it is.

use anyhow::{Context, Result};
use clap::Args;

use super::select_device;

#[derive(Debug, Args)]
pub struct BrightnessArgs {
    /// Brightness to write, inside the range the keyboard reports.
    #[arg(long)]
    pub set: Option<u16>,

    /// Run against the device whose name contains this string
    /// (case-insensitive) instead of auto-selecting.
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,
}

pub async fn run(args: BrightnessArgs) -> Result<()> {
    let (route, name) = select_device(args.device.as_deref(), &[0x8040]).await?;
    println!("device: {name} ({route})");
    let before = openlogi_hid::get_hardware_brightness(&route)
        .await
        .context("read brightness")?;
    println!(
        "  range {}..={} step {}  current {}  transient {}",
        before.min, before.max, before.steps, before.current, before.transient
    );
    let Some(value) = args.set else {
        return Ok(());
    };
    if !before.transient {
        anyhow::bail!(
            "refusing --set {value}: 0x8040 brightness is not transient on {name}, so function 2 would change the stored value. There is no volatile brightness write. The current value ({}) was left as read",
            before.current
        );
    }
    let after = openlogi_hid::set_hardware_brightness(&route, value)
        .await
        .context("set brightness")?;
    println!("  confirmed: {}", after.current);
    Ok(())
}
