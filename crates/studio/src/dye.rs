//! Open Bot Avatar color.ts and fluffy/dye.ts. Lower chroma before clipping highlights.
fn lab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    ]
}
fn linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn srgb(v: f64) -> u8 {
    let s = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    };
    (255. * s).round() as u8
}
fn gamut(light: f64, a: f64, b: f64) -> [u8; 3] {
    let rgb = |factor: f64| {
        let l = (light + factor * (0.3963377774 * a + 0.2158037573 * b)).powi(3);
        let m = (light - factor * (0.1055613458 * a + 0.0638541728 * b)).powi(3);
        let s = (light - factor * (0.0894841775 * a + 1.291485548 * b)).powi(3);
        [
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
        ]
    };
    let fits = |f| rgb(f).into_iter().all(|x| (-1e-4..=1.0001).contains(&x));
    if fits(1.) {
        return rgb(1.).map(srgb);
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.;
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    rgb(lo).map(srgb)
}
fn shoulder(d: f64, room: f64) -> f64 {
    let knee = room / 2.;
    if d <= knee {
        d
    } else {
        room - knee * ((knee - d) / knee).exp()
    }
}
fn smooth(min: f64, max: f64, x: f64) -> f64 {
    let t = ((x - min) / (max - min)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
pub fn ramp(rgb: [u8; 3]) -> [[u8; 4]; 96] {
    let color = rgb.map(|v| v as f64 / 255.);
    let [light, a, b] = lab(color.map(linear));
    let yellow = (1. - smooth(22., 32., (b.atan2(a).to_degrees() - 90.).abs()))
        * smooth(0.025, 0.085, a.hypot(b))
        * smooth(0.54, 0.75, light);
    let value = color.into_iter().fold(0., f64::max);
    let dye = color.map(|v| v / value);
    let weak = dye.into_iter().fold(1., f64::min);
    let peak = lab(dye.map(|v| linear(v + (1. - v) * (0.16 + 0.84 * (v - weak)))))[0];
    let mid = light.min(peak - 0.025).max(0.16);
    std::array::from_fn(|i| {
        let delta = 0.82 * (((i as f64 + 0.5) * 2.4 / 96.).cbrt() - 1.);
        let l = if delta < 0. {
            mid - shoulder(-delta, mid)
        } else {
            mid + shoulder(delta, peak - mid)
        };
        let scale = (l / mid).min(1.) * (mid / light).min(1.);
        let [r, g, b] = gamut(l, a * scale, b * scale);
        [r, g, b, (255. * yellow).round() as u8]
    })
}

#[test]
fn palette_matches_browser_dye() {
    assert_eq!(ramp([0, 154, 252])[40], [4, 155, 253, 0]);
    assert_eq!(ramp([248, 160, 28])[72], [255, 209, 159, 255]);
}
