use crate::{
    chat::{Chat, owner_prompt},
    session::{Command, Message, Reaction, Side},
    view::Layout,
};
use rune::{Align, El, Haptic, TextStyle, Tx, el, icon, row, text};
use soft_glass::icons;

#[derive(Clone)]
pub struct Picker {
    request: String,
    side: Side,
}

impl Picker {
    fn key(&self) -> String {
        let side = match self.side {
            Side::User => "user",
            Side::Chad => "chad",
        };
        format!("{side}-{}", self.request)
    }

    fn open(&self, s: &mut Chat, tx: &mut Tx) {
        if s.picker.is_none() && self.message(s).is_some() {
            #[cfg(target_os = "ios")]
            crate::ios::blur();
            s.reveal = None;
            s.picker = Some(self.clone());
            tx.haptic(Haptic::Selection);
        }
    }

    pub fn message<'a>(&self, s: &'a Chat) -> Option<(&'a Message, &'a str)> {
        let index = s
            .latest
            .jobs
            .iter()
            .position(|job| job.request == self.request)?;
        if s.matches
            .as_ref()
            .is_some_and(|hits| !hits.contains(&index))
        {
            return None;
        }
        let job = &s.latest.jobs[index];
        let text = match self.side {
            Side::User => owner_prompt(job),
            Side::Chad => job.reply(),
        }?;
        Some((job, text))
    }

    fn choose(s: &mut Chat, tx: &mut Tx, choice: Reaction) {
        let Some(target) = s.picker.take() else {
            return;
        };
        let Some((job, _)) = target.message(s) else {
            return;
        };
        let reaction = (job.reaction(target.side) != Some(choice)).then_some(choice);
        tx.haptic(Haptic::Selection);
        #[cfg(any(test, feature = "preview"))]
        if s.session.is_none() {
            if let Some(job) = s
                .latest
                .jobs
                .iter_mut()
                .find(|job| job.request == target.request)
            {
                match target.side {
                    Side::User => job.reactions.user = reaction,
                    Side::Chad => job.reactions.chad = reaction,
                }
            }
            return;
        }
        s.dispatch(Command::React {
            request: target.request,
            side: target.side,
            reaction,
        });
    }

    fn copy(s: &mut Chat, tx: &mut Tx) {
        if let Some(target) = s.picker.take()
            && let Some((_, text)) = target.message(s)
        {
            tx.copy(text);
        }
    }
}

fn emoji(reaction: Reaction, size: f32, l: Layout) -> El {
    text(reaction.emoji())
        .font(TextStyle {
            family: rune::tok::Family::Named("Apple Color Emoji"),
            size,
            line_height: size + 6.,
            ..l.body
        })
        .color(l.t.ink)
        .a11y_hidden()
}

pub fn append(pair: El, body: El, l: Layout, job: &Message, side: Side) -> El {
    let target = Picker {
        request: job.request.clone(),
        side,
    };
    let key = target.key();
    let menu = target.clone();
    let accessible = target.clone();
    let body = body
        .key(&key)
        .focusable(true)
        .focus_ring(2., 2., l.t.ring)
        .a11y_action("react", "React to message", move |s: &mut Chat, tx| {
            accessible.open(s, tx)
        })
        .on_secondary_press(move |s: &mut Chat, _, tx| menu.open(s, tx));
    let pair = pair.child(body);
    let Some(reaction) = job.reaction(side) else {
        return pair;
    };
    let badge = el()
        .key(format!("badge-{key}"))
        .role("button")
        .label(format!("{}. Change reaction", reaction.label()))
        .focusable(true)
        .focus_ring(2., 1., l.t.ring)
        .size(44., 44.)
        .mt(-17.)
        .mb(-8.)
        .center()
        .radius(22.)
        .child(
            el().size(38., 29.)
                .radius(15.)
                .center()
                .fill(l.t.surface_raised)
                .border(1., l.t.line)
                .child(emoji(reaction, 17., l)),
        )
        .on_press_tx(move |s: &mut Chat, tx| target.open(s, tx));
    pair.child(match side {
        Side::User => badge.self_end().mr(6.),
        Side::Chad => badge.self_start(),
    })
}

pub fn menu(s: &Chat, l: Layout) -> Option<El> {
    let target = s.picker.as_ref()?;
    let (job, text) = target.message(s)?;
    let selected = job.reaction(target.side);
    let copyable = !text.is_empty();
    let t = l.t;
    let mut bar = row()
        .key("reactions")
        .role("dialog")
        .label("React to message")
        .anchored(target.key(), rune::Side::Top, Align::Center, 8.)
        .anchored_in("history-area")
        .anchored_margin(8.)
        .modal(true, |s: &mut Chat| s.picker = None)
        .modal_wheel_outside(true)
        .center_y()
        .px(5.)
        .py(5.)
        .radius(27.);
    let choice = |key: &str, label: &str| {
        el().key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .focus_ring(2., -1., t.ring)
            .size(44., 44.)
            .radius(22.)
            .center()
            .hover_fill(t.fill_hover)
            .press_scale(if t.reduced_motion { 1. } else { 0.9 })
    };
    for (index, reaction) in Reaction::ALL.into_iter().enumerate() {
        let active = selected == Some(reaction);
        let label = if active {
            format!("Remove {}", reaction.label().to_lowercase())
        } else {
            reaction.label().to_owned()
        };
        let button = choice(&format!("react-{index}"), &label)
            .checked(active)
            .child(emoji(reaction, 23., l))
            .on_press_tx(move |s: &mut Chat, tx| Picker::choose(s, tx, reaction));
        bar = bar.child(if active {
            button.fill(t.fill_press)
        } else {
            button
        });
    }
    if copyable {
        bar = bar.child(el().size(1., 22.).fill(t.line)).child(
            choice("copy-message", "Copy message")
                .child(icon(&icons::COPY, 19.).color(t.ink))
                .on_press_tx(Picker::copy),
        );
    }
    Some(l.glass(bar).paint_order(5))
}
