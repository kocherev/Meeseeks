//! Flat underpaint for Glass. Choose the slice stack that faces the camera.
//! The Studio uses a single convex path, so each row has just two crossings.
use crate::model::{HALF, Outline, RXY, RZ};
use tiny_skia::{FillRule, Mask, PathBuilder, Transform};

pub struct Slices {
    front: Vec<Vec<[f32; 3]>>,
    side: Vec<Vec<[f32; 3]>>,
}
const STEP: f64 = 0.45;
const NX: usize = 184;
const NY: usize = 159;
fn x(i: usize) -> f64 {
    9. + STEP * i as f64
}
fn y(j: usize) -> f64 {
    22. + STEP * j as f64
}

impl Slices {
    pub fn new(body: &Outline) -> Self {
        let grid: Vec<_> = (0..NY)
            .map(|j| std::array::from_fn::<_, NX, _>(|i| body.distance(x(i), y(j))))
            .collect();
        let mut front = vec![
            body.points()
                .iter()
                .map(|&[x, y]| [x as f32, y as f32, 0.])
                .collect(),
        ];
        for k in 0..14 {
            let angle = k as f64 * std::f64::consts::FRAC_PI_2 / 14.;
            let z = (HALF - RZ + RZ * angle.sin()) as f32;
            let inset = RXY * (1. - angle.cos());
            let mut left = Vec::new();
            let mut right = Vec::new();
            for (j, row) in grid.iter().enumerate() {
                let Some(l) = row.iter().position(|d| *d > inset) else {
                    continue;
                };
                let r = row.iter().rposition(|d| *d > inset).unwrap();
                let crossing = |a: usize, b: usize| {
                    (x(a) + (x(b) - x(a)) * (row[a] - inset) / (row[a] - row[b])) as f32
                };
                left.push([crossing(l, l - 1), y(j) as f32, z]);
                right.push([crossing(r, r + 1), y(j) as f32, z]);
            }
            for (j, step) in [(1isize, 1isize), (NY as isize - 2, -1)] {
                let mut j = j;
                while grid[j as usize].iter().all(|d| *d <= inset) {
                    j += step;
                }
                let a = j as usize;
                let b = (j - step) as usize;
                let level = |k: usize| grid[k][91] - inset;
                let yy = y(a) + (y(b) - y(a)) * level(a) / (level(a) - level(b));
                let tip = [50., yy as f32, z];
                if step > 0 {
                    right.insert(0, tip);
                } else {
                    right.push(tip);
                }
            }
            right.extend(left.into_iter().rev());
            front.push(right.iter().map(|&[x, y, z]| [x, y, -z]).collect());
            front.push(right);
        }
        let mut side = Vec::new();
        for i in (1..NX - 1).step_by(4) {
            let d: Vec<_> = grid
                .iter()
                .map(|row| {
                    row[i - 1..(i + 3).min(NX)]
                        .iter()
                        .copied()
                        .fold(f64::NEG_INFINITY, f64::max)
                })
                .collect();
            let Some(a) = d.iter().position(|v| *v > 0.) else {
                continue;
            };
            let b = d.iter().rposition(|v| *v > 0.).unwrap();
            let edge = |j: usize, k: usize| {
                [
                    x(i) as f32,
                    (y(j) + (y(k) - y(j)) * d[j] / (d[j] - d[k])) as f32,
                    (RZ - HALF) as f32,
                ]
            };
            let mut points = vec![edge(a, a - 1)];
            points.extend(
                (a..=b).map(|j| [x(i) as f32, y(j) as f32, -crate::model::height(d[j]) as f32]),
            );
            points.push(edge(b, b + 1));
            points.extend_from_within(..);
            let mid = points.len() / 2;
            points[mid..].reverse();
            for p in &mut points[mid..] {
                p[2] = -p[2];
            }
            side.push(points);
        }
        Self { front, side }
    }
    pub fn mask(&self, [sy, cy, sp, cp]: [f32; 4], size: u32) -> Mask {
        let mut mask = Mask::new(size, size).unwrap();
        let mut path = PathBuilder::new();
        let stack = if cy.abs() >= sy.abs() {
            &self.front
        } else {
            &self.side
        };
        for slice in stack {
            for (i, &[x, y, z]) in slice.iter().enumerate() {
                let u = 63. + cy * (x - 50.) + sy * z;
                let v = 63. + cp * (y - 57.5) + sp * (sy * (x - 50.) - cy * z);
                if i == 0 {
                    path.move_to(u, v);
                } else {
                    path.line_to(u, v);
                }
            }
            path.close();
        }
        let s = size as f32 / 126.;
        mask.fill_path(
            &path.finish().unwrap(),
            FillRule::Winding,
            true,
            Transform::from_scale(s, s),
        );
        mask
    }
}
