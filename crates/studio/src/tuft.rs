//! Studio's three curved locks. Keep model-space fibers across poses, sort after rotation.
use crate::model::{Outline, Random};
use std::f64::consts::{PI, TAU};

pub const WIDTH: usize = 264;
pub const HEIGHT: usize = 216;
type Point = [f64; 3];

struct Hair {
    points: Vec<Point>,
    a: f64,
    b: f64,
    offset: f64,
    stray: bool,
}
pub struct Tuft(Vec<Hair>);

impl Tuft {
    pub fn new(body: &Outline) -> Self {
        let mut hairs = Vec::new();
        for (root, middle, tip, width) in [
            ([49., 27., 13.], [44., 13., 12.], [36.4, 15., 11.], 3.55),
            ([51., 27., 13.], [56., 13., 12.], [63.4, 15., 11.], 3.55),
            ([50., 27., 14.], [48., 13., 15.], [54.8, 6.8, 9.], 4.1),
        ] {
            let mut rng = Random((379. + tip[0] * 31.) as u32);
            for i in 0..320 {
                let theta = rng.sample() * TAU;
                let stray = i % 4 == 0;
                let r = rng.sample().sqrt() * if stray { 1.2 } else { 1. };
                let (a, b) = (r * theta.cos(), r * theta.sin());
                let phase = rng.sample() * (628. / 100.);
                let end = 0.80 + 0.19 * rng.sample() + if stray { 0.07 } else { 0. };
                let start = 0.025 + 0.087 * rng.sample();
                let spread = if stray { 1.28 } else { 0.57 };
                let offset = rng.sample() - 0.5;
                let mut points = Vec::with_capacity(15);
                for j in 0..=14 {
                    let t = start + (end - start) * j as f64 / 14.;
                    let s = 1. - t;
                    let [x, y, z] = std::array::from_fn(|k| {
                        s * s * root[k] + 2. * s * t * middle[k] + t * t * tip[k]
                    });
                    let [dx, dy] =
                        [0, 1].map(|k| s * (middle[k] - root[k]) + t * (tip[k] - middle[k]));
                    let radius = width * (0.53 + 0.55 * (PI * t).sin()) * (1. - t.powi(4));
                    let wave =
                        spread * (0.21 * (15. * t + phase).sin() + 0.16 * (rng.sample() - 0.5));
                    let u = (a * radius + wave) / dx.hypot(dy);
                    let px = x - dy * u + offset * spread * 2. * t;
                    let py = y + dx * u + offset * spread * 1.8 * t;
                    let pz = z + radius * b + wave;
                    if pz >= body.height(px, py) + 0.65 + offset {
                        points.push([px, py, pz]);
                    }
                }
                if points.len() >= 2 {
                    hairs.push(Hair {
                        points,
                        a,
                        b,
                        offset,
                        stray,
                    });
                }
            }
        }
        Self(hairs)
    }
    pub fn paint(&self, view: [f32; 4]) -> Vec<[u8; 4]> {
        let [sy, cy, sp, cp] = view.map(f64::from);
        let mut order: Vec<_> = self
            .0
            .iter()
            .map(|hair| {
                let [x, y, z] = hair.points[hair.points.len() / 2];
                (sp * y + cp * (-sy * x + cy * z), hair)
            })
            .collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let project = |[x, y, z]: Point| {
            [
                6. * (22. + cy * (x - 50.) + sy * (z - 13.)),
                6. * (26. + cp * (y - 25.) + sp * (sy * (x - 50.) - cy * (z - 13.))),
            ]
        };
        let mut tile = vec![[0; 4]; WIDTH * HEIGHT];
        for (_, h) in order {
            let light = 22. * (h.b * cy - h.a * sy) - 21. * h.a + 45. * h.offset;
            let mut last = project(h.points[0]);
            for (j, &point) in h.points.iter().enumerate().skip(1) {
                let next = project(point);
                let [dx, dy] = [next[0] - last[0], next[1] - last[1]];
                let steps = dx.abs().max(dy.abs()).ceil().max(1.) as usize;
                let t = j as f64 / (h.points.len() - 1) as f64;
                let rgb = [
                    (166. + 248. * t + light).min(255.),
                    (47. + 98. * t + 39. * t.powi(3) + light).min(255.),
                    (5. + 110. * t.powi(4) + light * 0.65).max(1.),
                ];
                let alpha = if h.stray { 0.5 } else { 0.9 } * (t * 5.).min(1.);
                for k in 0..steps {
                    let x = last[0] + k as f64 * dx / steps as f64;
                    let y = last[1] + k as f64 * dy / steps as f64;
                    if !(0.0..(WIDTH - 1) as f64).contains(&x)
                        || !(0.0..(HEIGHT - 1) as f64).contains(&y)
                    {
                        continue;
                    }
                    let index = y as usize * WIDTH + x as usize;
                    let (u, v) = (x.fract(), y.fract());
                    for (off, w) in [
                        (0, (1. - u) * (1. - v)),
                        (1, u * (1. - v)),
                        (WIDTH, (1. - u) * v),
                        (WIDTH + 1, u * v),
                    ] {
                        let pixel = &mut tile[index + off];
                        let a = alpha * w;
                        let old = pixel[3] as f64 * (1. - a) / 255.;
                        let sum = old + a;
                        if sum < 0.001 {
                            continue;
                        }
                        for c in 0..3 {
                            pixel[c] = ((rgb[c] * a + pixel[c] as f64 * old) / sum).round() as u8;
                        }
                        pixel[3] = (255. * sum).round() as u8;
                    }
                }
                last = next;
            }
        }
        for p in &mut tile {
            for c in 0..3 {
                p[c] = ((p[c] as u16 * p[3] as u16 + 127) / 255) as u8;
            }
        }
        tile
    }
}
