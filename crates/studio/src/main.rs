#![forbid(unsafe_code)]
use meeseeks_studio::{Face, Finish, Mode, PALETTE, Portrait, Renderer};
use rune::{AppSpec, Color, Cx, El, Key, Phase, TextStyle, Tx, el, text};
use std::time::Duration;

const WAKE: rune::WakeKey = rune::WakeKey::new(1);
const SIZES: [f32; 5] = [164., 164., 164., 76., 32.];
struct Studio {
    finishes: [Finish; 2],
    faces: [Face; 10],
    compare: bool,
    light: bool,
    color: usize,
    now: f32,
    auto: bool,
    next: f32,
    group: usize,
    reduced: bool,
}
fn faces() -> [Face; 10] {
    std::array::from_fn(|i| {
        Face::new(match i % 5 {
            1 => Mode::Sleep,
            2 => Mode::Think,
            _ => Mode::Idle,
        })
    })
}
impl Studio {
    fn new() -> Self {
        Self {
            finishes: [Finish::Glass, Finish::Fluffy],
            faces: faces(),
            compare: false,
            light: false,
            color: 5,
            now: 0.,
            auto: true,
            next: 2.6,
            group: 1,
            reduced: false,
        }
    }
    fn pose(&mut self, angle: [f32; 2], closure: f32, wink: bool) {
        self.auto = false;
        for face in self.faces.iter_mut().step_by(5) {
            face.angle = angle;
            face.target = angle;
            face.lids[0].value = closure;
            face.lids[0].wink = wink;
            face.lids[1].value = if wink { 0. } else { closure };
        }
    }
    fn blink(&mut self, group: Option<usize>) {
        for (i, f) in self.faces.iter_mut().enumerate() {
            if (self.compare || i % 5 == 0)
                && group.is_none_or(|g| i / 5 == g)
                && f.mode != Mode::Sleep
                && f.idle()
            {
                f.press(None, false, self.now);
            }
        }
        self.next = self.now + 2.6;
    }
    fn poll(&mut self, t: f64, tx: &mut Tx) -> bool {
        let dt = t as f32 - self.now;
        self.now = t as f32;
        let auto = self.auto && !self.reduced;
        if auto && self.now >= self.next {
            self.blink(Some(self.group));
            self.group = 1 - self.group;
            self.next += 0.55 * (t as f32 * 17.).sin();
        }
        let mut changed = false;
        let mut moving = false;
        for f in &mut self.faces {
            let before = (f.angle, f.lids[0].value, f.lids[1].value);
            moving |= f.update(self.now, dt);
            changed |= before != (f.angle, f.lids[0].value, f.lids[1].value);
        }
        if moving {
            tx.wake_after_key(WAKE, Duration::ZERO);
        } else if auto {
            tx.wake_at_key(WAKE, f64::from(self.next));
        } else {
            tx.cancel_wake(WAKE);
        }
        changed
    }
}

