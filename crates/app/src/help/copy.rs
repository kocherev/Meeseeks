use crate::session::Notice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Help {
    pub title: &'static str,
    pub detail: &'static str,
}

impl Help {
    pub const INVALID_INVITATION: Self = Self::new(
        "That doesn’t look like an invite",
        "Paste the invitation text or open its file.",
    );
    pub const FILE_LIMIT: Self = Self::new(
        "A little too much text",
        "Keep the file and your message under 48 KiB in total.",
    );
    pub const IMAGE: Self = Self::new(
        "Can’t preview that image",
        "Remove it and choose another PNG or JPEG.",
    );

    pub const fn new(title: &'static str, detail: &'static str) -> Self {
        Self { title, detail }
    }
}

impl From<Notice> for Help {
    fn from(reason: Notice) -> Self {
        match reason {
            Notice::CannotOpen => Self::new(
                "Can’t open your chats",
                "Close other copies of Meeseeks, check free space and reopen the app.",
            ),
            Notice::PairingUnconfirmed => Self::new(
                "Still waiting to pair",
                "Reconnect, then open the invitation again.",
            ),
            Notice::InvitationRejected => Self::new(
                "That invite didn’t work",
                "Check your connection or open a fresh invitation. Each one works once for five minutes.",
            ),
            Notice::AccessRemoved { recovered: true } => Self::new(
                "Access removed",
                "Your unsent work is in a private recovery folder on this device. Use a new invitation to pair again.",
            ),
            Notice::AccessRemoved { recovered: false } => Self::new(
                "Access removed",
                "Open a new invitation to pair this device again.",
            ),
            Notice::LogoutFailed => Self::new(
                "Still signed in",
                "Reconnect and sync unsent messages and reactions before signing out.",
            ),
            Notice::AgentUnavailable => Self::new(
                "Agent unavailable",
                "Choose another agent or reconnect to a server that supports this one.",
            ),
            Notice::SendFailed => Self::new(
                "Message wasn’t saved",
                "Check the message size and free space on this device before trying again.",
            ),
            Notice::DraftSaveFailed => Self::new(
                "Still can’t save",
                "Copy your text before closing the app. Check free space and try again.",
            ),
            Notice::ReplyPending => {
                Self::new("Almost there", "Wait for the full reply before reacting.")
            }
            Notice::ReactionFailed => Self::new(
                "Reaction wasn’t saved",
                "Check storage on this device and try again.",
            ),
            Notice::ReactionLocal => Self::new(
                "Reaction saved here",
                "Update the server to sync reactions across devices.",
            ),
            Notice::StopUnconfirmed => Self::new(
                "Stop not confirmed",
                "The task may still be running. Check its status before trying again.",
            ),
            Notice::PushPending { enabled: true } => Self::new(
                "Waiting for alerts",
                "We’ll try to register this device again. You can keep chatting.",
            ),
            Notice::PushPending { enabled: false } => Self::new(
                "Turning alerts off",
                "Alerts may still arrive until the server confirms. We’ll keep trying.",
            ),
        }
    }
}
