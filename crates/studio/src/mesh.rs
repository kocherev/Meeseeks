//! Surface nets and area-weighted scatter from Open Bot Avatar's fluffy/mesh.ts.
mod lod;
use crate::model::{HALF, Outline, RXY, RZ, Random};
const STEP: f64 = 1.05;
const PAD: f64 = 3. * STEP;
const START: [f64; 3] = [10. - PAD, 23. - PAD, -HALF - PAD];
pub struct Mesh {
    pub surfaces: [Surface; 3],
    pub roots: Vec<[f32; 8]>,
}
pub struct Surface {
    pub vertices: Vec<[f32; 6]>,
    pub indices: Vec<u32>,
}
fn length([x, y, z]: [f64; 3]) -> f64 {
    x.hypot(y).hypot(z)
}

impl Mesh {
    pub fn new(body: &Outline) -> Self {
        let [nx, ny, nz] =
            [80., 69., 2. * HALF].map(|v| ((v + 2. * PAD) / STEP).ceil() as usize + 1);
        let plane = nx * ny;
        let strides = [1, nx, plane];
        let mut field = vec![0.; plane * nz];
        for j in 0..ny {
            for i in 0..nx {
                let sd = body.distance(START[0] + i as f64 * STEP, START[1] + j as f64 * STEP);
                let side = ((RXY - sd) / RXY).max(0.);
                for k in 0..nz {
                    let z = (START[2] + k as f64 * STEP).abs();
                    let top = ((z - HALF + RZ) / RZ).max(0.);
                    field[i + j * nx + k * plane] = ((1. - side.hypot(top)) * RZ) as f32;
                }
            }
        }
        let mut ids = vec![u32::MAX; field.len()];
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut turns = Vec::new();
        let corners = [
            0,
            1,
            nx,
            nx + 1,
            plane,
            plane + 1,
            plane + nx,
            plane + nx + 1,
        ];
        let value = |i: usize| field[i] as f64;
        for k in 1..nz - 2 {
            for j in 1..ny - 2 {
                for i in 1..nx - 2 {
                    let cell = i + j * nx + k * plane;
                    let inside = value(cell) > 0.;
                    if corners.iter().all(|c| (value(cell + c) > 0.) == inside) {
                        continue;
                    }
                    let mut sum = [0.; 3];
                    let mut gradient = [0.; 3];
                    let mut count = 0.;
                    for (c, off) in corners.into_iter().enumerate() {
                        let a = cell + off;
                        for (axis, stride) in strides.into_iter().enumerate() {
                            let b = a + stride;
                            if c & (1 << axis) != 0 || (value(a) > 0.) == (value(b) > 0.) {
                                continue;
                            }
                            let t = value(a) / (value(a) - value(b));
                            for (l, s) in strides.into_iter().enumerate() {
                                sum[l] += ((c >> l) & 1) as f64 + if l == axis { t } else { 0. };
                                gradient[l] += (value(a - s) - value(a + s)) * (1. - t)
                                    + (value(b - s) - value(b + s)) * t;
                            }
                            count += 1.;
                        }
                    }
                    let id = vertices.len() as u32;
                    ids[cell] = id;
                    let norm = length(gradient);
                    vertices.push(std::array::from_fn(|l| {
                        if l < 3 {
                            START[l] + ([i, j, k][l] as f64 + sum[l] / count) * STEP
                        } else {
                            gradient[l - 3] / norm
                        }
                    }));
                    for axis in 0..3 {
                        if (value(cell + strides[axis]) > 0.) == inside {
                            continue;
                        }
                        let u = strides[(axis + 1) % 3];
                        let v = strides[(axis + 2) % 3];
                        let [p, q, r] = [ids[cell - u], ids[cell - u - v], ids[cell - v]];
                        if !inside {
                            turns.push(indices.len());
                        }
                        indices.extend([id, p, q, id, q, r]);
                    }
                }
            }
        }
        // Changing winding first would put the same seeded roots at different locations.
        let roots = scatter(&vertices, &indices);
        for i in turns {
            indices.swap(i + 1, i + 2);
            indices.swap(i + 4, i + 5);
        }
        let grid = lod::Grid {
            field: &field,
            shape: [nx, ny, nz],
        };
        let [small, medium] = [3., 2.].map(|cell| {
            let (vertices, indices) = grid.merge(&vertices, &indices, cell);
            Surface { vertices, indices }
        });
        let full = Surface {
            vertices: vertices.into_iter().map(|v| v.map(|x| x as f32)).collect(),
            indices,
        };
        Self {
            surfaces: [small, medium, full],
            roots,
        }
    }
}
fn scatter(vertices: &[[f64; 6]], indices: &[u32]) -> Vec<[f32; 8]> {
    let mut rng = Random(51821);
    let mut passes: [Vec<_>; 8] = std::array::from_fn(|_| Vec::new());
    let mut total = 0;
    for tri in indices.as_chunks::<3>().0 {
        let [a, b, c] = [0, 1, 2].map(|i| vertices[tri[i] as usize]);
        let area = 0.5
            * length(std::array::from_fn(|i| {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                (b[j] - a[j]) * (c[k] - a[k]) - (b[k] - a[k]) * (c[j] - a[j])
            }));
        for _ in 0..(area * 3.3 + rng.sample()) as usize {
            let u = rng.sample().sqrt();
            let v = u * rng.sample();
            passes[total % 8].push(std::array::from_fn(|i| {
                if i < 6 {
                    ((1. - u) * a[i] + (u - v) * b[i] + v * c[i]) as f32
                } else {
                    rng.sample() as f32
                }
            }));
            total += 1;
        }
    }
    passes.concat()
}
#[test]
fn matches_upstream_mesh_and_seed_order() {
    let mesh = Mesh::new(&Outline::new());
    assert_eq!(
        mesh.surfaces
            .each_ref()
            .map(|s| (s.vertices.len(), s.indices.len())),
        [(2330, 14094), (4851, 29349), (19822, 118920)]
    );
    assert_eq!(mesh.roots.len(), 51780);
    assert_eq!(
        mesh.roots[0],
        [
            46.394627,
            39.162075,
            -24.081322,
            -0.026407013,
            -0.27368796,
            -0.9614283,
            0.8929647,
            0.33202115
        ]
    );
    assert_eq!(mesh.roots.last().unwrap()[6..], [0.96069014, 0.9894565]);
}
