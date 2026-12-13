mod copy;
pub use copy::Help;

use crate::{
    character::avatar,
    chat::{Chat, Page, owner_prompt},
    session::{Command, Message, Notice},
    view::Layout,
};
use meeseeks_device::{batch, recall, reminder};
use meeseeks_studio::Mode;
use rune::{El, Icon, TextEdit, TextStyle, Tx, col, el, icon, row, text};
#[cfg(not(target_os = "ios"))]
use soft_glass::icons;

const INVITE: Icon = Icon::svg(
    "invite-envelope",
    r#"<svg viewBox="0 0 24 24"><g stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round" fill="none"><rect x="2.5" y="5" width="19" height="14" rx="3.7"/><path d="m3.5 7 7 5.2q1.5 1 3 0L20.5 7"/></g></svg>"#,
);

fn bad_image(s: &Chat) -> bool {
    s.attachment
        .as_ref()
        .is_some_and(|(_, image)| image.error().is_some())
}

pub fn visible(s: &Chat) -> bool {
    s.latest.draft_unsaved
        || s.error.is_some()
        || s.latest.notice.is_some()
        || bad_image(s)
        || (s.latest.paired && (!s.latest.connected || !s.available(s.latest.agent)))
}

pub fn notice(s: &Chat, l: Layout) -> Option<El> {
    if !visible(s) {
        return None;
    }
    let compact = l.compact && s.latest.paired && matches!(s.page, Page::Chat | Page::Roster);
    let logout_failed = s.page == Page::SignOut && s.latest.notice == Some(Notice::LogoutFailed);
    if s.latest.draft_unsaved && !logout_failed {
        let help = if s.draft.text.is_empty() {
            Help::new(
                "Can’t clear the draft",
                "Free up space, then save again. Your earlier draft may return.",
            )
        } else if s.latest.notice == Some(Notice::DraftSaveFailed) {
            Notice::DraftSaveFailed.into()
        } else {
            Help::new(
                if s.latest.send_failed {
                    "Message wasn’t sent"
                } else {
                    "Draft isn’t saved"
                },
                "Copy your text before closing the app. Check free space and try again.",
            )
        };
        return Some(card(s, l, help, "notice", Some(save(l)), compact));
    }
    let archived = matches!(s.latest.notice, None | Some(Notice::AgentUnavailable))
        && s.profile(s.latest.agent).is_some_and(|p| p.archived);
    let archive_notice = Help::new(
        "Agent archived",
        "Drafts and unsent messages stay on this device until the agent is restored.",
    );
    let problem = s
        .error
        .or(archived.then_some(archive_notice))
        .or_else(|| s.latest.notice.map(Help::from))
        .or_else(|| bad_image(s).then_some(Help::IMAGE))
        .or_else(|| (!s.available(s.latest.agent)).then(|| Notice::AgentUnavailable.into()));
    let reconnect = problem.is_none();
    let help = problem.unwrap_or_else(|| {
        if s.latest.jobs.iter().any(|j| j.status == "local") {
            Help::new(
                "Offline · saved here",
                "We’ll send your messages when the app reconnects.",
            )
        } else {
            Help::new("Reconnecting…", "Keep typing. We’ll keep trying.")
        }
    });
    let action = if s.error.is_some() || s.latest.notice.is_some() {
        (!matches!(s.latest.notice, Some(Notice::CannotOpen))).then(|| dismiss(l))
    } else if reconnect {
        Some(retry(l))
    } else {
        None
    };
    Some(card(s, l, help, "notice", action, compact))
}

fn dismiss_error(s: &mut Chat, _: &mut Tx) {
    if s.error.take().is_none() {
        s.latest.notice = None;
    }
}

fn reconnect(s: &mut Chat, _: &mut Tx) {
    s.dispatch(Command::Retry);
}

fn save_draft(s: &mut Chat, _: &mut Tx) {
    if s.latest.draft_unsaved && s.pending.is_none() && !s.draft.is_composing() {
        #[cfg(target_os = "ios")]
        if !crate::ios::draft_matches(&s.draft.text) && s.page == Page::Chat {
            return;
        }
        s.dispatch(Command::SaveDraft(s.draft.text.clone()));
    }
}

