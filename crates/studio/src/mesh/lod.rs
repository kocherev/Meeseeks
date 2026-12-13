//! Keep the original roots, but merge like-facing vertices at preview scales.
//! The two slope corrections project the mean of each group back to the surface.
use super::{START, STEP, length};
use std::collections::{HashMap, HashSet};

pub struct Grid<'a> {
    pub field: &'a [f32],
    pub shape: [usize; 3],
}
impl Grid<'_> {
    fn at(&self, point: [f64; 3]) -> f64 {
        let [nx, ny, _] = self.shape;
        let [x, y, z] = std::array::from_fn(|i| {
            ((point[i] - START[i]) / STEP).clamp(0., self.shape[i] as f64 - 1.001)
        });
        let offset = x as usize + nx * (y as usize + ny * z as usize);
        let row = |i| {
            self.field[offset + i] as f64 * (1. - x.fract())
                + self.field[offset + i + 1] as f64 * x.fract()
        };
        let plane = |i| row(i) * (1. - y.fract()) + row(i + nx) * y.fract();
        plane(0) * (1. - z.fract()) + plane(nx * ny) * z.fract()
    }
    pub fn merge(
        &self,
        vertices: &[[f64; 6]],
        indices: &[u32],
        cell: f64,
    ) -> (Vec<[f32; 6]>, Vec<u32>) {
        let mut groups = HashMap::new();
        let mut sums: Vec<([f64; 6], f64)> = Vec::new();
        let mut ids = Vec::with_capacity(vertices.len());
        for v in vertices {
            let axis = (3..6)
                .reduce(|a, b| if v[a].abs() >= v[b].abs() { a } else { b })
                .unwrap();
            let bins = [0, 1, 2].map(|i| ((v[i] - START[i]) / cell).floor() as i32);
            let id = *groups.entry((bins, axis, v[axis] > 0.)).or_insert_with(|| {
                sums.push(([0.; 6], 0.));
                sums.len() - 1
            });
            for (sum, value) in sums[id].0.iter_mut().zip(v) {
                *sum += value;
            }
            sums[id].1 += 1.;
            ids.push(id as u32);
        }
        let merged = sums
            .into_iter()
            .map(|([x, y, z, a, b, c], count)| {
                let norm = length([a, b, c]);
                let n = [a, b, c].map(|d| d / norm);
                let mut p = [x, y, z].map(|d| d / count);
                for _ in 0..2 {
                    let move_out = |amount: f64| std::array::from_fn(|i| p[i] + n[i] * amount);
                    let slope =
                        (self.at(move_out(-STEP / 2.)) - self.at(move_out(STEP / 2.))) / STEP;
                    if slope < 0.3 {
                        break;
                    }
                    p = move_out((self.at(p) / slope).clamp(-cell / 2., cell / 2.));
                }
                [p[0], p[1], p[2], n[0], n[1], n[2]].map(|d| d as f32)
            })
            .collect();
        let mut seen = HashSet::new();
        let mut tris = Vec::new();
        for t in indices.as_chunks::<3>().0 {
            let tri = [0, 1, 2].map(|i| ids[t[i] as usize]);
            let mut key = tri;
            key.sort_unstable();
            if key[0] != key[1] && key[1] != key[2] && seen.insert(key) {
                tris.extend(tri);
            }
        }
        (merged, tris)
    }
}
