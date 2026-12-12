mod composer;
mod pairing;

use self::{composer::composer, pairing::pairing};
use crate::{
    character::avatar,
    chat::{Chat, Page},
    reactions, roster,
    session::Command,
    settings::settings,
    thread,
};
use rune::{Cx, El, Icon, TextStyle, Tx, col, el, row, text};
#[cfg(not(target_os = "ios"))]
use rune::{icon, text_input};
use soft_glass::{Button, MascotState, Size, Theme, Variant, icons};

const SEARCH: Icon = Icon::svg(
    "find",
    r#"<svg viewBox="0 0 24 24"><path d="M20 20l-4.8-4.8M10.5 3a7.5 7.5 0 1 0 0 15a7.5 7.5 0 1 0 0-15Z" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none"/></svg>"#,
);
const BACK: Icon = Icon::svg(
    "back",
    r#"<svg viewBox="0 0 24 24"><path d="M15 4l-8 8 8 8" stroke="currentColor" stroke-width="2.4" fill="none" stroke-linejoin="round" stroke-linecap="round"/></svg>"#,
);
const SETTINGS: Icon = Icon::svg(
    "settings",
    r#"<svg viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"><path d="M10 2h4l.8 2.6 1.6.9 2.6-.6 2 3.4-1.9 2.1v3.2l1.9 2.1-2 3.4-2.6-.6-1.6.9L14 22h-4l-.8-2.6-1.6-.9-2.6.6-2-3.4 1.9-2.1v-3.2L3 8.3l2-3.4 2.6.6 1.6-.9Z"/><circle cx="12" cy="12" r="3.4"/></g></svg>"#,
);
#[derive(Clone, Copy)]
pub struct Layout {
    pub t: Theme,
    pub width: f32,
    pub small: bool,
    pub phone: bool,
    pub compact: bool,
    pub body: TextStyle,
    pub label: TextStyle,
    pub opaque: bool,
    sidebar: Option<f32>,
    rail: Option<Rail>,
    usable: f32,
}

#[derive(Clone, Copy)]
struct Rail {
    x: f32,
    top: f32,
    bottom: f32,
}

impl Rail {
    fn new(
        width: f32,
        height: f32,
        [top, right, bottom, left]: [f32; 4],
        keyboard: f32,
    ) -> Option<Self> {
        // A symmetric landscape inset is a cutout, not a toolbar. The status area
        // on the outer screen includes a camera above the clock.
        if top > 0. || left.max(right) < 56. || left.min(right) > 24. {
            return None;
        }
        let x = if left > right {
            left / 2.
        } else {
            width - right / 2.
        };
        let top: f32 = if width > height { 176. } else { 232. };
        #[cfg(target_os = "ios")]
        let top = top.max(crate::ios::status_bottom() + 12.);
        let bottom = height - bottom.max(keyboard) - 10.;
        (bottom - top >= 104.).then_some(Self {
            x: x - 22.,
            top,
            bottom,
        })
    }
}

impl Layout {
    fn new(cx: &Cx<Chat>, paired: bool) -> Self {
        let t = soft_glass::theme_for(cx);
        let (width, height) = cx.window_size();
        let safe = cx.safe_area();
        let [top, right, bottom, left] = safe;
        let compact = height - top - bottom.max(cx.keyboard_inset()) < 320.;
        let usable = width - left - right;
        let rail = Rail::new(width, height, safe, cx.keyboard_inset());
        let phone = cfg!(target_os = "ios") || safe != [0.; 4];
        let sidebar = if paired && (height >= 480. || (!phone && left == 0. && right == 0.)) {
            roster::sidebar_width(usable, phone)
        } else {
            None
        };
        let pane = usable - sidebar.map_or(0., |w| w + 1.);
        let small = phone || pane < 540.;
        let width = (pane - if small { 24. } else { 56. }).clamp(180., 740.);
        let scale = cx.system_text_scale().max(1.);
        let body = TextStyle {
            size: if phone { 17. } else { 15. } * scale,
            line_height: if phone { 23. } else { 22. } * scale,
            family: rune::tok::Family::Named(".AppleSystemUIFont"),
            ..t.text_body
        };
        let label = TextStyle {
            size: if phone { 14. } else { 13. } * scale,
            line_height: 19. * scale,
            ..t.text_body
        };
        Self {
            t,
            width,
            small,
            phone,
            compact,
            body,
            label,
            rail,
            sidebar,
            usable,
            opaque: cx.system_reduced_transparency(),
        }
    }

