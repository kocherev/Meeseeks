//! Open Bot Avatar 0.5.2, specialized to Studio's single inflated path at depth 10.
//! See LICENSE-open-bot-avatar. Model coordinates are in the 100-unit view box.
pub const HALF: f64 = 25.;
pub const RXY: f64 = 22.5;
pub const RZ: f64 = 21.25;

pub struct Outline(Vec<[f64; 2]>);
impl Outline {
    pub fn points(&self) -> &[[f64; 2]] {
        &self.0
    }
    pub fn new() -> Self {
        // The four cubics and subdivision counts from meeseeks.json and path.ts.
        let mut points = vec![[50., 23.]];
        for (b, c, d, n) in [
            ([72., 23.], [90., 36.], [90., 57.], 28),
            ([90., 76.], [72., 92.], [50., 92.], 27),
            ([28., 92.], [10., 76.], [10., 57.], 27),
            ([10., 36.], [28., 23.], [50., 23.], 28),
        ] {
            let a = *points.last().unwrap();
            for i in 1..=n {
                let t = i as f64 / n as f64;
                let s = 1. - t;
                points.push(std::array::from_fn(|k| {
                    s * s * s * a[k]
                        + 3. * s * s * t * b[k]
                        + 3. * s * t * t * c[k]
                        + t * t * t * d[k]
                }));
            }
        }
        Self(points)
    }
    pub fn distance(&self, x: f64, y: f64) -> f64 {
        let mut d = f64::INFINITY;
        let mut inside = true;
        for pair in self.0.windows(2) {
            let [a, b] = pair[0];
            let dx = pair[1][0] - a;
            let dy = pair[1][1] - b;
            let (u, v) = (x - a, y - b);
            // This outline is convex and clockwise in screen coordinates.
            inside &= dx * v >= dy * u;
            let t = ((u * dx + v * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
            d = d.min((u - t * dx).powi(2) + (v - t * dy).powi(2));
        }
        if inside { d.sqrt() } else { -d.sqrt() }
    }
    pub fn height(&self, x: f64, y: f64) -> f64 {
        height(self.distance(x, y))
    }
}
pub fn height(d: f64) -> f64 {
    if d < 0. {
        return 0.;
    }
    HALF - RZ + RZ * (1. - (1. - d / RXY).max(0.).powi(2)).sqrt()
}

pub struct Random(pub u32);
impl Random {
    pub fn sample(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        self.0 as f64 / 4294967296.
    }
}
#[test]
fn anchors_match_prepared_volume() {
    let body = Outline::new();
    for (x, y, z) in [
        (50., 26.5, 15.131251581718358),
        (53.65, 70.91, 24.93933611734986),
        (43., 55.110185, 25.),
        (57., 55.110185, 25.),
        (50., 15., 0.),
    ] {
        assert!(
            (body.height(x, y) - z).abs() < 1e-8,
            "{}",
            body.height(x, y)
        );
    }
}
