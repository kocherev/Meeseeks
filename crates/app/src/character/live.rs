use crate::{chat::Chat, settings::Appearance};
use meeseeks_studio::{Face, Mode, Portrait, Renderer};
use rune::{Compositor, El, Frame, Tx, WakeKey};
use std::time::Duration;

const WAKE: WakeKey = WakeKey::new(1);
const REST: f64 = 4.49;

pub struct Blink {
    due: f64,
    face: Face,
}

pub fn poll(s: &mut Chat, now: f64, tx: &mut Tx) -> bool {
    #[cfg(feature = "preview")]
    let changed = crate::preview::poll(s, now, tx);
    #[cfg(not(feature = "preview"))]
    let changed = false;
    let Some(blink) = &mut s.blink else {
        return changed;
    };
    if now < blink.due {
        return changed;
    }
    if blink.face.idle() {
        blink.face.press(None, false, 0.);
    }
    if blink.face.update((now - blink.due) as f32, 0.) {
        tx.wake_after_key(WAKE, Duration::ZERO);
    } else {
        blink.due = now + REST;
        tx.wake_at_key(WAKE, blink.due);
    }
    true
}

pub fn avatar(face: El, look: Appearance, focused: bool, sleeping: bool, still: bool) -> El {
    face.effect(1).effect_data([
        look.color as f32,
        f32::from(look.material == 0),
        if sleeping { -1. } else { f32::from(focused) },
        f32::from(!sleeping && !still),
    ])
}

pub struct Portraits(Renderer<Chat>);

impl Portraits {
    pub fn new() -> Self {
        Self(Renderer::new(|s: &Chat, [color, fur, mood, animate]| {
            let mode = if mood < 0. {
                Mode::Sleep
            } else if mood > 0. {
                Mode::Think
            } else {
                Mode::Idle
            };
            let mut face = Face::new(mode);
            if animate > 0.
                && let Some(blink) = &s.blink
            {
                face.lids = blink.face.lids.clone();
            }
            Portrait {
                face,
                color: color as usize,
                fluffy: fur > 0.,
            }
        }))
    }
}

impl Compositor<Chat> for Portraits {
    fn release_gpu(&mut self) {
        self.0.release_gpu();
    }
    fn render(&mut self, f: &mut Frame<'_, Chat>) {
        if sync_blink(f.rt) {
            // Rune commits the queued timer change on the next frame.
            f.request_redraw();
        }
        self.0.render(f);
    }
}

fn sync_blink(rt: &mut rune::Runtime<Chat>) -> bool {
    // One clock covers the header, welcome screen and roster. A clipped or
    // removed portrait must not leave the display waking up to blink.
    let active = rt.effect_slots().any(|slot| slot.data[3] > 0.);
    if active != rt.state.blink.is_some() {
        rt.update_if(|s, tx| {
            s.blink = if active {
                let due = tx.clock() + REST;
                tx.wake_at_key(WAKE, due);
                Some(Blink {
                    due,
                    face: Face::new(Mode::Idle),
                })
            } else {
                tx.cancel_wake(WAKE);
                None
            };
            false
        });
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{session::Snapshot, view::view};
    use rune::{Env, Runtime};

    #[test]
    fn only_visible_animated_portraits_keep_a_blink_deadline() {
        let mut chat = Chat::default();
        chat.apply(Snapshot {
            paired: true,
            connected: true,
            ..Snapshot::default()
        });
        let mut rt = Runtime::new(chat, view, (393., 852.), Env::new(false, 2.));
        rt.poll = Some(poll);
        rt.frame(0.);
        assert!(sync_blink(&mut rt));
        rt.frame(0.);
        assert!(!sync_blink(&mut rt));
        assert!(rt.wake_deadline().is_some());
        for _ in 0..275 {
            rt.frame(1. / 60.);
        }
        let blink = rt.state.blink.as_ref().unwrap();
        assert!(blink.face.lids.iter().all(|l| l.value > 0.9));
        for _ in 0..15 {
            rt.frame(1. / 60.);
        }
        assert!(rt.state.blink.as_ref().unwrap().face.idle());
        rt.set_system_reduced_motion(true);
        rt.frame(0.);
        assert!(sync_blink(&mut rt));
        rt.frame(0.);
        assert!(!sync_blink(&mut rt));
        assert!(rt.state.blink.is_none());
        assert!(rt.wake_deadline().is_none());
    }
}
