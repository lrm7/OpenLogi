//! The environment variables OpenLogi reads at runtime.
//!
//! Named here once because more than one place reads them — the agent, the
//! GUI, the overlay, the CLI, and the mock agent — and a knob spelled
//! differently in one of them is a knob that silently does nothing there.
//! Build-time knobs (`option_env!` in the updater) and the packaging overrides
//! `xtask` reads belong to the one place that reads them.

/// Forces the profile a process runs under, `dev` or `prod`; see
/// [`Profile`](crate::paths::Profile) for what that decides. Unset, the
/// profile is detected from the bundle the executable lives in.
pub const PROFILE: &str = "OPENLOGI_PROFILE";

/// The `tracing` filter every process installs, in `EnvFilter` directive
/// syntax (`hidpp=debug`, `openlogi_agent=debug,info`, …).
/// When this is unset, `RUST_LOG` is read instead. When both are set, this
/// one wins.
pub const LOG: &str = "OPENLOGI_LOG";

/// What every process logs when [`LOG`] and `RUST_LOG` are unset.
pub const LOG_DEFAULT: &str = "info";

/// When set to `1`, `true`, or `yes`, the agent does not write or enable
/// autostart (the systemd user unit and the XDG desktop entry on Linux, and
/// the other platforms' login items). A test run of a binary that is not the
/// installed agent also skips that write on its own; this variable skips it
/// even for the installed binary, and does not remove an entry already there.
pub const NO_AUTOSTART: &str = "OPENLOGI_NO_AUTOSTART";

/// Whether `value` asks the agent to leave autostart alone.
#[must_use]
pub fn no_autostart_set(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

/// Whether [`NO_AUTOSTART`] is set in the environment.
#[must_use]
pub fn no_autostart() -> bool {
    no_autostart_set(std::env::var(NO_AUTOSTART).ok().as_deref())
}

/// An asset mirror that overrides the configured source, for the GUI's asset
/// sync and the CLI's `assets sync`.
pub const ASSETS: &str = "OPENLOGI_ASSETS";

/// Pins the GUI's device renders to one depot regardless of what is attached
/// — a development convenience read in two places.
pub const FORCE_DEPOT: &str = "OPENLOGI_FORCE_DEPOT";

#[cfg(test)]
mod tests {
    use super::no_autostart_set;

    #[test]
    fn no_autostart_accepts_the_three_spellings() {
        assert!(no_autostart_set(Some("1")));
        assert!(no_autostart_set(Some("true")));
        assert!(no_autostart_set(Some(" YES ")));
        assert!(!no_autostart_set(Some("0")));
        assert!(!no_autostart_set(Some("")));
        assert!(!no_autostart_set(None));
    }
}
