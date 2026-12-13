//! Rasterize the Studio's vector crest and eye-local nap only once.
use crate::model::Random;
use tiny_skia::*;
fn color(hex: u32) -> Color {
    let [r, g, b, a] = hex.to_be_bytes();
    Color::from_rgba8(r, g, b, a)
}
fn stops(colors: &[(f32, u32)]) -> Vec<GradientStop> {
    colors
        .iter()
        .map(|&(t, c)| GradientStop::new(t, color(c)))
        .collect()
}
fn linear([x, y, u, v]: [f32; 4], colors: &[(f32, u32)]) -> Shader<'static> {
    LinearGradient::new(
        Point::from_xy(x, y),
        Point::from_xy(u, v),
        stops(colors),
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap()
}
fn radial(x: f32, y: f32, r: f32, end: f32, colors: &[(f32, u32)]) -> Shader<'static> {
    RadialGradient::new(
        Point::from_xy(x, y),
        r,
        Point::from_xy(0., 0.),
        end,
        stops(colors),
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap()
}
fn fill(img: &mut Pixmap, p: &Path, shader: Shader, tx: Transform, blend_mode: BlendMode) {
    img.fill_path(
        p,
        &Paint {
            shader,
            blend_mode,
            ..Paint::default()
        },
        FillRule::Winding,
        tx,
        None,
    );
}

fn crest_transform() -> Transform {
    Transform::from_row(12., 0., 0., 12., 192., 240.)
}
fn halo(img: &mut Pixmap, [x, y, w, h, a]: [f32; 5], c: u32, mask: Option<&Mask>) {
    let tx = crest_transform()
        .pre_translate(x, y)
        .pre_rotate(a.to_degrees())
        .pre_scale(w, h);
    let paint = Paint {
        shader: radial(0., 0., 0., 1., &[(0., c), (1., 0xff9d2000)]),
        ..Paint::default()
    };
    img.fill_rect(Rect::from_xywh(-1., -1., 2., 2.).unwrap(), &paint, tx, mask);
}
fn lobe(
    img: &mut Pixmap,
    p: Path,
    axis: [f32; 4],
    colors: &[(f32, u32)],
    lights: &[([f32; 5], u32)],
) {
    fill(
        img,
        &p,
        linear(axis, colors),
        crest_transform(),
        BlendMode::SourceOver,
    );
    let mut mask = Mask::new(img.width(), img.height()).unwrap();
    mask.fill_path(&p, FillRule::Winding, true, crest_transform());
    for &(shape, c) in lights {
        halo(img, shape, c, Some(&mask));
    }
}
pub fn crest() -> Pixmap {
    let mut img = Pixmap::new(384, 300).unwrap();
    halo(&mut img, [0., 0.65, 9., 3.5, 0.], 0x3e2109a3, None);
    halo(&mut img, [0., 0., 7.1, 2.25, 0.], 0xff7e00ee, None);
    let side = &[
        (0., 0xfff0bdff),
        (0.12, 0xffb048ff),
        (0.35, 0xff7200ff),
        (0.63, 0xff8e00ff),
        (0.9, 0xffce22ff),
        (1., 0xff8300ff),
    ];
    let mut p = PathBuilder::new();
    p.move_to(-1., 0.);
    p.cubic_to(-6., 0.45, -6.6, -8.4, -12.45, -8.9);
    p.quad_to(-13.5, -9., -12.55, -10.12);
    p.cubic_to(-9.75, -13.4, -5.5, -11.52, -3.2, -8.05);
    p.line_to(0.3, -0.6);
    p.close();
    lobe(
        &mut img,
        p.finish().unwrap(),
        [-6.9, -12.5, -11.4, -7.2],
        side,
        &[
            ([-10.4, -11.02, 3.6, 1.4, -0.42], 0xfffbe1ff),
            ([-4.5, -5., 4.3, 8., -0.36], 0xd53a00d4),
        ],
    );
    let mut p = PathBuilder::new();
    p.move_to(0.35, 0.);
    p.cubic_to(3.4, -7.5, 5.1, -12.05, 9.02, -11.99);
    p.cubic_to(10.8, -11.98, 12.5, -11., 13.07, -9.92);
    p.quad_to(13.48, -9.14, 12.58, -9.06);
    p.cubic_to(7.9, -8.47, 6.02, -0.18, 2.13, 0.02);
    p.close();
    lobe(
        &mut img,
        p.finish().unwrap(),
        [6.7, -12.4, 11.6, -6.1],
        side,
        &[
            ([10.3, -11.67, 3., 1., 0.32], 0xfff0bcff),
            ([4., -5.2, 3.6, 7.1, 0.4], 0xdc4000e0),
        ],
    );
    let mut p = PathBuilder::new();
    p.move_to(-1.32, -0.12);
    p.cubic_to(-3.3, -2.23, -4.21, -7.64, -3.29, -11.67);
    p.cubic_to(-2.38, -15.58, 0.7, -18.74, 4.11, -18.85);
    p.quad_to(5.5, -18.94, 4.86, -17.6);
    p.cubic_to(3.21, -13.7, 4.34, -5.16, 1.49, -0.54);
    p.quad_to(0.45, 0.83, -1.32, -0.12);
    p.close();
    lobe(
        &mut img,
        p.finish().unwrap(),
        [-3.97, -9.76, 4.39, -8.5],
        &[
            (0., 0xffeabdff),
            (0.08, 0xffb03bff),
            (0.24, 0xfc6a00ff),
            (0.52, 0xff8800ff),
            (0.85, 0xffbd08ff),
            (1., 0xff7900ff),
        ],
        &[
            ([0.5, -16.68, 6.2, 2.2, -0.69], 0xfff2c9ff),
            ([-1.36, -15.15, 2.25, 0.48, -0.97], 0xfff8dfff),
            ([0.28, -1.36, 3., 7., 0.05], 0xfd5700ee),
        ],
    );
    halo(&mut img, [0.2, 0.18, 4.2, 1.35, 0.], 0xff8a00c2, None);
    img
}