    pub fn heading(self) -> TextStyle {
        TextStyle {
            size: 26.,
            line_height: 32.,
            ..self.t.text_title
        }
    }

    pub fn glass(self, node: El) -> El {
        let t = self.t;
        if self.opaque {
            return node.fill(t.surface_raised).border(1., t.line_strong);
        }
        // Dark glass tokens are white highlights with low opacity. Tint against
        // a dark surface before blurring so a passing light message stays legible.
        let stops = if t.is_dark() {
            [
                (0., t.surface_raised.mix(t.ink, 0.018).alpha(0.94)),
                (1., t.bg.alpha(0.91)),
            ]
        } else {
            [
                (0., rune::Color::WHITE.alpha(0.88)),
                (1., t.bg_sunken.alpha(0.79)),
            ]
        };
        let surface = node
            .backdrop_blur(12.)
            .linear_gradient(t.glass.angle, stops);
        t.glass_edge.iter().copied().fold(surface, El::box_shadow)
    }

    pub fn header_height(self) -> f32 {
        if self.compact || !self.phone {
            50.
        } else {
            62.
        }
    }

    pub fn field_height(self) -> f32 {
        if self.phone { 44. } else { 38. }
    }

    fn button(
        self,
        key: &'static str,
        label: &str,
        glyph: &'static Icon,
        symbol: &'static str,
        enabled: bool,
        action: fn(&mut Chat, &mut Tx),
    ) -> El {
        #[cfg(target_os = "ios")]
        {
            let _ = glyph;
            crate::ios::button(key, label, symbol, enabled, action).size(44., 44.)
        }
        #[cfg(not(target_os = "ios"))]
        {
            let _ = symbol;
            let t = self.t;
            let side = self.field_height();
            self.glass(
                el().key(key)
                    .role("button")
                    .label(label)
                    .focusable(enabled)
                    .disabled(!enabled)
                    .center()
                    .size(side, side)
                    .radius(side / 2.)
                    .hover_brightness(if t.is_dark() { 1.2 } else { 0.96 })
                    .press_scale(if t.reduced_motion { 1. } else { 0.96 })
                    .focus_ring(2., 2., t.ring)
                    .on_press_tx(action)
                    .child(icon(glyph, if self.phone { 21. } else { 17. }).color(t.ink)),
            )
        }
    }

    fn settings(self) -> El {
        self.button(
            "settings",
            "Settings",
            &SETTINGS,
            "gearshape",
            true,
            Chat::show_settings,
        )
    }

    fn search(self) -> El {
        self.button(
            "search",
            "Search messages",
            &SEARCH,
            "magnifyingglass",
            true,
            Chat::show_search,
        )
    }

    fn back(self) -> El {
        self.button(
            "back",
            "Agents",
            &BACK,
            "chevron.backward",
            true,
            Chat::show_roster,
        )
    }
}

pub fn view(s: &Chat, cx: &mut Cx<Chat>) -> El {
    #[cfg(target_os = "ios")]
    return crate::ios::render(s, || body(s, cx));
    #[cfg(not(target_os = "ios"))]
    body(s, cx)
}

