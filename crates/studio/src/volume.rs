//! Glass distance texture from Open Bot Avatar's glass/renderer.ts.
//! The two sides share a field. A mirrored sample before z=0 keeps filtering continuous.
use crate::model::{HALF, Outline, RXY, RZ};

fn half(x: f32) -> u16 {
    // Match the original truncation, including flushed subnormals.
    let bits = x.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 255) as i32 - 112;
    sign | match exp {
        ..=0 => 0,
        31.. => 0x7c00,
        _ => (exp as u16) << 10 | ((bits >> 13) as u16 & 1023),
    }
}
fn bevel(body: &Outline, n: usize) -> Vec<f32> {
    let step = 89. / (n - 1) as f64;
    let sd: Vec<_> = (0..n * n)
        .map(|i| body.distance(5.5 + (i % n) as f64 * step, 13. + (i / n) as f64 * step) as f32)
        .collect();
    let mut smooth: Vec<_> = sd
        .iter()
        .map(|&d| d.clamp(0., (RXY * 1.08) as f32))
        .collect();
    let lap = 2. * (3.4 / step).max(1.4).powi(2);
    // In-place relaxation with fractional distances where a neighbor crosses the outline.
    for _ in 0..16 {
        for i in n..n * (n - 1) {
            let d = sd[i] as f64;
            if d <= 0. {
                continue;
            }
            let [l, r, u, b] = [i - 1, i + 1, i - n, i + n].map(|j| {
                if sd[j] > 0. {
                    1.
                } else {
                    (d / (d - sd[j] as f64)).max(0.15)
                }
            });
            let v = |j: usize| smooth[j] as f64;
            let sum =
                (v(i - 1) / l + v(i + 1) / r) / (l + r) + (v(i - n) / u + v(i + n) / b) / (u + b);
            let next = (d.min(RXY * 1.08) + lap * sum) / (1. + lap * (1. / (l * r) + 1. / (u * b)));
            smooth[i] = (v(i) + 1.25 * (next - v(i))) as f32;
        }
    }
    sd.into_iter()
        .zip(smooth)
        .map(|(d, s)| if d > 0. { s } else { d })
        .collect()
}

pub fn bake(body: &Outline, n: usize, depth: usize) -> Vec<u16> {
    let plane = n * n;
    let step = 30.5 / (depth - 2) as f64;
    let mut field = vec![0f32; plane * depth];
    for (i, d) in bevel(body, n).into_iter().enumerate() {
        let d = d as f64;
        let crown = d.max(0.) * 0.055;
        let side = (RXY - d) / RXY;
        let side = side.max(0.) + (0.28 - side.abs()).max(0.).powi(2) / (4. * 0.28);
        for k in 0..depth {
            let z = (k as f64 - 1.).abs() * step;
            let top = ((z - (HALF - RZ + crown)) / RZ).max(0.);
            field[k * plane + i] = ((1. - side.hypot(top)) * RZ) as f32;
        }
    }
    let mut tmp = vec![0.; field.len()];
    for _ in 0..3 {
        for (stride, count) in [(1, n), (n, n), (plane, depth)] {
            for (i, out) in tmp.iter_mut().enumerate() {
                let k = (i / stride) % count;
                let a = if stride == plane && k == 1 {
                    i + stride
                } else if k > 0 {
                    i - stride
                } else {
                    i
                };
                let b = if k + 1 < count { i + stride } else { i };
                *out = (0.13 * field[a] as f64 + 0.74 * field[i] as f64 + 0.13 * field[b] as f64)
                    as f32;
            }
            std::mem::swap(&mut field, &mut tmp);
        }
        field.copy_within(2 * plane..3 * plane, 0);
    }
    field.into_iter().map(half).collect()
}

#[test]
fn glass_fields_match_both_browser_resolutions() {
    for (n, z, expected) in [(48, 18, 2300525624), (104, 36, 2503201469)] {
        let values = bake(&Outline::new(), n, z);
        let fingerprint = values.iter().fold(2166136261u32, |hash, &v| {
            hash.wrapping_mul(16777619) ^ u32::from(v)
        });
        assert_eq!(fingerprint, expected);
    }
}
