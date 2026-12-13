//! `openlogi diag rgb-events` — claim `0x8071` for a few seconds and print
//! every unsolicited frame.
//!
//! The claim and the Static paint are volatile. The command puts the claim
//! it found back when the window ends, on Ctrl-C, and when a later step
//! fails. It does not write function 7, `set_nv_config`, or a non-volatile
//! effect.

use std::io::Write as _;
use std::pin::pin;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;
use openlogi_core::color::Rgb;
use openlogi_core::single_instance::{self, Role};
use openlogi_hid::write::{RgbClaimBytes, RgbEventProbe, RgbFrame};
use openlogi_ipc::client::ConnectError;

use super::select_device;

#[derive(Debug, Args)]
pub struct RgbEventsArgs {
    /// `manageSwControl` control byte (`01`, `0x03`).
    #[arg(long, value_name = "HEX", value_parser = parse_hex_byte)]
    pub control: u8,

    /// `manageSwControl` events byte (`06`, `0x04`).
    #[arg(long, value_name = "HEX", value_parser = parse_hex_byte)]
    pub events: u8,

    /// How long to print unsolicited `0x8071` frames, from 1 to 600 seconds.
    #[arg(long, value_parser = parse_seconds)]
    pub seconds: u64,

    /// Static color, `RRGGBB`. Omitted means red.
    #[arg(long, value_name = "RRGGBB", value_parser = parse_color)]
    pub color: Option<Rgb>,

    /// Run against the device whose name contains this string
    /// (case-insensitive) instead of auto-selecting.
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,
}

pub async fn run(args: RgbEventsArgs) -> Result<()> {
    let _agent_lock = single_instance::acquire(Role::Agent).context(
        "could not take the agent's instance lock; quit the OpenLogi agent, then run this again",
    )?;
    if !matches!(
        crate::agent::connect().await,
        Err(ConnectError::Endpoint(_))
    ) {
        bail!("the OpenLogi agent is running; quit it, then run this again");
    }
    let color = args.color.unwrap_or(Rgb::new(0xff, 0x00, 0x00));
    let (route, name) = select_device(args.device.as_deref(), &[0x8071]).await?;
    println!("device: {name} ({route})");
    let mut probe = openlogi_hid::watch_rgb_events(
        &route,
        RgbClaimBytes {
            control: args.control,
            events: args.events,
        },
        color,
    )
    .await
    .context("claim 0x8071 and paint a volatile static")?;
    print_snapshot(&probe, args.control, args.events, color);
    let snapshot = probe.snapshot;
    let listened = listen(&mut probe, args.seconds).await;
    let mode = probe.finish().await.context("restore sw control")?;
    listened?;
    println!(
        "restored control {:02x} events {:02x}",
        snapshot.control, snapshot.events
    );
    println!("power mode: {} ({:#04x})", mode.name, mode.raw);
    Ok(())
}

fn print_snapshot(probe: &RgbEventProbe, control: u8, events: u8, color: Rgb) {
    let (r, g, b) = color.components();
    println!(
        "snapshot: control {snapshot_control:02x} events {snapshot_events:02x}  idle {idle}s  sleep {sleep}s  flags {flags:#06x}",
        snapshot_control = probe.snapshot.control,
        snapshot_events = probe.snapshot.events,
        idle = probe.idle_s,
        sleep = probe.sleep_s,
        flags = probe.flags,
    );
    println!(
        "claim: control {control:02x} events {events:02x}  painted {painted}  color {r:02x}{g:02x}{b:02x}",
        painted = probe.painted,
    );
    let _ = std::io::stdout().flush();
}

async fn listen(probe: &mut RgbEventProbe, seconds: u64) -> Result<()> {
    println!("listening {seconds}s");
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut ctrl_c = pin!(tokio::signal::ctrl_c());
    loop {
        tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result.context("ctrl-c")?;
                println!("interrupted");
                break;
            }
            frame = probe.recv() => {
                let Some(frame) = frame else {
                    println!("channel closed");
                    break;
                };
                println!("{} {}", utc_now(), format_frame(&frame));
            }
            () = tokio::time::sleep_until(deadline) => break,
        }
    }
    Ok(())
}

/// One unsolicited frame: function, software id, first payload byte, payload.
fn format_frame(frame: &RgbFrame) -> String {
    let payload = frame
        .payload
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "fn={} sw={} sub={:02x} payload={payload}",
        frame.function, frame.software_id, frame.sub_id
    )
}

fn utc_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    utc_stamp(now.as_secs(), now.subsec_millis())
}

fn utc_stamp(unix_secs: u64, millis: u32) -> String {
    let days = (unix_secs / 86_400).cast_signed();
    let tod = unix_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let second = tod % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to a civil date.
fn civil_from_days(days: i64) -> (i64, u64, u64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

fn parse_hex_byte(text: &str) -> Result<u8, String> {
    let digits = text
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if digits.is_empty() || digits.len() > 2 {
        return Err(format!("`{text}` is not one hex byte"));
    }
    u8::from_str_radix(digits, 16).map_err(|error| format!("`{text}`: {error}"))
}

fn parse_seconds(text: &str) -> Result<u64, String> {
    let seconds: u64 = text
        .parse()
        .map_err(|_| format!("`{text}` is not a number of seconds"))?;
    if (1..=600).contains(&seconds) {
        Ok(seconds)
    } else {
        Err(format!("`{text}` is outside 1..=600 seconds"))
    }
}

fn parse_color(text: &str) -> Result<Rgb, String> {
    text.trim()
        .trim_start_matches('#')
        .parse::<Rgb>()
        .map_err(|error| format!("`{text}`: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_bytes_accept_the_claim_matrix() {
        assert_eq!(parse_hex_byte("01").unwrap(), 0x01);
        assert_eq!(parse_hex_byte("0x03").unwrap(), 0x03);
        assert_eq!(parse_hex_byte("06").unwrap(), 0x06);
        assert_eq!(parse_hex_byte("4").unwrap(), 0x04);
        assert_eq!(parse_hex_byte("0X81").unwrap(), 0x81);
        parse_hex_byte("").unwrap_err();
        parse_hex_byte("gg").unwrap_err();
        parse_hex_byte("100").unwrap_err();
    }

    #[test]
    fn a_color_is_six_hex_digits() {
        assert_eq!(
            parse_color("ff0000").unwrap().components(),
            (0xff, 0x00, 0x00)
        );
        assert_eq!(
            parse_color("#62A0EA").unwrap().components(),
            (0x62, 0xa0, 0xea)
        );
        parse_color("fff").unwrap_err();
        parse_color("").unwrap_err();
    }

    #[test]
    fn seconds_stay_inside_the_observation_window() {
        assert_eq!(parse_seconds("90").unwrap(), 90);
        parse_seconds("0").unwrap_err();
        parse_seconds("601").unwrap_err();
    }

    #[test]
    fn a_stamp_is_utc() {
        assert_eq!(utc_stamp(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc_stamp(1_700_000_000, 5), "2023-11-14T22:13:20.005Z");
    }

    #[test]
    fn a_frame_line_shows_function_sub_id_and_payload() {
        let line = format_frame(&RgbFrame {
            function: 1,
            software_id: 0,
            sub_id: 0x00,
            payload: vec![0x00, 0x11],
        });
        assert_eq!(line, "fn=1 sw=0 sub=00 payload=00 11");
        let sync = format_frame(&RgbFrame {
            function: 0,
            software_id: 0,
            sub_id: 0xff,
            payload: vec![0xff],
        });
        assert_eq!(sync, "fn=0 sw=0 sub=ff payload=ff");
    }
}
