//! `0x8071` user-activity notifications, used to repaint a volatile effect
//! after the keyboard wakes.
//!
//! The listener does not take power-mode control. Firmware still applies the
//! idle and sleep timeouts and emits these events when the host asked for
//! them on the cluster claim. Effect-sync, cluster-changed, and the
//! non-volatile sync are not a wake: a cluster-changed event is what our own
//! write produces.

use hidpp::protocol::v20;
use tokio::sync::mpsc;

use crate::SharedChannel;

/// One user-activity notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbActivity {
    /// The no-activity timeout was reached. The keyboard is idle.
    Timeout,
    /// The user did something after that timeout.
    Resumed,
}

/// Whether the keyboard is idle, as far as the notifications we have seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbWakePhase {
    /// A volatile effect was just applied, or the user has come back.
    Awake,
    /// A no-activity timeout arrived since the last resume.
    Idle,
}

/// `true` when `activity` is the user coming back from [`RgbWakePhase::Idle`].
/// Anything else, including a resume that never followed a timeout, does not
/// ask for a repaint.
#[must_use]
pub fn note_rgb_activity(phase: &mut RgbWakePhase, activity: RgbActivity) -> bool {
    match activity {
        RgbActivity::Timeout => {
            *phase = RgbWakePhase::Idle;
            false
        }
        RgbActivity::Resumed => {
            let idle = *phase == RgbWakePhase::Idle;
            *phase = RgbWakePhase::Awake;
            idle
        }
    }
}

/// Subscription to user-activity notifications on one open channel.
///
/// Dropping it removes the listener. It does not keep the channel open.
pub struct RgbActivityWatch {
    _listener: hidpp::channel::MessageListenerGuard,
    events: mpsc::UnboundedReceiver<RgbActivity>,
}

impl RgbActivityWatch {
    /// Listen for user-activity notifications of `0x8071` at `feature_index`.
    #[must_use]
    pub fn attach(shared: &SharedChannel, feature_index: u8) -> Self {
        let (sender, events) = mpsc::unbounded_channel();
        let device_index = shared.device_index();
        let listener = shared
            .channel()
            .add_msg_listener_guarded(move |message, matched| {
                if let Some(activity) =
                    activity_notification(message, matched, device_index, feature_index)
                {
                    let _ = sender.send(activity);
                }
            });
        Self {
            _listener: listener,
            events,
        }
    }

    /// The next notification, or `None` once the channel is gone.
    pub async fn recv(&mut self) -> Option<RgbActivity> {
        self.events.recv().await
    }
}

fn activity_notification(
    message: hidpp::channel::HidppMessage,
    matched: bool,
    device_index: u8,
    feature_index: u8,
) -> Option<RgbActivity> {
    if matched {
        return None;
    }
    let message = v20::Message::from(message);
    let header = message.header();
    if header.device_index != device_index
        || header.feature_index != feature_index
        || header.software_id.to_lo() != 0
        || header.function_id.to_lo() != 1
    {
        return None;
    }
    match message.extend_payload()[0] {
        0 => Some(RgbActivity::Timeout),
        1 => Some(RgbActivity::Resumed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{RgbActivity, RgbWakePhase, note_rgb_activity};

    #[test]
    fn a_resume_repaints_only_after_the_idle_timeout() {
        let mut phase = RgbWakePhase::Awake;
        assert!(!note_rgb_activity(&mut phase, RgbActivity::Resumed));
        assert_eq!(phase, RgbWakePhase::Awake);
        assert!(!note_rgb_activity(&mut phase, RgbActivity::Timeout));
        assert_eq!(phase, RgbWakePhase::Idle);
        assert!(note_rgb_activity(&mut phase, RgbActivity::Resumed));
        assert_eq!(phase, RgbWakePhase::Awake);
        assert!(!note_rgb_activity(&mut phase, RgbActivity::Resumed));
    }
}
