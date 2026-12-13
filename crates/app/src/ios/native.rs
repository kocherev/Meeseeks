use super::{
    controls::{Control, line_height},
    draft_height, valid,
};
use crate::chat::Chat;
use dispatch2::DispatchQueue;
use objc2::{
    MainThreadMarker,
    rc::{Retained, Weak},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_ui_kit::{UIApplication, UIView, UIWindow, UIWindowScene};
use rune::{AppHandle, El, Live, Tx, el};
use std::cell::{Cell, OnceCell, RefCell};

pub(super) type Action = fn(&mut Chat, &mut Tx);

#[derive(PartialEq)]
pub(super) struct DraftModel {
    pub origin: u64,
    pub label: String,
    pub value: String,
    pub line: f32,
    pub submit: bool,
    pub dictate: bool,
    pub compact: bool,
    pub bottom_gap: f32,
    pub expanded: bool,
    pub attach: Option<bool>,
    pub duration: f64,
}

#[derive(PartialEq)]
pub(super) enum Model {
    Profile(String),
    AgentName,
    Switch(bool),
    Button {
        label: String,
        symbol: String,
        enabled: bool,
    },
    Draft(DraftModel),
    Search(String),
    Invitation {
        editable: bool,
    },
}

#[derive(Clone, Copy, PartialEq)]
struct Placement {
    frame: [f32; 4],
    viewport: Option<[f32; 4]>,
    blocked: bool,
}

struct Slot {
    key: &'static str,
    model: Model,
    action: Option<Action>,
    rect: Live<[f32; 4]>,
    last: Option<Placement>,
    control: Option<Control>,
    visible: bool,
}

#[derive(Default)]
struct Canvas {
    slots: Vec<Slot>,
    generation: u64,
    scheduled: bool,
    blocked: bool,
    viewport: Option<Live<[f32; 4]>>,
    focus_draft: bool,
    clips: bool,
}

thread_local! {
    static APP: OnceCell<AppHandle<Chat>> = const { OnceCell::new() };
    static CANVAS: RefCell<Canvas> = RefCell::default();
    static WINDOW: RefCell<Weak<UIWindow>> = RefCell::default();
    static MOUNTED: Cell<u64> = const { Cell::new(0) };
}

pub fn install(handle: AppHandle<Chat>) {
    APP.with(|app| _ = app.set(handle));
}

pub(super) fn update(f: impl FnOnce(&mut Chat, &mut Tx) + Send + 'static) {
    APP.with(|app| {
        if let Some(handle) = app.get() {
            let generation = MOUNTED.get();
            handle.update(move |chat, tx| {
                if chat.current(generation) {
                    f(chat, tx);
                }
            });
        }
    });
}

// Keep UIKit callbacks out of Rune's render and layout pass. Several changed controls
// (for example, the draft and the adjacent button) move in one main-queue transaction.
impl Canvas {
    fn schedule(&mut self) {
        if !self.scheduled {
            self.scheduled = true;
            DispatchQueue::main().exec_async(|| {
                CANVAS.with_borrow_mut(Canvas::flush);
            });
        }
    }

    fn flush(&mut self) {
        self.scheduled = false;
        self.slots.retain(|slot| slot.visible);
        // A UITextView owns its own IME, undo history and queued delegate calls.
        // Recreate controls only when their conversation changes.
        if MOUNTED.get() != self.generation {
            for slot in &mut self.slots {
                slot.control = None;
                slot.last = None;
            }
            self.focus_draft = false;
            MOUNTED.set(self.generation);
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some((window, root)) = host(mtm) else {
            return;
        };
        let in_window = |[x, y, w, h]: [f32; 4]| {
            let rect = CGRect::new(
                CGPoint::new(x.into(), y.into()),
                CGSize::new(w.into(), h.into()),
            );
            root.convertRect_toView(rect, Some(&window))
        };
        let viewport = self.viewport.as_ref().map(Live::get);
        let focus = std::mem::take(&mut self.focus_draft);
        for slot in &mut self.slots {
            let frame = slot.rect.get();
            let clip = match slot.key {
                "invite" | "open-invite" | "notifications" | "dismiss" | "save-draft" | "retry" => {
                    viewport
                }
                _ => None,
            };
            if !valid(frame) || clip.is_some_and(|rect| !valid(rect)) {
                slot.control = None;
                slot.last = None;
                continue;
            }
            let next = Placement {
                frame,
                viewport: clip,
                blocked: self.blocked,
            };
            let control = slot
                .control
                .get_or_insert_with(|| Control::new(mtm, slot.key, &slot.model, slot.action));
            if slot.last != Some(next) || !control.attached(&window, &slot.model) {
                let clip = clip.map(|viewport| {
                    let frame = in_window(viewport);
                    [frame.origin.y, frame.origin.y + frame.size.height]
                });
                control.place(
                    mtm,
                    &window,
                    in_window(frame),
                    &slot.model,
                    clip,
                    self.blocked,
                );
                slot.last = Some(next);
            }
            if focus && !self.blocked && matches!(slot.model, Model::Draft(_)) {
                control.focus();
            }
        }
    }
}

// RuneView publishes its own accessibilityElements list. Attach siblings so VoiceOver
// can also discover the native controls. Ignore keyboard, dialog and external windows.
pub(super) fn host(mtm: MainThreadMarker) -> Option<(Retained<UIWindow>, Retained<UIView>)> {
    if let Some(window) = WINDOW.with_borrow(Weak::load)
        && window.windowScene().is_some()
        && let Some(root) = window.rootViewController().and_then(|vc| vc.viewIfLoaded())
    {
        return Some((window, root));
    }
    let app = UIApplication::sharedApplication(mtm);
    for scene in app.connectedScenes().iter() {
        let Some(scene) = scene.downcast_ref::<UIWindowScene>() else {
            continue;
        };
        for window in scene.windows().iter() {
            if let Some(root) = window.rootViewController().and_then(|vc| vc.viewIfLoaded())
                && root.class().name() == c"RuneView"
            {
                WINDOW.with_borrow_mut(|cached| *cached = Weak::from_retained(&window));
                return Some((window, root));
            }
        }
    }
    None
}

pub fn status_bottom() -> f32 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 0.;
    };
    let Some(bar) = host(mtm)
        .and_then(|(window, _)| window.windowScene())
        .and_then(|scene| scene.statusBarManager())
        .filter(|bar| !bar.isStatusBarHidden())
    else {
        return 0.;
    };
    let frame = bar.statusBarFrame();
    if frame.size.width > 0. && frame.size.height > frame.size.width {
        (frame.origin.y + frame.size.height).max(0.) as f32
    } else {
        0.
    }
}