fn body(s: &Chat, cx: &mut Cx<Chat>) -> El {
    let mut l = Layout::new(cx, s.latest.paired);
    l.t.reduced_motion |= s.offscreen;
    let t = l.t;
    let [top, right, bottom, left] = cx.safe_area();
    let chrome = cx.chrome_insets();
    let root = col().key("canvas").w_full().h_full().fill(t.bg);
    let mut panes = row()
        .w_full()
        .h_full()
        .pt(top.max(chrome.top))
        .pl(left)
        .pr(right)
        .pb(bottom.max(cx.keyboard_inset()));
    if !s.loaded || s.signing_out {
        let mut status = col().items_center().gap(12.).child(avatar(
            s.appearance(),
            s.images.as_ref(),
            MascotState::Idle,
            "chad",
            true,
            t,
        ));
        if s.signing_out {
            status = status.child(text("Signing out…").font(l.body).color(t.ink_soft));
        }
        return root.child(panes.center().child(status));
    }
    if !s.latest.paired {
        return root.child(panes.child(pairing(s, l)));
    }
    let roster_only = s.page == Page::Roster && l.sidebar.is_none();
    if roster_only || l.sidebar.is_some() {
        panes = panes.child(agents(s, l, chrome));
        if !roster_only {
            panes = panes.child(el().w(1.).h_full().fill(t.line));
        }
    }
    if !roster_only {
        let pane = col()
            .key(format!("conversation-{}", s.latest.agent.id()))
            .on_mount(|s: &mut Chat, _| {
                // Keep the active conversation when the window folds again.
                if s.page == Page::Roster {
                    s.page = Page::Chat;
                }
            })
            .w(0.)
            .grow(1.)
            .h_full()
            .min_w(0.)
            .items_center()
            .child(header(s, l, chrome).paint_order(2));
        let pane = match s.page {
            Page::Settings | Page::SignOut => pane.child(settings(s, l)),
            Page::Search => pane.child(thread::history(s, l)),
            Page::Chat | Page::Roster => pane
                .child(thread::history(s, l))
                .child(composer(s, l).paint_order(2)),
        };
        panes = panes.child(pane);
    }
    let mut root = root.child(panes);
    if let Some(rail) = l.rail {
        let chat = !roster_only && matches!(s.page, Page::Roster | Page::Chat);
        if chat {
            let mut y = rail.top;
            if l.sidebar.is_none() {
                root = root.child(l.back().absolute(rail.x, y));
                y += 54.;
            }
            if !s.latest.jobs.is_empty() {
                root = root.child(l.search().absolute(rail.x, y));
            }
            if rail.bottom - y >= 104. {
                root = root.child(l.settings().absolute(rail.x, rail.bottom - 44.));
            }
        } else if roster_only {
            root = root.child(l.settings().absolute(rail.x, rail.bottom - 44.));
        }
    }
    let root = root.children(reactions::menu(s, l));
    if s.blocked() { root.inert() } else { root }
}

fn agents(s: &Chat, l: Layout, chrome: rune::ChromeInsets) -> El {
    let split = l.sidebar.is_some();
    let width = l.sidebar.unwrap_or(l.usable);
    let mut pane = col().key("agents-pane").w(width).h_full();
    if split {
        pane = pane.fill(l.t.bg_sunken);
        #[cfg(target_os = "macos")]
        if !l.opaque {
            pane = pane.system_material(rune::SystemMaterial::Sidebar);
        }
    }
    if l.rail.is_none() {
        let mut bar = row()
            .w_full()
            .h(l.header_height())
            .window_drag()
            .center_y()
            .pl(chrome.leading + 12.)
            .pr(12. + chrome.trailing)
            .justify_end();
        if !matches!(s.page, Page::Settings | Page::SignOut) {
            bar = bar.child(l.settings());
        }
        pane = pane.child(bar);
    }
    pane.child(roster::roster(s, l, split, width))
}

fn header(s: &Chat, l: Layout, chrome: rune::ChromeInsets) -> El {
    let t = l.t;
    let pad = if l.small { 12. } else { 16. };
    let leading = if l.sidebar.is_some() {
        0.
    } else {
        chrome.leading
    };
    let bar = row()
        .w_full()
        .h(l.header_height())
        .center_y()
        .pl(pad + leading)
        .pr(pad + chrome.trailing)
        .window_drag();
    let bar = if l.compact || l.opaque {
        bar
    } else {
        bar.linear_gradient(
            std::f32::consts::PI,
            [(0., t.bg), (0.48, t.bg.alpha(0.85)), (1., t.bg.alpha(0.))],
        )
    };
    if s.page == Page::Search {
        return bar
            .key("search-bar")
            .gap(10.)
            .child(search_field(s, l))
            .child(l.button(
                "close-search",
                "Close search",
                &icons::X,
                "xmark",
                true,
                Chat::dismiss,
            ));
    }
    if matches!(s.page, Page::Settings | Page::SignOut) {
        return bar
            .key("header")
            .child(el().w(44.))
            .child(
                row()
                    .grow(1.)
                    .center()
                    .child(text("Settings").font(t.text_dialog).color(t.ink)),
            )
            .child(l.button(
                "done",
                "Close settings",
                &icons::X,
                "xmark",
                true,
                Chat::dismiss,
            ));
    }
    let mut start = row().key("leading").w(0.).grow(1.).center_y();
    let mut end = row()
        .key("trailing")
        .w(0.)
        .grow(1.)
        .gap(6.)
        .center_y()
        .justify_end();
    if l.rail.is_none() {
        if l.sidebar.is_none() {
            start = start.child(l.back());
        }
        if !s.latest.jobs.is_empty() {
            end = end.child(l.search());
        }
        if l.sidebar.is_none() {
            end = end.child(l.settings());
        }
    }
    let center = match notice(s, l).filter(|_| l.compact) {
        Some(status) => row()
            .key("status")
            .w(0.)
            .grow(2.)
            .min_w(0.)
            .center()
            .child(status),
        None => profile(s, l),
    };
    bar.key("header").child(start).child(center).child(end)
}

