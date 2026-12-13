use crate::{
    character::avatar,
    chat::{Chat, Page, owner_prompt},
    help, reactions,
    session::{Command, Message, Side},
    view::Layout,
};
use meeseeks_device::reminder;
use rune::{
    Anim, Beat, Curve, Easing, El, GrowthSpec, ScrollSpec, Sequence, Transition, col, el, icon,
    memo, row, text,
};
use rune_kit::{Markdown, MarkdownStyle};
use soft_glass::{Button, GlyphState, Size, StatusGlyph, Variant, icons};

pub fn history(s: &Chat, l: Layout) -> El {
    let pane = col().key("history-area").w_full().grow(1.).min_h(0.);
    #[cfg(target_os = "ios")]
    let pane = pane
        .on_press_tx(|_: &mut Chat, _| crate::ios::blur())
        .role("region")
        .label_static("Conversation");
    // The dismissal touch belongs to the keyboard. Release Rune's scroll hold
    // before it can drag the last reply back to the pre-dismissal position.
    let pane = if l.keyboard_visible && s.page == Page::Chat {
        pane.on_any_press(|s: &mut Chat, _, point, tx| {
            if s.thread_pinned
                && point.touch()
                && (0.0..point.w).contains(&point.x)
                && (0.0..point.h).contains(&point.y)
            {
                tx.stop_scroll("thread");
                tx.follow_edge();
            }
            tx.live_only();
        })
    } else {
        pane
    };
    pane.child(list(s, l))
}

fn list(s: &Chat, l: Layout) -> El {
    let t = l.t;
    let searching = s.page == Page::Search;
    let matches = if searching { s.matches.clone() } else { None };
    let count = matches
        .as_ref()
        .map_or(s.latest.jobs.len(), |items| items.len());
    let index = move |i: usize| match &matches {
        Some(items) => items[i],
        None if searching => count - i - 1,
        None => i,
    };
    let key = index.clone();
    // Content scrolls beneath the glass while the first and last rows rest clear of it.
    let above = if l.compact || l.opaque {
        0.
    } else {
        l.header_height() + l.top
    };
    let below = if searching || !l.blur_dock() || s.attachment.is_some() || help::visible(s) {
        0.
    } else {
        l.field_height()
            + 8.
            + if s.at_bottom {
                0.
            } else {
                l.jump_height() + 8.
            }
    };
    let mut list = col()
        .mt(-above)
        .mb(-below)
        .key(if searching { "results" } else { "thread" })
        .frame_motion(crate::view::composer::resize(l))
        .w_full()
        .items_center()
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec {
            stick_bottom: !searching,
        })
        .child(rune::el().h(above).shrink_by(0.).sticky_top(0.));
    if s.latest.has_more {
        let label = if s.requested_older.is_some() {
            "Loading…"
        } else if searching && s.matches.is_some() {
            "Search earlier messages"
        } else {
            "Load earlier messages"
        };
        list = list.child(
            Button {
                variant: Variant::Ghost,
                disabled: s.requested_older.is_some(),
                ..Default::default()
            }
            .view(t, label, move |s: &mut Chat| {
                if searching {
                    s.search_history()
                } else {
                    s.older()
                }
            })
            .key("earlier"),
        );
    }
    if l.phone && !searching {
        // The jump button has a 100 pt threshold. Only take a dismissal at the exact end.
        list = list.on_at_bottom_if(|s: &mut Chat, at| {
            s.thread_pinned = at;
            false
        });
    }
    if count == 0 {
        let empty = if searching && s.requested_older.is_some() {
            "Searching…"
        } else if searching && s.latest.has_more {
            "No recent matches"
        } else if searching {
            "No messages found"
        } else {
            "What should I take on?"
        };
        let mut intro = col().w(l.width).gap(16.).items_center().py(10.);
        if !searching && !l.compact {
            intro = intro.child(avatar(
                s.appearance(),
                s.images.as_ref(),
                crate::roster::mood(s, s.latest.agent),
                "welcome",
                76.,
                t,
            ));
        }
        return list
            .child(rune::el().grow(1.))
            .child(
                intro.child(
                    text(empty)
                        .font(l.heading())
                        .color(t.ink)
                        .wrap()
                        .align(rune::Align::Center),
                ),
            )
            .child(rune::el().grow(1.))
            .child(rune::el().h(below).shrink_by(0.));
    }
    let section = col()
        .key("turns")
        .w(l.width)
        .pt(12.)
        .pb(12. + below)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            138.,
            move |s: &Chat, i| s.latest.jobs[key(i)].request.as_str().into(),
            move |s: &Chat, i| {
                let job = &s.latest.jobs[index(i)];
                let live = s.latest.connected && !s.offscreen && s.available(s.latest.agent);
                let version = (
                    (l.width.to_bits(), l.body.size.to_bits(), l.small),
                    job.id,
                    &job.status,
                    &job.prompt,
                    &job.output,
                    job.has_image,
                    job.reactions,
                    (live, s.latest.commands),
                    searching,
                    (t.is_dark(), t.reduced_motion, l.opaque, l.phone),
                    matches!(job.status.as_str(), "failed" | "attention" | "local")
                        .then(|| (s.appearance(), s.routes.generation, help::can_edit(s))),
                );
                memo(&job.request, version, || {
                    let pair = turn(s, job, l, live);
                    if !searching {
                        return pair;
                    }
                    let key = job.request.clone();
                    pair.child(
                        rune::el()
                            .key(format!("locate-{key}"))
                            .role("button")
                            .label("Show in conversation")
                            .focusable(true)
                            .self_start()
                            .h(44.)
                            .px(12.)
                            .radius(18.)
                            .center()
                            .focus_ring(2., 1., t.ring)
                            .child(text("Show in conversation").font(l.label).color(t.ink_soft))
                            .on_press_tx(move |s: &mut Chat, tx| {
                                s.enter_chat(tx);
                                tx.scroll_center_in("thread", key.clone());
                            }),
                    )
                })
            },
        );
    if searching {
        list.child(section)
    } else {
        list.on_far_from_bottom(100., |s: &mut Chat, far| s.at_bottom = !far)
            .child(section)
    }
}