fn save(l: Layout) -> El {
    #[cfg(target_os = "ios")]
    {
        let _ = l;
        crate::ios::button(
            "save-draft",
            "Save draft",
            "square.and.arrow.down",
            true,
            save_draft,
        )
        .size(44., 44.)
    }
    #[cfg(not(target_os = "ios"))]
    pill(l, "save-draft", "Save", "Save draft").on_press_tx(save_draft)
}

fn dismiss(l: Layout) -> El {
    #[cfg(target_os = "ios")]
    {
        let _ = l;
        crate::ios::button("dismiss", "Dismiss", "xmark", true, dismiss_error).size(44., 44.)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let side = if l.phone { 44. } else { 34. };
        el().key("dismiss")
            .role("button")
            .label("Dismiss")
            .size(side, side)
            .radius(side / 2.)
            .center()
            .focusable(true)
            .focus_ring(2., -1., l.t.ring)
            .hover_fill(l.t.fill_hover)
            .press_fill(l.t.fill_press)
            .on_press_tx(dismiss_error)
            .child(icon(&icons::X, 15.).color(l.t.ink_soft))
    }
}

fn retry(l: Layout) -> El {
    #[cfg(target_os = "ios")]
    {
        let _ = l;
        crate::ios::button("retry", "Reconnect", "arrow.clockwise", true, reconnect).size(44., 44.)
    }
    #[cfg(not(target_os = "ios"))]
    pill(l, "retry", "Retry", "Retry connection").on_press_tx(reconnect)
}

pub(crate) fn pill(l: Layout, key: &str, title: &str, label: &str) -> El {
    let side = if l.phone { 44. } else { 32. };
    el().key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .focus_ring(2., 1., l.t.ring)
        .px(13.)
        .h(side)
        .min_w(44.)
        .center()
        .radius(side / 2.)
        .fill(l.t.ink.alpha(if l.t.is_dark() { 0.12 } else { 0.075 }))
        .hover_fill(l.t.fill_hover)
        .press_fill(l.t.fill_press)
        .child(
            text(title)
                .font(TextStyle {
                    weight: 600.,
                    ..l.label
                })
                .color(l.t.ink)
                .max_w(l.width.min(350.) - 26.)
                .truncate()
                .a11y_hidden(),
        )
}

fn card(s: &Chat, l: Layout, help: Help, key: &str, action: Option<El>, compact: bool) -> El {
    let t = l.t;
    let mut info = col()
        .w(0.)
        .grow(1.)
        .min_w(0.)
        .gap(2.)
        .role("status")
        .label(format!(
            "{}. {}",
            help.title.trim_end_matches('…'),
            help.detail
        ))
        .child(
            text(help.title)
                .font(TextStyle {
                    weight: 600.,
                    ..l.label
                })
                .color(t.ink)
                .wrap()
                .a11y_hidden(),
        );
    if !compact {
        info = info.child(
            text(help.detail)
                .font(l.label)
                .color(t.ink_soft)
                .wrap_anywhere()
                .a11y_hidden(),
        );
    }
    let mut panel = row()
        .key(key)
        .w_full()
        .center_y()
        .gap(if compact { 6. } else { 10. })
        .pl(if compact { 12. } else { 11. })
        .pr(if action.is_some() { 7. } else { 14. })
        .py(if compact { 3. } else { 10. })
        .radius(if compact { 20. } else { 19. });
    if !compact {
        let mark = if s.latest.paired {
            let still = soft_glass::Theme {
                reduced_motion: true,
                ..t
            };
            avatar(
                s.appearance(),
                s.images.as_ref(),
                Mode::Concern,
                &format!("face-{key}"),
                40.,
                still,
            )
        } else {
            el().size(34., 34.)
                .radius(17.)
                .center()
                .fill(t.ink.alpha(0.065))
                .child(icon(&INVITE, 20.).color(t.ink))
                .a11y_hidden()
        };
        panel = panel.child(mark.shrink_by(0.));
    }
    panel = panel.child(info).children(action.map(|a| a.shrink_by(0.)));
    if key == "notice" {
        l.glass(panel)
    } else {
        panel
            .fill(if l.opaque {
                t.surface_raised
            } else {
                t.ink.alpha(if t.is_dark() { 0.055 } else { 0.027 })
            })
            .border(1., t.line)
    }
}