#[cfg(target_os = "ios")]
fn profile(s: &Chat, _: Layout) -> El {
    let status = if !s.latest.connected {
        "Offline"
    } else if roster::mood(s, s.latest.agent) == MascotState::Thinking {
        "Working"
    } else {
        ""
    };
    crate::ios::title(s.latest.agent.name(), status, Chat::show_settings).size(120., 44.)
}

#[cfg(not(target_os = "ios"))]
fn profile(s: &Chat, l: Layout) -> El {
    let t = l.t;
    l.glass(
        row()
            .key("profile")
            .role("button")
            .label(format!("{} settings", s.latest.agent.name()))
            .focusable(true)
            .center()
            .gap(5.)
            .h(l.field_height())
            .pl(5.)
            .pr(12.)
            .radius(l.field_height() / 2.)
            .focus_ring(2., 2., t.ring)
            .child(
                avatar(
                    s.appearance(),
                    s.images.as_ref(),
                    roster::mood(s, s.latest.agent),
                    "avatar",
                    false,
                    t,
                )
                .size(28., 28.),
            )
            .child(
                text(s.latest.agent.name())
                    .font(TextStyle {
                        size: 14.,
                        weight: 600.,
                        ..t.text_control
                    })
                    .color(t.ink),
            )
            .on_press_tx(Chat::show_settings),
    )
}

#[cfg(target_os = "ios")]
fn search_field(s: &Chat, _: Layout) -> El {
    crate::ios::search(s).w(0.).grow(1.).h(44.)
}

#[cfg(not(target_os = "ios"))]
fn search_field(s: &Chat, l: Layout) -> El {
    let t = l.t;
    let field = text_input(&s.query, l.body)
        .key("query")
        .single_line()
        .label("Search messages")
        .placeholder("Search messages", t.ink_soft)
        .caret(t.ink, t.accent_soft)
        .color(t.ink)
        .grow(1.)
        .w(0.)
        .on_edit(|s: &mut Chat| &mut s.query)
        .on_input_change(Chat::query_changed)
        .on_submit(|s: &mut Chat, tx| {
            tx.blur();
            s.search_history();
        });
    l.glass(
        row()
            .w(0.)
            .grow(1.)
            .h(44.)
            .center_y()
            .radius(22.)
            .px(14.)
            .gap(9.)
            .focus_within_ring(1., 0., t.ring)
            .child(icon(&SEARCH, 18.).color(t.ink_soft))
            .child(field),
    )
}

pub fn notice(s: &Chat, l: Layout) -> Option<El> {
    let t = l.t;
    let unavailable = (s.latest.paired && !s.available(s.latest.agent)).then(|| {
        format!(
            "{} is unavailable. Choose another agent to send.",
            s.latest.agent.name()
        )
    });
    let message = s
        .error
        .as_deref()
        .or(s.latest.notice.as_deref())
        .or(unavailable.as_deref());
    let offline = s.latest.paired && !s.latest.connected;
    if !offline && message.is_none() {
        return None;
    }
    let label = message.unwrap_or(if l.compact {
        "Offline. Messages will queue."
    } else {
        "Offline. Messages will send when you reconnect."
    });
    let mut line = row()
        .key("notice")
        .w_full()
        .center_y()
        .gap(10.)
        .px(6.)
        .py(4.)
        .child(
            text(label)
                .color(if message.is_some() {
                    t.danger
                } else {
                    t.ink_soft
                })
                .font(l.label)
                .wrap_anywhere()
                .w(0.)
                .grow(1.),
        );
    if offline {
        line = line.child(
            Button {
                size: Size::Sm,
                ..Default::default()
            }
            .view(t, "Retry", |s: &mut Chat| {
                s.dispatch(Command::Retry);
            })
            .key("retry"),
        );
    } else if s.error.is_some() {
        line = line.child(
            Button {
                size: Size::Sm,
                variant: Variant::Ghost,
                ..Default::default()
            }
            .icon(t, &icons::X, "Dismiss", |s: &mut Chat| s.error = None)
            .key("dismiss"),
        );
    }
    Some(line)
}
