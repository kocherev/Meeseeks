use meeseeks_studio::Mode;
pub(crate) mod composer;
mod pairing;

use self::{composer::composer, pairing::pairing};
pub(crate) use crate::help::notice;
use crate::{
    character::avatar,
    chat::{Chat, Page},
    reactions, roster,
    settings::settings,
    thread,
};
use rune::{Cx, El, Icon, TextStyle, Tx, col, el, row, text};
#[cfg(not(target_os = "ios"))]
use rune::{icon, text_input};
use soft_glass::{Theme, icons};

const SIDEBAR: Icon = Icon::svg(
    "sidebar",
    r#"<svg viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8"><rect x="2" y="4" width="20" height="16" rx="3"/><path d="M9 4v16"/></g></svg>"#,
);
const SEARCH: Icon = Icon::svg(
    "find",
    r#"<svg viewBox="0 0 24 24"><path d="M20 20l-4.8-4.8M10.5 3a7.5 7.5 0 1 0 0 15a7.5 7.5 0 1 0 0-15Z" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none"/></svg>"#,
);
const BACK: Icon = Icon::svg(
    "back",
    r#"<svg viewBox="0 0 24 24"><path d="M15 4l-8 8 8 8" stroke="currentColor" stroke-width="2.4" fill="none" stroke-linejoin="round" stroke-linecap="round"/></svg>"#,
);
const CONFIRM: Icon = Icon::svg(
    "confirm-agent",
    r#"<svg viewBox="0 0 24 24"><path d="M4 12l5 5L20 6" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#,
);
const ACCOUNT: Icon = Icon::svg(
    "account",
    r#"<svg viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="8" r="4"/><path d="M4.5 20c.4-3.5 3.1-5.6 7.5-5.6s7.1 2.1 7.5 5.6"/></g></svg>"#,
);
#[derive(Clone, Copy)]
pub struct Layout {
    pub t: Theme,
    pub width: f32,
    pub small: bool,
    pub phone: bool,
    pub keyboard_visible: bool,
    pub compact: bool,
    pub body: TextStyle,
    pub label: TextStyle,
    pub opaque: bool,
    pub sidebar: Option<f32>,
    collapsed: bool,
    rail: Option<Rail>,
    usable: f32,
    pane: f32,
    pub top: f32,
}

#[derive(Clone, Copy)]
enum Edge {
    Header,
    Dock,
}

#[derive(Clone, Copy)]
struct Rail {
    x: f32,
    top: f32,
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
        (bottom - top >= 104.).then_some(Self { x: x - 22., top })
    }
}

