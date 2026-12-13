use crate::{
    chat::{Chat, Page},
    settings::Appearance,
};
use meeseeks_studio::{Face, Finish, Mode, Portrait, Renderer};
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
    let gallery = s
        .images
        .as_ref()
        .filter(|_| matches!(s.page, Page::Settings | Page::SignOut))
        .map(|cache| (cache, s.appearance()));
    let changed = s.gallery.poll(gallery) || changed;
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

pub fn avatar(face: El, look: Appearance, mode: Mode, still: bool) -> El {
    face.effect(1).effect_data([
        look.character as f32,
        (look.material * super::COLORS.len() + look.color) as f32,
        mode as u8 as f32,
        f32::from(mode != Mode::Sleep && !still),
    ])
}

pub struct Portraits(Renderer<Chat>);

impl Portraits {
    pub fn new() -> Self {
        Self(Renderer::new(
            |s: &Chat, [character, finish, mood, animate]| {
                let mode = Mode::ALL[mood as usize];
                let look = Appearance {
                    character: character as usize,
                    material: finish as usize / super::COLORS.len(),
                    color: finish as usize % super::COLORS.len(),
                };
                let mut face = if look.meeseeks() {
                    Face::portrait(mode)
                } else {
                    // The image can finish decoding between paints, without rebuilding the view.
                    if let Some(cache) = &s.images
                        && super::body(cache, look, mode).size().is_none()
                    {
                        return None;
                    }
                    Face::on_body(mode, super::placement(look.character))
                };
                if animate > 0.
                    && let Some(blink) = &s.blink
                {
                    face.lids = blink.face.lids.clone();
                }
                Some(Portrait {
                    face,
                    color: look.color,
                    finish: Finish::ALL[look.material],
                })
            },
        ))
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
        for look in [Appearance::default(), Appearance::load("Chad\nGlass\nTeal")] {
            check_blink(look);
        }
    }

    #[test]
    fn reducing_motion_keeps_the_working_face_and_stops_animation() {
        use meeseeks_device::{Activity, Agent};
        let mut chat = Chat::default();
        chat.apply(Snapshot {
            paired: true,
            connected: true,
            busy_agents: vec![Agent::Chad],
            activity: Some(vec![(Agent::Chad, Activity::Doing)]),
            ..Snapshot::default()
        });
        let mut rt = Runtime::new(chat, view, (393., 852.), Env::new(false, 2.));
        for reduced in [false, true, false] {
            rt.set_system_reduced_motion(reduced);
            rt.frame(0.05);
            let slot = rt.effect_slots().next().expect("chat portrait");
            assert_eq!(slot.data[2], Mode::Work as u8 as f32);
            assert_eq!(slot.data[3], f32::from(!reduced));
            assert_eq!(rt.reduced_motion, reduced);
        }
    }

    fn check_blink(look: Appearance) {
        let mut chat = Chat::default();
        chat.looks.insert(chat.latest.agent, look);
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