pub fn render(s: &Chat, build: impl FnOnce() -> El) -> El {
    CANVAS.with_borrow_mut(|canvas| {
        canvas.clips = false;
        canvas.generation = s.routes.generation;
        let blocked = s.picker.is_some() || s.blocked();
        for slot in &mut canvas.slots {
            slot.visible = false;
        }
        canvas.blocked = blocked;
    });
    let body = build();
    CANVAS.with_borrow_mut(|canvas| {
        if !canvas.clips {
            canvas.viewport = None;
        }
        if !canvas.slots.is_empty() {
            canvas.schedule();
        }
    });
    body
}

fn slot(key: &'static str, model: Model, action: Option<Action>) -> El {
    slot_on(el(), key, model, action)
}

pub(crate) fn profile(node: El, label: String) -> El {
    slot_on(
        node.a11y_hidden(),
        "profile",
        Model::Profile(label),
        Some(Chat::show_settings),
    )
}

pub(crate) fn agent_name() -> El {
    slot("agent-name", Model::AgentName, None)
}

fn slot_on(node: El, key: &'static str, model: Model, action: Option<Action>) -> El {
    let rect = CANVAS.with_borrow_mut(|canvas| {
        let existing = canvas.slots.iter_mut().find(|slot| {
            slot.key == key
                && match (slot.action, action) {
                    (Some(old), Some(new)) => std::ptr::fn_addr_eq(old, new),
                    (None, None) => true,
                    _ => false,
                }
        });
        if let Some(slot) = existing {
            slot.visible = true;
            if slot.model != model {
                slot.model = model;
                slot.last = None;
            }
            return slot.rect.clone();
        }
        let rect = Live::new([0.; 4]);
        canvas.slots.push(Slot {
            key,
            model,
            action,
            rect: rect.clone(),
            last: None,
            control: None,
            visible: true,
        });
        rect
    });
    node.key(key).drawn_rect_into(&rect)
}

