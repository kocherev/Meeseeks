//! Reuse the same expressions on the sculpted head and painted gallery bodies.
use crate::{Face, Mode};

impl Face {
    pub fn portrait(mode: Mode) -> Self {
        Self::pose(mode, None)
    }

    /// Place the live expression over a body already painted by Rune.
    /// The pivot (x, y) and face scale use the body's 100-unit view box.
    pub fn on_body(mode: Mode, placement: [f32; 3]) -> Self {
        Self::pose(mode, Some(placement))
    }

    fn pose(mode: Mode, placement: Option<[f32; 3]>) -> Self {
        let [yaw, pitch] = match mode {
            Mode::Idle => [0.30, 0.02],
            Mode::Listen => [0.23, -0.08],
            Mode::Think => [0.20, 0.10],
            Mode::Work => [0.26, -0.09],
            Mode::View => [0.35, -0.15],
            Mode::Reply => [0.21, 0.04],
            Mode::Concern => [0.23, -0.05],
            Mode::Sleep => [0.25, -0.13],
        };
        // The gallery bodies are painted with the camera slightly above the face.
        let angle = [yaw, pitch + if placement.is_some() { 0.18 } else { 0. }];
        Self {
            angle,
            target: angle,
            placement,
            ..Self::new(mode)
        }
    }
}

impl Mode {
    pub const ALL: [Self; 8] = [
        Self::Idle,
        Self::Think,
        Self::Sleep,
        Self::Listen,
        Self::Work,
        Self::View,
        Self::Reply,
        Self::Concern,
    ];

    // Width, opening, smile depth and tilt. A zero width uses the original sculpted smile.
    pub(crate) fn mouth(self) -> [f32; 4] {
        match self {
            Self::Idle | Self::Think => [0.; 4],
            Self::Listen => [9., 1.65, 2.8, 0.],
            Self::Work => [7.6, 1.5, 3.1, -0.12],
            Self::View => [3.8, 3.4, 0., 0.],
            Self::Reply => [11., 5.6, 3., -0.9],
            Self::Concern => [7., 1.6, -2.4, 0.],
            Self::Sleep => [6., 1.45, 1.8, 0.],
        }
    }
}

#[derive(Default)]
pub(crate) struct Working {
    since: Option<f64>,
}

impl Working {
    pub fn sweep(&mut self, active: bool, now: f64) -> f32 {
        if !active {
            self.since = None;
            return 0.;
        }
        let age = now - *self.since.get_or_insert(now);
        let t = (age % 7.2 - 0.38) / 1.16;
        if !(0.0..1.0).contains(&t) {
            return 0.;
        }
        (t * t * (3. - 2. * t)) as f32
    }
}

#[test]
fn working_settles_between_sweeps_and_restarts_after_a_pause() {
    let mut work = Working::default();
    assert_eq!(work.sweep(true, 9.), 0.);
    assert!((work.sweep(true, 9.96) - 0.5).abs() < 0.01);
    assert_eq!(work.sweep(true, 11.), 0.);
    assert!((work.sweep(true, 17.16) - 0.5).abs() < 0.01);
    assert_eq!(work.sweep(false, 17.2), 0.);
    assert_eq!(work.sweep(true, 17.21), 0.);
}