fn capsule(w: f32, h: f32) -> Path {
    let mut p = PathBuilder::new();
    let r = 0.5522848 * w;
    let y = h - w;
    p.move_to(0., -h);
    p.cubic_to(r, -h, w, -y - r, w, -y);
    p.line_to(w, y);
    p.cubic_to(w, y + r, r, h, 0., h);
    p.cubic_to(-r, h, -w, y + r, -w, y);
    p.line_to(-w, -y);
    p.cubic_to(-w, -y - r, -r, -h, 0., -h);
    p.close();
    p.finish().unwrap()
}
fn nap(img: &mut Pixmap, tx: Transform, side: u32, h: f32) {
    let mut rng = Random(9839 + side);
    let mut random = || rng.sample() as f32;
    for _ in 0..10000 {
        let x = (random() - 0.5) * 12.3;
        let y = (random() - 0.5) * 2. * h;
        let radius = x.hypot((y.abs() - h + 6.15).max(0.));
        if radius > 6.15 {
            continue;
        }
        let edge = radius > 5.8;
        let angle = (y * 0.35 + 2.3).atan2(x * 0.62 - 1.6) + (random() - 0.5) * 1.62;
        let len = if edge {
            0.18 + random() * 0.37
        } else {
            0.32 + random() * 0.95
        };
        let (dx, dy) = (len * angle.cos(), len * angle.sin());
        let wave = (random() - 0.5) * 0.48;
        let mut paint = Paint::default();
        paint.set_color(color(if edge {
            0xfff9e87a
        } else if random() < 0.56 {
            0xffffff38
        } else {
            0x8b6d5211
        }));
        let stroke = Stroke {
            width: 0.038 + random() * 0.085,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        let mut p = PathBuilder::new();
        p.move_to(x, y);
        p.quad_to(
            x + dx * 0.54 - dy * wave,
            y + dy * 0.45 + dx * wave,
            x + dx,
            y + dy,
        );
        img.stroke_path(&p.finish().unwrap(), &paint, &stroke, tx, None);
    }
}
pub fn eyes() -> Pixmap {
    let mut img = Pixmap::new(3 * 192, 2 * 288).unwrap();
    for fluffy in [false, true] {
        for (i, h) in [10.5f32, 10.5, 7.75].into_iter().enumerate() {
            let tx = Transform::from_row(
                12.,
                0.,
                0.,
                12.,
                96. + i as f32 * 192.,
                if fluffy { 432. } else { 144. },
            );
            let p = capsule(6.15, h);
            let end = if fluffy { 0xdfd7c8ff } else { 0xe9e1d4ff };
            fill(
                &mut img,
                &p,
                radial(
                    -2.5,
                    -h * 0.48,
                    0.,
                    h + 0.5,
                    &[(0., 0xffffffff), (0.65, 0xfff8ebff), (1., end)],
                ),
                tx,
                BlendMode::SourceOver,
            );
            let rect = PathBuilder::from_rect(Rect::from_xywh(-8., -12., 16., 24.).unwrap());
            let axis = [-6.15, 0., 6.15, 0.];
            if fluffy {
                nap(&mut img, tx, i as u32 % 2, h);
                let edge = linear(
                    axis,
                    &[
                        (0., 0x79654b39),
                        (0.12, 0xad927005),
                        (0.36, 0xfffefb32),
                        (0.65, 0xf9dbb10a),
                        (0.88, 0xb8927015),
                        (1., 0x725e4b54),
                    ],
                );
                fill(&mut img, &rect, edge, tx, BlendMode::SourceAtop);
                let falloff = radial(
                    -1.,
                    -h * 0.26,
                    2.,
                    h + 0.6,
                    &[(0., 0xb0926a00), (0.6, 0xb0926a00), (1., 0x634d303d)],
                );
                fill(&mut img, &rect, falloff, tx, BlendMode::SourceAtop);
            } else {
                let edge = linear(
                    axis,
                    &[
                        (0., 0x70637836),
                        (0.18, 0xfffcf200),
                        (0.76, 0xfbe1bc00),
                        (1., 0xb987572b),
                    ],
                );
                fill(&mut img, &rect, edge, tx, BlendMode::SourceAtop);
                fill(
                    &mut img,
                    &capsule(0.825, 1.575),
                    Shader::SolidColor(color(0xffffffec)),
                    tx.pre_translate(-2.875, -h * 0.66 + 1.575),
                    BlendMode::SourceAtop,
                );
            }
        }
    }
    img
}