fn rgb(hex: &str) -> Color {
    rune::color::hex(hex).unwrap()
}
fn label(t: &str, size: f32, weight: f32, color: Color) -> El {
    text(t.to_owned())
        .font(TextStyle::new(size, weight))
        .color(color)
}
fn pill(t: &'static str, w: f32, h: f32, ink: Color, bg: Color, action: fn(&mut Studio)) -> El {
    el().key(t)
        .role("button")
        .label(t)
        .focusable(true)
        .hit()
        .cursor(rune::Cursor::Pointer)
        .size(w, h)
        .radius(h * 0.5)
        .fill(bg)
        .hover_fill(bg.mix(ink, 0.08))
        .center()
        .child(label(t, 14., 540., ink))
        .on_press(action)
}
#[derive(Clone, Copy)]
struct Layout {
    left: f32,
    top: f32,
    scale: f32,
    compare: bool,
}
impl Layout {
    fn head(&self, i: usize) -> (f32, f32, f32) {
        let side = i / 5;
        let col = i % 5;
        let (x, y, w) = if self.compare {
            (
                [202., 388., 574., 722., 820.][col],
                263. + 185. * side as f32,
                SIZES[col],
            )
        } else {
            (222. + 420. * side as f32, 325., 362.)
        };
        (
            self.left + (x - w * 0.5) * self.scale,
            self.top + (y - w * 0.5) * self.scale,
            w * self.scale,
        )
    }
    fn track(self, s: &mut Studio, x: f32, y: f32) {
        if s.reduced {
            return;
        }
        for (i, f) in s.faces.iter_mut().enumerate() {
            if self.compare || i % 5 == 0 {
                let (l, t, w) = self.head(i);
                f.track((x - l) / w - 0.5, (y - t) / w - 0.55);
            }
        }
    }
}
fn character(s: &Studio, layout: Layout, i: usize) -> El {
    let (x, y, w) = layout.head(i);
    let f = &s.faces[i];
    // Play and Compare can both be on screen while Rune blends the two layouts.
    let mark = if layout.compare { i + 1 } else { 11 + i / 5 };
    let name = format!(
        "{} {}",
        s.finishes[i / 5].name(),
        if s.compare {
            ["Idle", "Sleeping", "Thinking", "76 pt", "32 pt"][i % 5]
        } else {
            "Play"
        }
    );
    el().key(name.clone())
        .label(name)
        .role("button")
        .focusable(true)
        .hit()
        .cursor(if f.dragging {
            rune::Cursor::Grabbing
        } else {
            rune::Cursor::Grab
        })
        .size(w, w)
        .absolute(x, y)
        .child(
            el().size(w, w)
                .effect(mark as u32)
                .effect_data([w, i as f32, 0., 0.]),
        )
        .on_key(move |s: &mut Studio, k, _| {
            let eye = match &k.key {
                Key::Left => Some(0),
                Key::Right => Some(1),
                Key::Enter => None,
                Key::Text(t) if t == " " => None,
                _ => return false,
            };
            if eye.is_none() || s.faces[i].mode != Mode::Sleep {
                s.faces[i].press(eye, false, s.now);
            }
            s.next = s.now + 2.6;
            true
        })
        .on_drag(move |s: &mut Studio, d, _| {
            let f = &mut s.faces[i];
            match d.phase {
                Phase::Down => {
                    let hit = if w >= 100. && f.mode != Mode::Sleep {
                        f.eyes(w).hit([d.x * 100. / w, d.y * 100. / w])
                    } else {
                        None
                    };
                    d.set_data_xy(f.angle);
                    f.press(hit, true, s.now);
                    s.next = s.now + 2.6;
                }
                Phase::Move => {
                    if !s.reduced
                        && f.mode != Mode::Sleep
                        && (f.dragging || d.dx.hypot(d.dy) >= 10.)
                    {
                        f.release(s.now);
                        f.dragging = true;
                        let [a, b] = d.data_xy();
                        f.target = [
                            (a + 1.96 * d.dx / w).clamp(-0.96, 0.96),
                            (b - 1.44 * d.dy / w).clamp(-0.55, 0.55),
                        ];
                    }
                }
                Phase::Up => {
                    f.dragging = false;
                    f.release(s.now);
                    if d.cancelled() {
                        f.track(0., 0.);
                    } else {
                        layout.track(s, x + d.x, y + d.y);
                    }
                }
            }
        })
}

