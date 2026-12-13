#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Idle,
    Think,
    Sleep,
    Listen,
    Work,
    View,
    Reply,
    Concern,
}

#[derive(Default, Clone)]
pub struct Lid {
    pub value: f32,
    pub wink: bool,
    held: bool,
    start: Option<f32>,
    from: f32,
    end: f32,
}

fn ease(x: f32) -> f32 {
    x * x * (3. - 2. * x)
}

impl Lid {
    fn close(&self) -> f32 {
        if self.wink { 0.088 } else { 0.070 }
    }
    fn press(&mut self, held: bool, t: f32, wink: bool) {
        self.wink = wink;
        self.held = held;
        self.from = self.value;
        self.start = Some(t);
        self.end = t + self.close() + if wink { 0.042 } else { 0.034 };
    }
    fn update(&mut self, t: f32, rest: f32) -> bool {
        let Some(start) = self.start else {
            return false;
        };
        let target = 1. - rest;
        if t < start + self.close() {
            self.value = self.from + (target - self.from) * ease((t - start) / self.close());
        } else if self.held || t < self.end {
            self.value = target;
            return !self.held;
        } else {
            let x = ((t - self.end) / if self.wink { 0.154 } else { 0.116 }).min(1.);
            self.value = target + (rest - target) * ease(x);
            if x >= 1. {
                self.start = None;
            }
        }
        self.start.is_some()
    }
}

#[derive(Clone)]
pub struct Face {
    pub(crate) placement: Option<[f32; 3]>,
    pub mode: Mode,
    pub angle: [f32; 2],
    pub target: [f32; 2],
    pub lids: [Lid; 2],
    pub dragging: bool,
}

impl Face {
    pub fn new(mode: Mode) -> Self {
        let angle = if mode == Mode::Think {
            [0.17, 0.12]
        } else {
            [0.; 2]
        };
        Self {
            placement: None,
            mode,
            angle,
            target: angle,
            lids: std::array::from_fn(|_| Lid {
                value: f32::from(mode == Mode::Sleep),
                ..Lid::default()
            }),
            dragging: false,
        }
    }
    pub fn track(&mut self, x: f32, y: f32) {
        if self.dragging || self.mode == Mode::Sleep {
            return;
        }
        let d = x.hypot(y).hypot(0.48);
        let focus = f32::from(self.mode == Mode::Think);
        self.target = [focus * 0.17 + 0.59 * x / d, focus * 0.12 - 0.4 * y / d];
    }
    pub fn press(&mut self, eye: Option<usize>, held: bool, now: f32) {
        for (i, lid) in self.lids.iter_mut().enumerate() {
            if eye.is_none_or(|side| side == i) {
                lid.press(held, now, eye.is_some());
            }
        }
    }
    pub fn idle(&self) -> bool {
        self.lids.iter().all(|l| l.start.is_none()) && !self.dragging
    }
    pub fn release(&mut self, now: f32) {
        for l in &mut self.lids {
            if l.held {
                l.held = false;
                l.end = l.end.max(now);
            }
        }
    }
    pub fn update(&mut self, t: f32, dt: f32) -> bool {
        let mut moving = false;
        let rate = 1. - (-dt.min(0.045) / 0.104).exp();
        for (x, target) in self.angle.iter_mut().zip(self.target) {
            if (*x - target).abs() < 0.001 {
                *x = target;
            } else {
                *x += (target - *x) * rate;
                moving = true;
            }
        }
        for l in &mut self.lids {
            moving |= l.update(t, f32::from(self.mode == Mode::Sleep));
        }
        moving
    }
    pub fn eyes(&self, size: f32) -> Eyes {
        let [yaw, pitch] = self.angle;
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        // The cross-section has depth even at full closure. Reserve a visible
        // strip of head colour between the projected silhouettes at every scale.
        let rx = cy.hypot(2.9 * sy / 6.15);
        let [x, y, scale] = self
            .placement
            .unwrap_or([50. + 2.4 * sy, 57.5 - 1.8 * sp, 1.]);
        let gap = (175. / (size * scale)).max(2.1);
        Eyes {
            rx,
            ry: cp.hypot(2.9 * cy * sp / 10.5),
            spacing: (7. * cy).max(6.15 * rx + gap * 0.5),
            shear: sp * sy,
            origin: [sy * 26.65, -2.389815 * cp - 26.65 * cy * sp],
            pivot: [x, y],
            scale,
            roll: yaw * 6_f32.to_radians(),
        }
    }
}