pub fn draft(
    s: &Chat,
    layout: crate::view::Layout,
    placeholder: String,
    attach: Option<bool>,
) -> El {
    let line = line_height();
    let height = draft_height(s.editor_height, line, layout.compact);
    slot(
        "message",
        Model::Draft(DraftModel {
            origin: s.routes.generation,
            label: placeholder,
            value: s.draft.text.clone(),
            line,
            submit: s.can_send(),
            compact: layout.compact,
            bottom_gap: crate::view::composer::bottom_gap(layout),
            expanded: !layout.compact && height > draft_height(0., line, false),
            dictate: s.attachment.is_none() && s.draft.text.is_empty() && s.pending.is_none(),
            attach,
            duration: if layout.t.reduced_motion {
                0.
            } else {
                f64::from(layout.t.dur)
            },
        }),
        None,
    )
    .h(height + 2. * super::RIM as f32)
    .instant_changes()
}

pub fn search(s: &Chat) -> El {
    slot("query", Model::Search(s.query.text.clone()), None)
}

pub fn invitation(s: &Chat) -> El {
    // Keep the invitation exclusively in the secure native field until the user submits.
    slot(
        "invite",
        Model::Invitation {
            editable: !s.pairing,
        },
        None,
    )
}

pub fn button(key: &'static str, label: &str, symbol: &str, enabled: bool, action: Action) -> El {
    slot(
        key,
        Model::Button {
            label: label.into(),
            symbol: symbol.into(),
            enabled,
        },
        Some(action),
    )
}

pub fn switch(enabled: bool, action: Action) -> El {
    slot("notifications", Model::Switch(enabled), Some(action))
}

pub fn viewport(area: El) -> El {
    let rect = CANVAS.with_borrow_mut(|canvas| {
        canvas.clips = true;
        canvas
            .viewport
            .get_or_insert_with(|| Live::new([0.; 4]))
            .clone()
    });
    // Rune writes drawn rectangles after each scroll step, including inertial glides.
    // The deferred flush reads that frame once, without requesting a second layout.
    area.drawn_rect_into(&rect)
        .chain_scroll_offset(|_| CANVAS.with_borrow_mut(Canvas::schedule))
}

pub(super) fn with_draft(f: impl FnOnce(&Control)) {
    CANVAS.with_borrow(|canvas| {
        if canvas.generation == MOUNTED.get()
            && let Some(control) = canvas
                .slots
                .iter()
                .find(|slot| slot.visible && slot.key == "message")
                .and_then(|slot| slot.control.as_ref())
        {
            f(control);
        }
    });
}

pub fn keyboard_overlap() -> Option<f32> {
    let mut shown = None;
    with_draft(|control| shown = control.keyboard_overlap());
    shown
}

pub fn draft_matches(value: &str) -> bool {
    CANVAS.with_borrow(|canvas| {
        canvas.generation == MOUNTED.get()
            && canvas.slots.iter().any(|slot| {
                slot.visible
                    && slot.key == "message"
                    && slot
                        .control
                        .as_ref()
                        .is_some_and(|c| c.draft_matches(value))
            })
    })
}

pub fn focus_draft() {
    CANVAS.with_borrow_mut(|canvas| {
        canvas.focus_draft = true;
        canvas.schedule();
    })
}

pub fn blur() {
    DispatchQueue::main().exec_async(|| {
        if let Some(mtm) = MainThreadMarker::new()
            && let Some((window, _)) = host(mtm)
        {
            window.endEditing(true);
        }
    });
}