fn owner_bubble(prompt: &str, has_image: bool, l: Layout) -> El {
    let t = l.t;
    let owner_width = (l.width * 0.82).min(560.);
    let mut owner = col()
        .self_end()
        .max_w(owner_width)
        .px(13.)
        .py(8.)
        .radius(16.)
        .gap(5.)
        .fill(t.ink.mix(t.bg, if t.is_dark() { 0.08 } else { 0.014 }));
    if has_image {
        owner = owner.child(
            row()
                .gap(6.)
                .center_y()
                .child(icon(&icons::IMAGE, 15.).color(t.bg))
                .child(text("Image").font(l.label).color(t.bg)),
        );
    }
    if !prompt.is_empty() {
        owner = owner.child(
            text(prompt)
                .font(l.body)
                .color(t.bg)
                .wrap_anywhere()
                .selectable(true),
        );
    }
    owner
}

fn turn(s: &Chat, job: &Message, l: Layout, live: bool) -> El {
    let t = l.t;
    let prompt = owner_prompt(job);
    let mut pair = col().w_full().gap(10.).py(10.);
    if let Some(prompt) = prompt {
        let owner = owner_bubble(prompt, job.has_image, l);
        pair = reactions::append(pair, owner, l, job, Side::User);
    }
    if let Some(reply) = job.reply() {
        let words = reply.trim_end();
        let width = (l.width * if l.small { 0.92 } else { 0.86 }).min(640.);
        let rich = words.contains(['\n', '*', '_', '`', '[', '|', '#', '~'])
            && prompt.is_some_and(|text| reminder::body(text).is_none());
        let content = if rich {
            let style = MarkdownStyle::neutral(t.is_dark())
                .body_font(l.body)
                .text(t.ink)
                .muted(t.ink_soft)
                .link(t.accent)
                .list(23., 6.)
                .code_block(t.surface_raised, t.line)
                .code_block_radius(10.)
                .paragraph_margin(0., 7.);
            Markdown::new(words)
                .tasks_read_only()
                .selectable(true)
                .copy_source(true)
                .wrap_anywhere(true)
                .scroll_wide(true)
                .on_link_tx(|s: &mut Chat, url, tx| {
                    if tx.open_url(url).is_err() {
                        s.error = Some(crate::help::Help::new(
                            "Can’t open this link",
                            "Copy the message to check the address.",
                        ));
                    }
                })
                .render(&style)
        } else {
            text(words)
                .font(l.body)
                .color(t.ink)
                .wrap_anywhere()
                .selectable(true)
        };
        let [x1, y1, x2, y2] = t.ease;
        let entrance = if t.reduced_motion {
            Transition::opacity()
        } else {
            Transition::opacity().combined(Transition::offset(0., 6.))
        };
        let bubble = reply_surface(col(), l)
            .self_start()
            .px(13.)
            .py(8.)
            .transition(Transition::asymmetric(entrance, Transition::identity()))
            .transition_motion(
                Curve::tween(t.dur, Easing::cubic(x1, y1, x2, y2)),
                Anim::INSTANT,
            );
        let bubble = if rich {
            bubble.w(width)
        } else {
            bubble.max_w(width)
        };
        pair = reactions::append(pair, bubble.child(content), l, job, Side::Chad);
    }
    let reviewing = job.status == "queued" && meeseeks_device::batch::retired(&job.prompt);
    let (label, state) = match job.status.as_str() {
        "complete" => return pair,
        "local" if live && !s.latest.commands.supports(&job.prompt) => {
            return pair.child(help::recovery(s, l, job));
        }
        "local" => ("Saved on this device", GlyphState::Idle),
        "queued" if reviewing => ("Waiting for review", GlyphState::Queued),
        "queued" => ("Queued", GlyphState::Queued),
        "running" if live => ("Working", GlyphState::Working),
        "running" => ("Waiting for an update", GlyphState::Idle),
        "failed" if help::stopped(job) => ("Stopped", GlyphState::Idle),
        "cancelled" | "canceled" => ("Stopped", GlyphState::Idle),
        _ => return pair.child(help::recovery(s, l, job)),
    };
    let mut activity = row()
        .key(format!("state-{}", job.request))
        .gap(8.)
        .center_y()
        .transition_motion(Anim::INSTANT, Anim::INSTANT);
    if live && job.status == "running" {
        activity = activity.child(typing(l, job));
    } else {
        activity = activity
            .pl(8.)
            .child(
                StatusGlyph {
                    state,
                    ..Default::default()
                }
                .view(t, &format!("activity-{}", job.request)),
            )
            .child(text(label).font(l.label).color(t.ink_soft).wrap().min_w(0.));
    }
    if live
        && (job.status == "running" || reviewing)
        && let Some(id) = job.id
    {
        activity = activity.child(
            Button {
                variant: Variant::Secondary,
                size: Size::Sm,
                ..Default::default()
            }
            .view(t, "Stop", move |s: &mut Chat| {
                s.dispatch(Command::Cancel(id));
            })
            .key(format!("stop-{id}")),
        );
    }
    pair.child(activity)
}

fn reply_surface(node: El, l: Layout) -> El {
    node.radius(16.)
        .fill(l.t.ink.alpha(if l.t.is_dark() { 0.075 } else { 0.052 }))
}

fn typing(l: Layout, job: &Message) -> El {
    const PULSE: &[Beat] = &[
        Beat::new(0.).opacity(0.55),
        Beat::new(0.16).translate(0., -2.),
        Beat::new(0.32).opacity(0.55),
        Beat::new(0.96).opacity(0.55),
    ];
    let dots = (0..3).map(|i| {
        let dot = el().size(6., 6.).radius(3.).fill(l.t.ink_soft);
        if l.t.reduced_motion {
            dot
        } else {
            dot.sequence(
                Sequence::new(PULSE)
                    .delay(f64::from(i) * 0.1)
                    .fps(30.)
                    .repeating(),
            )
        }
    });
    reply_surface(row(), l)
        .key(format!("typing-{}", job.request))
        .role("status")
        .label_static("Working")
        .h(l.body.line_height + 18.)
        .center_y()
        .gap(4.)
        .px(13.)
        .children(dots)
}