pub fn can_edit(s: &Chat) -> bool {
    s.page == Page::Chat
        && s.available(s.latest.agent)
        && s.pending.is_none()
        && s.draft.text.is_empty()
        && s.attachment.is_none()
        && !s.draft.is_composing()
        && !s.blocked()
}

pub fn stopped(job: &Message) -> bool {
    job.status == "failed"
        && matches!(
            job.output.as_str(),
            "Stopped by you." | "Stopped before sending."
        )
}

fn editable(job: &Message) -> bool {
    job.status == "failed"
        && !job.request.starts_with(batch::SALES_REQUEST)
        && !batch::retired(&job.prompt)
        && !job.has_image
        && owner_prompt(job).is_some_and(|prompt| !prompt.is_empty())
        && !stopped(job)
}

pub fn recovery(s: &Chat, l: Layout, job: &Message) -> El {
    let help = match (job.status.as_str(), job.output.as_str()) {
        ("local", _) if batch::retired(&job.prompt) => Help::new(
            "Request saved on this device",
            "The lead demo has ended. Update the server to keep this request in your chat.",
        ),
        _ if job.request.starts_with(batch::SALES_REQUEST) => Help::new(
            "Review stopped",
            "The lead demo has ended. Check Chad’s chat for the original request.",
        ),
        _ if batch::retired(&job.prompt) => Help::new(
            "Request saved in chat",
            "The lead demo has ended. You can still copy your original message.",
        ),
        ("failed", reminder::LEGACY) => Help::new("Update needed", reminder::LEGACY),
        ("failed", reminder::INVALID) => Help::new("Check the reminder", reminder::INVALID),
        ("failed", reminder::PAST) => Help::new(
            "That time has passed",
            "Set a new reminder for a future time.",
        ),
        ("failed", reminder::MISSING) => Help::new("Reminder not found", reminder::MISSING),
        ("failed", reminder::LIMIT) => Help::new("Reminder limit reached", reminder::LIMIT),
        ("local", _) if reminder::body(&job.prompt).is_some() => Help::new(
            "Reminder request saved here",
            "Update the server to use reminders. We’ll send your request when it reconnects.",
        ),
        ("failed", recall::INVALID) => Help::new(
            "One question at a time",
            "Use /recall with one line of up to 512 bytes. Leave out files and images.",
        ),
        ("failed", recall::EMPTY) => Help::new(
            "No matching note",
            "Try the topic by name, like /recall target market.",
        ),
        ("failed", recall::UNAVAILABLE) => Help::new(
            "Local notes are still here",
            "I couldn’t reach the search index. Try the exact topic or check Hindsight.",
        ),
        ("local", _) if recall::question(&job.prompt).is_some() => Help::new(
            "Question saved here",
            "Update the server to search your notes. We’ll keep your question safe.",
        ),
        ("attention", _) => Help::new(
            "The reply was interrupted",
            "Check the result before sending again. The work may have finished.",
        ),
        (_, reason)
            if reason.starts_with("Could not open Codex.") && reason.contains("meeseeks login") =>
        {
            Help::new(
                "Sign-in needed",
                "Sign in to Codex on the server, then try again.",
            )
        }
        (_, reason) if reason.starts_with("Could not open Codex.") => Help::new(
            "Couldn’t start the chat",
            "Check Codex on the server before trying again.",
        ),
        _ if job.has_image => Help::new(
            "No reply this time",
            "Check the chat first. Attach the image again if you resend.",
        ),
        _ => Help::new(
            "No reply this time",
            "Review your message before trying again.",
        ),
    };
    let edit = (editable(job) && can_edit(s)).then(|| {
        let origin = s.routes.generation;
        let key = job.request.clone();
        pill(l, &format!("edit-{key}"), "Edit", "Edit message as a draft").on_press_tx(
            move |s: &mut Chat, tx| {
                #[cfg(target_os = "ios")]
                if !crate::ios::draft_matches("") {
                    return;
                }
                if s.current(origin)
                    && can_edit(s)
                    && let Some(job) = s.latest.jobs.iter().find(|j| j.request == key)
                    && editable(job)
                {
                    s.draft = TextEdit::new(&job.prompt);
                    s.changed(tx);
                    s.focus_draft(tx);
                }
            },
        )
    });
    let width = l.width.min(500.);
    col().w(width).self_start().child(card(
        s,
        l,
        help,
        &format!("recovery-{}", job.request),
        edit,
        false,
    ))
}