fn view(s: &Studio, cx: &mut Cx<Studio>) -> El {
    let (width, height) = cx.window_size();
    let scale = ((width - 48.) / 864.)
        .min((height - 24.) / 606.)
        .clamp(0.55, 1.);
    let l = Layout {
        left: (width - 864. * scale) * 0.5,
        top: (height - 740. * scale) * 0.5,
        scale,
        compare: s.compare,
    };
    let (ink, muted, soft, sel, bg) = if s.light {
        ("#18191c", "#62646a", "#ebebed", "#ffffff", "#f7f7f9")
    } else {
        ("#f6f6f7", "#a3a4ab", "#252628", "#414244", "#161719")
    };
    let (ink, muted, soft, sel) = (rgb(ink), rgb(muted), rgb(soft), rgb(sel));
    let reduced = cx.system_reduced_motion();
    let mut page = el()
        .w_full()
        .h_full()
        .fill(rgb(bg))
        .hit()
        .hover_tracks_bounds()
        .key(if reduced { "reduced" } else { "animated" })
        .on_mount(move |s: &mut Studio, tx| {
            s.reduced = reduced;
            if reduced {
                s.faces = faces();
                tx.cancel_wake(WAKE);
            } else if s.auto {
                s.next = s.now + 2.6;
                tx.wake_at_key(WAKE, f64::from(s.next));
            }
        })
        .on_pointer_move_local(move |s: &mut Studio, p, _| {
            l.track(s, p.window_x, p.window_y);
        })
        .on_hover_change(|s: &mut Studio, inside, _| {
            if !inside {
                for f in &mut s.faces {
                    f.dragging = false;
                    f.release(s.now);
                    f.track(0., 0.);
                }
            }
        });
    let at = |item: El, x: f32, y: f32| item.absolute(l.left + x * scale, l.top + y * scale);
    let bar = if s.compare { 75. } else { 85. };
    page = page.child(at(
        el().size(160., 40.)
            .radius(20.)
            .fill(soft)
            .child(
                pill(
                    "Play",
                    60.,
                    32.,
                    if s.compare { muted } else { ink },
                    if s.compare { soft } else { sel },
                    |s| {
                        s.compare = false;
                        s.faces = faces()
                    },
                )
                .absolute(4., 4.),
            )
            .child(
                pill(
                    "Compare",
                    92.,
                    32.,
                    if s.compare { ink } else { muted },
                    if s.compare { sel } else { soft },
                    |s| {
                        s.compare = true;
                        s.faces = faces()
                    },
                )
                .absolute(64., 4.),
            ),
        0.,
        bar,
    ));
    let auto = s.auto && !reduced;
    let right = l.left + 864. * scale;
    let aw = if auto { 138. } else { 102. };
    page = page
        .child(
            pill("Blink", 62., 36., ink, soft, |s| s.blink(None))
                .absolute(right - aw - 72., l.top + bar * scale + 2.),
        )
        .child(
            pill(
                if reduced {
                    "Motion off"
                } else if auto {
                    "Pause auto blink"
                } else {
                    "Auto blink"
                },
                aw,
                36.,
                ink,
                soft,
                |s| {
                    if !s.reduced {
                        s.auto = !s.auto;
                        s.next = s.now + 2.6;
                    }
                },
            )
            .absolute(right - aw, l.top + bar * scale + 2.),
        );
    let line = || el().size(864. * scale, 1.).fill(ink.alpha(0.12));
    if s.compare {
        for (i, name) in ["Idle", "Sleeping", "Thinking", "76 pt", "32 pt"]
            .iter()
            .enumerate()
        {
            let (x, _, w) = l.head(i);
            page = page.child(
                el().size(86., 22.)
                    .center()
                    .absolute(x + w / 2. - 43., l.top + 141. * scale)
                    .child(label(name, 13., 500., muted)),
            );
        }
        page = page.child(at(line(), 0., 170.)).child(at(line(), 0., 355.));
    }
    for (i, finish) in s.finishes.iter().enumerate() {
        let (x, y, w) = l.head(i * 5);
        let txt = label(finish.name(), 16., 600., ink);
        page = page.child(if s.compare {
            txt.absolute(l.left, y + w * 0.5 - 10.)
        } else {
            el().size(w, 24.)
                .center()
                .child(txt)
                .absolute(x, y + w + 3.)
        });
        for j in 0..if s.compare { 5 } else { 1 } {
            page = page.child(character(s, l, i * 5 + j));
        }
    }
    let hint = if reduced {
        "Tap an eye to wink, or hold a face to close both eyes."
    } else if s.compare {
        "Move the pointer or drag a head to turn it. Tap a sleeping face to wake it."
    } else {
        "Move the pointer or drag a head to turn it. Tap an eye to wink, or hold a face to close both eyes."
    };
    let foot = if s.compare { 611. } else { 601. };
    page = page
        .child(at(
            el().size(864. * scale, 32.).center().child(label(
                hint,
                14. * scale.max(0.8),
                480.,
                muted,
            )),
            0.,
            foot - 52.,
        ))
        .child(at(line(), 0., foot));
    for (i, &(name, c)) in PALETTE.iter().enumerate() {
        let mut b = el()
            .key(name)
            .label(name)
            .role("button")
            .focusable(true)
            .hit()
            .cursor(rune::Cursor::Pointer)
            .hover_border(ink.alpha(0.45))
            .size(33., 33.)
            .radius(16.5)
            .center()
            .child(el().size(23., 23.).radius(11.5).fill(rgb(c)))
            .on_press(move |s: &mut Studio| s.color = i);
        if i == s.color {
            b = b.border(2., ink);
        }
        page = page.child(b.absolute(l.left + 36. * i as f32, l.top + foot * scale + 19.));
    }
    page.child(
        pill(
            if s.light {
                "Dark background"
            } else {
                "Light background"
            },
            148.,
            36.,
            ink,
            soft,
            |s| s.light = !s.light,
        )
        .absolute(right - 148., l.top + foot * scale + 18.),
    )
}
fn main() {
    rune::run_with(
        AppSpec {
            min_size: Some((660., 540.)),
            poll: Some(Studio::poll),
            scenes: &[
                ("still", |s| s.auto = false),
                ("flat", |s| {
                    s.auto = false;
                    s.finishes[0] = Finish::Flat;
                    s.faces.fill(Face::portrait(Mode::Idle));
                }),
                ("working", |s| {
                    s.auto = false;
                    s.faces.fill(Face::portrait(Mode::Work));
                }),
                ("compare", |s| {
                    s.compare = true;
                    s.auto = false
                }),
                ("turn", |s| s.pose([0.52, 0.08], 0., false)),
                ("tilt", |s| s.pose([0.96, 0.55], 0., false)),
                ("left", |s| s.pose([-0.76, -0.4], 0., false)),
                ("blink", |s| s.pose([0., 0.], 1., false)),
                ("half", |s| s.pose([0., 0.], 0.5, false)),
                ("wink", |s| s.pose([0., 0.], 1., true)),
                ("color", |s| {
                    s.auto = false;
                    s.color = 7;
                }),
            ],
            ..AppSpec::new("Meeseeks Studio", (960., 740.), Studio::new, view)
        },
        Renderer::new(|s: &Studio, data| {
            let i = data[1] as usize;
            Some(Portrait {
                face: s.faces[i].clone(),
                finish: s.finishes[i / 5],
                color: s.color,
            })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    fn runtime(reduced: bool) -> Runtime<Studio> {
        let mut rt = Runtime::new(
            Studio::new(),
            view,
            (960., 740.),
            Env {
                system_dark: true,
                scale: 1.,
            },
        );
        rt.poll = Some(Studio::poll);
        rt.set_system_reduced_motion(reduced);
        rt.frame(0.);
        rt
    }
    fn advance(rt: &mut Runtime<Studio>, frames: usize) {
        for _ in 0..frames {
            rt.frame(1. / 60.);
        }
    }
    #[test]
    fn automatic_blink_sleeps_between_frames() {
        let mut rt = runtime(false);
        advance(&mut rt, 60);
        assert!(rt.wake_deadline().unwrap() > 2.5);
        advance(&mut rt, 101);
        assert!(rt.state.faces[5].lids.iter().all(|l| l.value > 0.9));
        advance(&mut rt, 40);
        assert!(rt.state.faces.iter().all(Face::idle));
        assert!(rt.wake_deadline().unwrap() > 4.0);
    }
    #[test]
    fn reduced_motion_disables_auto_blink_before_first_input() {
        let mut rt = runtime(true);
        for _ in 0..190 {
            rt.frame(1. / 60.);
            assert!(rt.state.faces.iter().all(Face::idle));
        }
        assert!(rt.wake_deadline().is_none());
        rt.pointer_move(700., 230.);
        advance(&mut rt, 30);
        assert_eq!(rt.state.faces[0].angle, [0., 0.]);
    }
    #[test]
    fn pointer_wink_drag_and_cancel() {
        let mut rt = runtime(false);
        rt.pointer_down(716., 344.);
        advance(&mut rt, 18);
        let f = &rt.state.faces[5];
        assert_eq!([f.lids[0].value, f.lids[1].value], [0., 1.]);
        rt.pointer_move(432., 214.);
        advance(&mut rt, 40);
        assert!(rt.state.faces[5].angle[0] < -0.9);
        rt.cancel_pointer();
        advance(&mut rt, 45);
        assert!(rt.state.faces[5].idle());
        assert!(rt.state.faces[5].angle[0].abs() < 0.6);
    }
    #[test]
    fn keyboard_wink_and_blink_return_to_idle() {
        let mut rt = runtime(false);
        rt.state.auto = false;
        rt.pointer_down(270., 344.);
        rt.pointer_up(270., 344.);
        advance(&mut rt, 55);
        rt.key(rune::KeyEvent {
            key: Key::Left,
            mods: Default::default(),
        });
        advance(&mut rt, 7);
        let f = &rt.state.faces[0];
        assert_eq!([f.lids[0].value, f.lids[1].value], [1., 0.]);
        advance(&mut rt, 24);
        rt.key(rune::KeyEvent {
            key: Key::Text(" ".to_string()),
            mods: Default::default(),
        });
        advance(&mut rt, 6);
        assert!(rt.state.faces[0].lids.iter().all(|l| l.value == 1.));
        advance(&mut rt, 50);
        assert!(rt.wake_deadline().is_none());
    }
    #[test]
    fn compare_sleep_and_controls() {
        let mut rt = runtime(false);
        for name in ["Compare", "Light background", "Teal", "Pause auto blink"] {
            let (x, y) = rt.find(name).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            advance(&mut rt, 2);
        }
        assert!(rt.state.compare && rt.state.light && !rt.state.auto);
        assert_eq!(rt.state.color, 4);
        let (x, y) = rt.find("Glass Sleeping").unwrap();
        rt.pointer_down(x, y);
        advance(&mut rt, 12);
        assert_eq!(rt.state.faces[1].lids[0].value, 0.);
        rt.pointer_up(x, y);
        advance(&mut rt, 20);
        assert_eq!(rt.state.faces[1].lids[0].value, 1.);
    }
}
