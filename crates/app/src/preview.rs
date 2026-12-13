//! Local fixtures only. A named scene never opens the profile or starts a client.
use super::*;
use meeseeks_device::{Activity, Agent, reminder};
use session::{Message, Snapshot};
type Scene = (&'static str, fn(&mut Chat));

fn reminder_scene(delivered: bool) -> Snapshot {
    let mut state = conversation(Agent::Chad);
    state.commands.reminder = true;
    state.jobs.truncate(if delivered { 2 } else { 1 });
    let command = &mut state.jobs[0];
    command.request = "preview-reminder".into();
    command.prompt = "/remind in 10m Check the kettle".into();
    command.output = "Reminder 1 set · 2026-12-12 19:40:00 UTC".into();
    if let Some(due) = state.jobs.get_mut(1) {
        due.request = format!("{}1:1797104400000", reminder::DELIVERY);
        due.prompt = "Reminder 1".into();
        due.output = "Reminder · Check the kettle".into();
    }
    state
}

fn batch_preview(s: &mut Chat, status: &str, output: &str) {
    let mut state = conversation(Agent::Chad);
    state.jobs.truncate(1);
    let job = &mut state.jobs[0];
    job.prompt = if status == "failed" {
        "/qualify"
    } else {
        "/qualify demo"
    }
    .into();
    job.status = status.into();
    job.output = output.into();
    s.apply(state);
}

pub fn init() -> Chat {
    let mut state = Chat::default();
    // Rune handles scene flags on macOS. UIKit launches the app directly.
    let scene = std::env::args().skip_while(|a| a != "--scene").nth(1);
    if let Some(name) = scene {
        if cfg!(target_os = "ios")
            && let Some((_, populate)) = SCENES.iter().find(|s| s.0 == name)
        {
            populate(&mut state);
        }
    } else {
        chat(&mut state);
    }
    state
}

pub const SCENES: &[Scene] = &[
    ("pair", |s| s.apply(Snapshot::default())),
    ("empty", |s| {
        s.apply(Snapshot {
            paired: true,
            connected: true,
            ..Snapshot::default()
        })
    }),
    ("chat", chat),
    ("arrival", |s| {
        chat(s);
        let last = s.latest.jobs.last_mut().unwrap();
        last.request = "preview-arrival".into();
        last.status = "running".into();
        last.output.clear();
    }),
    ("roster", |s| {
        chat(s);
        s.page = Page::Roster;
    }),
    ("reactions", |s| {
        chat(s);
        s.latest.jobs[1].reactions.chad = Some(session::Reaction::Up);
        s.latest.jobs[2].reactions.user = Some(session::Reaction::Heart);
    }),
    ("listening", |s| {
        chat(s);
        s.draft = TextEdit::new("Can you check this?");
    }),
    ("busy", |s| active_turn(s, Activity::Thinking)),
    ("viewing", |s| active_turn(s, Activity::Viewing)),
    ("doing", |s| active_turn(s, Activity::Doing)),
    ("replying", |s| active_turn(s, Activity::Replying)),
    ("offline", |s| {
        chat(s);
        s.latest.connected = false;
        s.draft = TextEdit::new("Keep the full list too.");
    }),
    ("saved-offline", |s| {
        chat(s);
        s.latest.connected = false;
        let last = s.latest.jobs.last_mut().unwrap();
        last.id = None;
        last.status = "local".into();
        last.output.clear();
    }),
    ("invite-error", |s| {
        s.apply(Snapshot::default());
        s.invite = TextEdit::new("invalid").secure();
        s.pair();
    }),
    ("draft-error", |s| {
        chat(s);
        s.draft = TextEdit::new("Keep the full list too.");
        s.latest.draft_unsaved = true;
    }),
    ("locked-drafts", |s| {
        chat(s);
        s.draft = TextEdit::new("A local note");
        s.apply(Snapshot {
            notice: Some(session::Notice::CannotOpen),
            ..Snapshot::default()
        });
    }),
    ("locked", |s| {
        s.apply(Snapshot {
            notice: Some(session::Notice::CannotOpen),
            ..Snapshot::default()
        });
    }),
    ("reminder-due", |s| s.apply(reminder_scene(true))),
    ("reminder-arrival", |s| s.apply(reminder_scene(false))),
    ("reminder-past", |s| {
        let mut state = conversation(Agent::Chad);
        state.commands.reminder = true;
        state.jobs.truncate(1);
        let job = &mut state.jobs[0];
        job.prompt = "/remind at 2026-12-11T10:00-05:00 Check the kettle".into();
        job.status = "failed".into();
        job.output = reminder::PAST.into();
        s.apply(state);
    }),
    ("lead-update", |s| batch_preview(s, "local", "")),
    ("note-empty", |s| {
        batch_preview(s, "failed", meeseeks_device::recall::EMPTY);
        s.latest.jobs[0].prompt = "/recall onboarding".into();
    }),
    ("note-offline", |s| {
        batch_preview(s, "failed", meeseeks_device::recall::UNAVAILABLE);
        s.latest.jobs[0].prompt = "/recall onboarding".into();
    }),
    ("lead-check", |s| batch_preview(s, "queued", "")),
    ("lead-problem", |s| {
        batch_preview(s, "failed", meeseeks_device::batch::RETIRED)
    }),
    ("lead-review", |s| {
        batch_preview(s, "attention", meeseeks_device::batch::RETIRED)
    }),
    ("lead-results", |s| {
        batch_preview(
            s,
            "complete",
            "4 leads · 1 qualified · 1 rejected · 1 duplicate · 1 needs review\n\nLead a · Bay Dental · “Located in Tampa, Florida.”\n\nNo outreach sent.",
        )
    }),
    ("interrupted", |s| {
        chat(s);
        let job = s.latest.jobs.last_mut().unwrap();
        job.status = "attention".into();
        job.output = "Work interrupted. Check the original conversation before retrying.".into();
    }),
    ("no-reply", |s| {
        s.apply(conversation(Agent::Sales));
        let job = s.latest.jobs.last_mut().unwrap();
        job.status = "failed".into();
        job.output = "Codex stopped the turn. No automatic retry.".into();
    }),
    ("file-error", |s| {
        chat(s);
        s.draft = TextEdit::new("Keep the full list too.");
        s.error = Some(Help::FILE_LIMIT);
    }),
    ("landscape", |s| {
        chat(s);
        s.latest.connected = false;
        s.draft = TextEdit::new("First line\nSecond line\nThird line");
        let cache = ImageCache::new(std::sync::Arc::new(|| {}));
        let image = cache.load_scaled(&include_bytes!("../apple/Icon.png")[..], 48., 2.);
        image.wait().unwrap();
        s.attachment = Some((crate::chat::ImageSource::File("Chad.png".into()), image));
    }),
    ("settings", |s| {
        chat(s);
        s.page = Page::Settings;
    }),
    ("search", |s| {
        chat(s);
        s.page = Page::Search;
    }),
    ("sign-out", |s| {
        chat(s);
        s.page = Page::SignOut;
    }),
    ("glass", |s| {
        chat(s);
        s.page = Page::Settings;
        s.change_material(2);
    }),
    ("flat", |s| {
        chat(s);
        s.page = Page::Settings;
        s.looks
            .insert(Agent::Chad, settings::Appearance::load("Chad\nFlat\nRed"));
    }),
    ("chad", |s| {
        chat(s);
        s.page = Page::Settings;
        s.looks.insert(
            Agent::Chad,
            settings::Appearance::load("Chad\nFluffy\nBlue"),
        );
    }),
    ("notes", |s| {
        chat(s);
        s.latest.jobs.last_mut().unwrap().output="**Call first**\n\n| Office | Missed calls |\n| --- | ---: |\n| Bayside | 43 |\n| Pine Lake | 35 |\n\nI saved the original notes in `sources.csv`.".into();
    }),
];

const REPLY: &str = "“When patients call after six, who makes sure they get an appointment?”";

/// Exercise the real inbox with an older peer's partial updates and one committed reply.
pub fn poll(s: &mut Chat, now: f64, tx: &mut Tx) -> bool {
    let Some(last) = s.latest.jobs.last() else {
        return false;
    };
    if last.request == "preview-reminder" {
        if now < 1. {
            tx.wake_at(1.);
            return false;
        }
        s.update(reminder_scene(true), tx);
        return true;
    }
    if last.request != "preview-arrival" || last.status != "running" {
        return false;
    }
    let stages = [
        (0.8, ""),
        (1.1, "“When patients"),
        (1.4, "“When patients call after six,"),
        (1.7, "“When patients call after six, who makes sure"),
    ];
    let mut output = REPLY;
    for (due, partial) in stages {
        if now < due {
            tx.wake_at(due);
            output = partial;
            break;
        }
    }
    if last.output == output {
        return false;
    }
    let mut data = s.latest.clone();
    let job = data.jobs.last_mut().unwrap();
    job.output = output.into();
    if output == REPLY {
        job.status = "complete".into();
    }
    s.update(data, tx);
    true
}

fn active_turn(s: &mut Chat, activity: Activity) {
    chat(s);
    let job = s.latest.jobs.last_mut().unwrap();
    job.status = "running".into();
    job.output.clear();
    s.latest.activity = Some(vec![(s.latest.agent, activity)]);
}

fn chat(s: &mut Chat) {
    s.board = crate::roster::Board::examples();
    s.apply(conversation(Agent::Chad));
}

pub fn conversation(agent: Agent) -> Snapshot {
    if matches!(agent, Agent::Custom(_)) {
        return Snapshot {
            paired: true,
            agent,
            ..Default::default()
        };
    }
    if agent == Agent::Sales {
        return Snapshot {
            paired: true,
            connected: true,
            agents: Agent::ALL.to_vec(),
            agent,
            jobs: vec![Message {
                id: Some(5),
                request: "sales-5".into(),
                prompt: "Which offices should we call first?".into(),
                output: "Start with Bayside Dental. They open next week and are still hiring for the front desk.".into(),
                status: "complete".into(),
                has_image: false,
                reactions: Default::default(),
            }],
            ..Snapshot::default()
        };
    }
    let rows = [
        (
            "How did the Florida list turn out?",
            "I found 38 offices worth a call. Five stand out.",
        ),
        (
            "What do the five have in common?",
            "They’re hiring receptionists and still send patients to voicemail after hours.",
        ),
        (
            "Who should I call first?",
            "Bayside Dental. Their new location opens next week and the front desk role is still open.",
        ),
        ("Give me a one-line opener.", REPLY),
    ];
    let jobs = rows
        .iter()
        .enumerate()
        .map(|(i, (prompt, output))| Message {
            id: Some(i as i64 + 1),
            request: format!("preview-{i}"),
            prompt: (*prompt).into(),
            output: (*output).into(),
            status: "complete".into(),
            has_image: false,
            reactions: Default::default(),
        })
        .collect();
    Snapshot {
        paired: true,
        connected: true,
        agents: Agent::ALL.to_vec(),
        agent,
        jobs,
        ..Snapshot::default()
    }
}