impl Layout {
    fn new(cx: &Cx<Chat>, paired: bool, sidebar_hidden: bool) -> Self {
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
        let collapsed = sidebar.is_some() && sidebar_hidden && rail.is_none();
        let sidebar = sidebar.filter(|_| !collapsed);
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
            ..body
        };
        Self {
            t,
            width,
            small,
            phone,
            keyboard_visible: phone && cx.keyboard_inset() > bottom,
            compact,
            body,
            label,
            rail,
            sidebar,
            collapsed,
            usable,
            pane,
            top,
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
            [(0., rune::Color::WHITE.alpha(0.91)), (1., t.bg.alpha(0.80))]
        };
        let surface = node
            .backdrop_blur(12.)
            .linear_gradient(t.glass.angle, stops);
        surface
            .border(0.7, t.ink.alpha(if t.is_dark() { 0.10 } else { 0.055 }))
            .shadow(
                2.,
                7.,
                rune::Color::BLACK.alpha(if t.is_dark() { 0.16 } else { 0.055 }),
            )
    }

    fn paper(self) -> rune::Color {
        if self.t.is_dark() {
            self.t.bg
        } else {
            self.t.bg.mix(rune::Color::WHITE, 0.62)
        }
    }

    fn sidebar_color(self) -> rune::Color {
        if self.t.is_dark() {
            self.t.bg_sunken
        } else {
            self.t.bg.mix(self.t.bg_sunken, 0.27)
        }
    }

    pub(crate) fn jump_height(self) -> f32 {
        if cfg!(target_os = "ios") { 44. } else { 34. }
    }

    pub fn blur_dock(self) -> bool {
        self.phone && !self.compact && !self.opaque
    }

    fn edge(self, node: El, edge: Edge) -> El {
        if self.opaque || self.compact || (matches!(edge, Edge::Dock) && !self.blur_dock()) {
            return node.fill(self.paper());
        }
        // Each clip eases only its own backdrop. The controls stay sharp, and
        // the second pass samples the softened text instead of a sharp copy.
        let band = |key, reach: f32, ramp: f32, sigma, tint| {
            let (side, top, bottom, ease_top, ease_bottom) = match edge {
                Edge::Header => (0., -self.top, -reach, 0., ramp),
                Edge::Dock => ((self.width - self.pane) / 2., -reach, 0., ramp, 0.),
            };
            el().pin(Some(side), Some(top), Some(side), Some(bottom))
                .paint_order(-1)
                .a11y_hidden()
                .clip_fade(0., ease_top, 0., ease_bottom)
                .child(
                    el().key(key)
                        .w_full()
                        .h_full()
                        .backdrop_blur(sigma)
                        .fill(self.paper().alpha(tint)),
                )
        };
        let (outer, inner) = match edge {
            Edge::Header => ("header-blur", "header-core"),
            Edge::Dock => ("dock-blur", "dock-core"),
        };
        node.child(band(outer, 12., 34., 1.6, 0.10))
            .child(band(inner, -2., 44., 4., 0.62))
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
            let side = if self.phone { 44. } else { 34. };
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

    fn toggle_sidebar(self) -> El {
        self.button(
            "toggle-sidebar",
            "Toggle sidebar",
            &SIDEBAR,
            "sidebar.left",
            true,
            |s, _| {
                s.sidebar_hidden = !s.sidebar_hidden;
            },
        )
    }

    fn add_bot(self) -> El {
        self.button(
            "add-agent",
            "Create agent",
            &composer::ADD,
            "plus",
            true,
            Chat::start_bot,
        )
    }

    fn account(self) -> El {
        self.button(
            "settings",
            "Account settings",
            &ACCOUNT,
            "person",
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
    let mut l = Layout::new(
        cx,
        s.latest.paired,
        s.sidebar_hidden && s.page != Page::Roster,
    );
    l.t.reduced_motion |= s.offscreen;
    let t = l.t;
    let [top, right, bottom, left] = cx.safe_area();
    let chrome = cx.chrome_insets();
    let roster_only = s.latest.paired && s.page == Page::Roster && l.sidebar.is_none();
    let root = col().key("canvas").w_full().h_full().fill(if roster_only {
        l.sidebar_color()
    } else {
        l.paper()
    });
    let follows_keyboard = l.phone && s.latest.paired && s.page == Page::Chat;
    let inset = bottom.max(cx.keyboard_inset());
    let mut panes = row()
        .w_full()
        .h_full()
        .pt(top.max(chrome.top))
        .pl(left)
        .pr(right)
        .pb(if follows_keyboard { bottom } else { inset });
    if !s.loaded || s.signing_out {
        let mut status = col().items_center().gap(12.).child(avatar(
            s.appearance(),
            s.images.as_ref(),
            Mode::Idle,
            "chad",
            76.,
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
    if roster_only || l.sidebar.is_some() {
        panes = panes.child(agents(s, l, chrome));
        if !roster_only {
            panes = panes.child(el().w(1.).h_full().fill(t.ink.alpha(0.035)));
        }
    }
    if !roster_only {
        let pane = col()
            .key(format!("conversation-{}", s.bot().key()))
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
            Page::Search => pane
                .child(thread::history(s, l))
                .children(notice(s, l).map(|n| col().w(l.width).pb(10.).child(n))),
            Page::Chat | Page::Roster => pane
                .child(thread::history(s, l))
                .child(composer(s, l).paint_order(2)),
        };
        let pane = if follows_keyboard {
            let extra = inset - bottom;
            let keyboard = s.keyboard.get_or_init(|| composer::Keyboard::new(extra));
            keyboard.move_to(extra, t.reduced_motion);
            pane.child(
                el().key("keyboard-space")
                    .shrink_by(0.)
                    .live_height(keyboard.height.smooth_with(composer::resize(l))),
            )
        } else {
            pane
        };
        panes = panes.child(pane);
    }
    let mut root = root.child(panes);
    if l.rail.is_none() && (l.sidebar.is_some() || l.collapsed) {
        root = root.child(
            l.toggle_sidebar()
                .absolute(
                    left + chrome.leading + if l.phone { 64. } else { 10. },
                    top.max(chrome.top)
                        + (l.header_height() - if l.phone { 44. } else { 34. }) / 2.,
                )
                .paint_order(4),
        );
    }
    if let Some(rail) = l.rail
        && !roster_only
        && l.sidebar.is_none()
        && s.page == Page::Chat
    {
        root = root.child(l.back().absolute(rail.x, rail.top));
    }
    // Center the desktop portrait on the cursor, even when the drag began on the label.
    if let Some(id) = s.board.lifted
        && let Some([x, y]) = cx.active_app_drag().and_then(|drag| drag.pointer())
    {
        root = root.child(
            avatar(
                id.look(s),
                s.images.as_ref(),
                Mode::Idle,
                "lifted-character",
                68.,
                t,
            )
            .absolute(x - 34., y - if l.phone { 68. } else { 42. })
            .frame_motion(rune::Anim::INSTANT)
            .paint_order(10),
        );
    }
    let root = root.children(reactions::menu(s, l));
    if s.blocked() { root.inert() } else { root }
}

fn agents(s: &Chat, l: Layout, chrome: rune::ChromeInsets) -> El {
    let split = l.sidebar.is_some();
    let width = l.sidebar.unwrap_or(l.usable);
    let mut pane = col()
        .key("agents-pane")
        .w(width)
        .h_full()
        .fill(l.sidebar_color());
    let account = !matches!(s.page, Page::Settings | Page::SignOut);
    let mut bar = row()
        .w_full()
        .h(l.header_height())
        .shrink_by(0.)
        .window_drag()
        .center_y()
        .pl(chrome.leading + 14.)
        .pr(14. + chrome.trailing);
    if l.phone && account {
        bar = bar.child(l.account());
    }
    bar = bar.child(el().grow(1.));
    if cfg!(feature = "preview")
        && s.session.is_none()
        && matches!(s.page, Page::Chat | Page::Roster)
    {
        if s.board.naming {
            bar = bar.child(l.button(
                "cancel-agent",
                "Cancel",
                &icons::X,
                "xmark",
                true,
                |s, tx| {
                    s.board.naming = false;
                    tx.blur();
                },
            ));
        } else {
            bar = bar.child(l.add_bot());
        }
    }
    pane = pane.child(bar);
    if s.board.naming {
        pane = pane.child(agent_name(s, l));
    }
    pane = pane.child(roster::roster(s, l, split, width));
    if !l.phone && account {
        pane = pane.child(
            row()
                .w_full()
                .shrink_by(0.)
                .pl(12.)
                .pb(14.)
                .child(l.account()),
        );
    }
    if !split && let Some(message) = notice(s, l) {
        pane = pane.child(col().w_full().px(12.).pb(12.).child(message));
    }
    pane
}

fn agent_name(s: &Chat, l: Layout) -> El {
    #[cfg(target_os = "ios")]
    let field = crate::ios::agent_name().h(44.).w(0.).grow(1.);
    #[cfg(not(target_os = "ios"))]
    let field = l.glass(
        row()
            .w(0.)
            .grow(1.)
            .h(38.)
            .px(12.)
            .radius(19.)
            .center_y()
            .child(
                text_input(&s.board.name, l.body)
                    .key("agent-name")
                    .single_line()
                    .label("Agent name")
                    .placeholder("Agent name", l.t.ink_soft)
                    .color(l.t.ink)
                    .caret(l.t.ink, l.t.accent_soft)
                    .w_full()
                    .on_edit(|s: &mut Chat| &mut s.board.name)
                    .on_submit(Chat::create_bot),
            ),
    );
    let valid = s.board.valid_name();
    let mut group = col().w_full().px(12.).pb(8.).shrink_by(0.).gap(4.).child(
        row()
            .w_full()
            .center_y()
            .gap(6.)
            .child(field)
            .child(l.button(
                "create-agent",
                "Create agent",
                &CONFIRM,
                "checkmark",
                valid,
                Chat::create_bot,
            )),
    );
    if !valid && !s.board.name.text.trim().is_empty() && !s.board.name.is_composing() {
        group = group.child(
            text("Choose a unique name up to 32 characters.")
                .font(l.label)
                .color(l.t.ink_soft)
                .wrap(),
        );
    }
    group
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
    let bar = l.edge(bar, Edge::Header);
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
            .child(if s.page == Page::Settings && !s.latest.jobs.is_empty() {
                l.search()
            } else {
                el().w(44.)
            })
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
    let end = el().key("trailing").w(0.).grow(1.);
    if l.rail.is_none() && l.sidebar.is_none() && !l.collapsed {
        start = start.child(l.back());
    }
    let center = match l.compact.then(|| notice(s, l)).flatten() {
        Some(status) => row()
            .key("status")
            .w(0.)
            .grow(2.)
            .min_w(0.)
            .center()
            .child(status),
        // Keep the back action reachable even with a full-length display name.
        None => profile(s, l, l.width - leading - chrome.trailing - 2. * 44.),
    };
    bar.key("header").child(start).child(center).child(end)
}

fn profile(s: &Chat, l: Layout, width: f32) -> El {
    #[cfg(target_os = "ios")]
    let status = if !s.latest.connected {
        "Offline"
    } else {
        roster::activity_label(roster::mood(s, s.latest.agent)).unwrap_or("")
    };
    #[cfg(not(target_os = "ios"))]
    let status = "";
    let t = l.t;
    let name = s.bot().name(s);
    let label_width = (width - 28. - 5. - 5. - 12.).max(14.);
    let mut labels = col().items_center().child(
        text(name.to_owned())
            .font(TextStyle {
                size: 14.,
                weight: 550.,
                ..l.label
            })
            .color(t.ink)
            .max_w(label_width)
            .truncate(),
    );
    if !status.is_empty() {
        labels = labels.child(
            text(status)
                .font(l.label)
                .color(t.ink_soft)
                .max_w(label_width)
                .truncate(),
        );
    }
    let label = if status.is_empty() {
        format!("{name} settings")
    } else {
        format!("{name}, {status}, settings")
    };
    let portrait = l.glass(
        row()
            .center()
            .gap(5.)
            .h(l.field_height())
            .pl(5.)
            .pr(12.)
            .radius(l.field_height() / 2.)
            .child(avatar(
                s.appearance(),
                s.images.as_ref(),
                roster::mood(s, s.latest.agent),
                "avatar",
                28.,
                t,
            ))
            .child(labels),
    );
    #[cfg(target_os = "ios")]
    return crate::ios::profile(portrait, label);
    #[cfg(not(target_os = "ios"))]
    portrait
        .key("profile")
        .role("button")
        .label(label)
        .focusable(true)
        .focus_ring(2., 1., t.ring)
        .hover_fill(t.fill_hover)
        .press_fill(t.fill_press)
        .on_press_tx(Chat::show_settings)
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
