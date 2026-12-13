//! The `tracing` setup every OpenLogi process shares.
//!
//! Which variable holds the filter and what a process logs without it are one
//! decision ([`crate::env::LOG`], [`crate::env::LOG_DEFAULT`]); so is turning
//! the two into a filter. A process that spells that step itself can fall back
//! to something else, or to nothing, and nobody would notice until a bug report
//! arrives without logs. Behind the `logging` feature so the portable core
//! stays free of `tracing-subscriber`.

use tracing_subscriber::EnvFilter;

/// The filter every process installs.
///
/// [`crate::env::LOG`] wins when it is set. Otherwise `RUST_LOG` is used, so
/// `RUST_LOG=debug` shows debug events, including HID++ report bytes. An
/// unset pair, or a value that does not parse, is [`crate::env::LOG_DEFAULT`].
#[must_use]
pub fn env_filter() -> EnvFilter {
    let openlogi = std::env::var(crate::env::LOG).ok();
    let rust_log = std::env::var("RUST_LOG").ok();
    env_filter_from(openlogi.as_deref(), rust_log.as_deref())
}

/// [`env_filter`] without reading the process environment.
#[must_use]
pub fn env_filter_from(openlogi_log: Option<&str>, rust_log: Option<&str>) -> EnvFilter {
    let chosen = openlogi_log
        .filter(|value| !value.is_empty())
        .or_else(|| rust_log.filter(|value| !value.is_empty()));
    match chosen {
        Some(value) => {
            EnvFilter::try_new(value).unwrap_or_else(|_| EnvFilter::new(crate::env::LOG_DEFAULT))
        }
        None => EnvFilter::new(crate::env::LOG_DEFAULT),
    }
}

/// Log to stderr through [`env_filter`] — the whole setup for a process that,
/// unlike the agent, keeps no log file of its own.
///
/// # Panics
///
/// If a global `tracing` subscriber is already installed; call it once, first
/// thing in `main`.
pub fn init_stderr() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(env_filter())
        .init();
}

#[cfg(test)]
mod tests {
    use super::env_filter_from;

    #[test]
    fn openlogi_log_wins_and_rust_log_is_the_fallback() {
        assert_eq!(
            env_filter_from(Some("debug"), Some("warn")).to_string(),
            "debug"
        );
        assert_eq!(env_filter_from(None, Some("debug")).to_string(), "debug");
        assert_eq!(
            env_filter_from(Some(""), Some("debug")).to_string(),
            "debug"
        );
        assert_eq!(env_filter_from(None, None).to_string(), "info");
        assert_eq!(env_filter_from(Some("="), None).to_string(), "info");
    }
}