pub struct Eyes {
    scale: f32,
    pub rx: f32,
    pub ry: f32,
    pub spacing: f32,
    pub shear: f32,
    pub origin: [f32; 2],
    pub pivot: [f32; 2],
    pub roll: f32,
}
impl Eyes {
    pub fn center(&self, side: usize) -> [f32; 2] {
        let sign = if side == 0 { -1. } else { 1. };
        let x = (self.origin[0] + sign * self.spacing) * self.scale;
        let y = (self.origin[1] + sign * 7. * self.shear) * self.scale;
        let (s, c) = self.roll.sin_cos();
        [self.pivot[0] + x * c - y * s, self.pivot[1] + y * c + x * s]
    }
    pub fn hit(&self, p: [f32; 2]) -> Option<usize> {
        let (s, c) = self.roll.sin_cos();
        (0..2).find(|&side| {
            let [x, y] = self.center(side);
            let (dx, dy) = ((p[0] - x) / self.scale, (p[1] - y) / self.scale);
            let u = (c * dx + s * dy) / self.rx;
            let v = (c * dy - s * dx - u * self.shear) / self.ry;
            u.abs() < 5.9 && v.abs() < 11.
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wink_holds_and_reopens_without_moving_the_other_eye() {
        let mut f = Face::new(Mode::Idle);
        f.press(Some(0), true, 0.);
        f.update(0.044, 0.044);
        assert!((f.lids[0].value - 0.5).abs() < 0.01);
        assert_eq!(f.lids[1].value, 0.);
        f.update(0.8, 0.03);
        assert_eq!(f.lids[0].value, 1.);
        f.release(0.8);
        f.update(0.98, 0.03);
        assert_eq!(f.lids[0].value, 0.);
    }
    #[test]
    fn interrupted_blink_is_continuous_and_sleep_returns_to_closed() {
        let mut f = Face::new(Mode::Sleep);
        f.press(None, false, 0.);
        f.update(0.04, 0.04);
        let old = f.lids[0].value;
        assert!(old > 0. && old < 1.);
        f.press(None, false, 0.04);
        f.update(0.04, 0.);
        assert_eq!(old, f.lids[0].value);
        f.update(0.12, 0.04);
        assert_eq!(f.lids[1].value, 0.);
        assert!(!f.update(0.5, 0.04));
        assert_eq!(f.lids[1].value, 1.);
    }
    #[test]
    fn gap_and_hit_targets_track_the_rotating_head() {
        for size in [32., 76., 164., 362.] {
            for i in -12..=12 {
                for j in -5..=5 {
                    let mut f = Face::new(Mode::Idle);
                    f.angle = [i as f32 * 0.08, j as f32 * 0.11];
                    let e = f.eyes(size);
                    assert!(e.spacing * 2. - 12.3 * e.rx >= (175.0_f32 / size).max(2.1) - 0.001);
                    for side in 0..2 {
                        let center = e.center(side);
                        assert_eq!(e.hit(center), Some(side));
                    }
                }
            }
        }
    }
}

#[test]
fn raised_eye_plane_follows_inflated_face() {
    let mut f = Face::new(Mode::Idle);
    f.angle = [0.96, 0.55];
    let e = f.eyes(362.);
    let [x, y] = e.origin;
    assert!((x - 26.65 * 0.96_f32.sin()).abs() < 1e-4);
    assert!((y + 2.389815 * 0.55_f32.cos() + 26.65 * 0.96_f32.cos() * 0.55_f32.sin()).abs() < 1e-4);
}
