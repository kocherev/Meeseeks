//! Native UIKit controls live alongside the Rune canvas, at the positions Rune laid out.
#[cfg(target_os = "ios")]
mod attachments;
#[cfg(target_os = "ios")]
mod controls;
#[cfg(any(target_os = "ios", test))]
mod dictation;
#[cfg(target_os = "ios")]
mod native;
#[cfg(target_os = "ios")]
pub use native::*;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Default)]
struct Edits(Arc<AtomicUsize>);

impl Edits {
    fn queue(&self) -> Pending {
        self.0.fetch_add(1, Ordering::Relaxed);
        Pending(Arc::clone(&self.0))
    }

    fn can_restore(&self, composing: bool) -> bool {
        !composing && self.0.load(Ordering::Relaxed) == 0
    }
}

struct Pending(Arc<AtomicUsize>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

const TAP: f64 = 44.;
#[cfg(target_os = "ios")]
const RIM: f64 = 4.;

// Rounding a system font to a physical pixel can add a fraction of a point.
fn draft_height(measured: f32, line: f32, compact: bool) -> f32 {
    let first = (line.ceil() + 8.).max(TAP as f32);
    if measured <= first + 1. || !measured.is_finite() {
        first
    } else if compact {
        measured.ceil().min(72.).max(first)
    } else {
        let lines = (measured.ceil() - first + line.ceil()).max(2. * line.ceil());
        (lines + 10. + TAP as f32).min(152.).max(first + TAP as f32)
    }
}

fn valid(frame: [f32; 4]) -> bool {
    frame.into_iter().all(f32::is_finite) && frame[2] > 0. && frame[3] > 0.
}

fn visible_range(top: f64, height: f64, [start, end]: [f64; 2]) -> Option<[f64; 2]> {
    let y = start.max(top);
    let bottom = end.min(top + height);
    (bottom > y).then_some([y, bottom - y])
}

#[cfg(test)]
mod tests {
    use super::{Edits, draft_height, valid, visible_range};

    #[test]
    fn defer_an_unmeasured_or_invalid_anchor() {
        assert!(!valid([0.; 4]));
        assert!(!valid([0., 8., 44., -1.]));
        assert!(!valid([f32::NAN, 6., 44., 44.]));
        assert!(!valid([1., 6., 44., f32::INFINITY]));
        assert!(valid([8., -5., 44., 44.]));
    }

    #[test]
    fn native_keystrokes_and_unfinished_composition_win_over_an_old_snapshot() {
        let edits = Edits::default();
        let first = edits.queue();
        let latest = edits.queue();
        assert!(!edits.can_restore(false));
        drop(first);
        assert!(!edits.can_restore(false));
        drop(latest);
        assert!(!edits.can_restore(true));
        assert!(edits.can_restore(false));
    }

    #[test]
    fn a_scrolling_control_never_intercepts_taps_in_the_header_or_keyboard() {
        let viewport = [62., 322.];
        assert_eq!(visible_range(10., 52., viewport), None);
        assert_eq!(visible_range(33., 52., viewport), Some([62., 23.]));
        assert_eq!(visible_range(70., 52., viewport), Some([70., 52.]));
        assert_eq!(visible_range(300., 52., viewport), Some([300., 22.]));
        assert_eq!(visible_range(322., 52., viewport), None);
    }

    #[test]
    fn a_long_native_draft_scrolls_instead_of_pushing_the_thread_offscreen() {
        assert_eq!(draft_height(0., 21., false), 44.);
        assert_eq!(draft_height(44.1, 21., false), 44.);
        assert_eq!(draft_height(65., 21., false), 96.);
        assert_eq!(draft_height(72.2, 21., false), 104.);
        assert_eq!(draft_height(86., 21., false), 117.);
        assert_eq!(draft_height(106.5, 21., false), 138.);
        assert_eq!(draft_height(8_000., 21., false), 152.);
        assert_eq!(draft_height(8_000., 21., true), 72.);
        assert_eq!(draft_height(f32::NAN, 21., true), 44.);
    }

    #[test]
    fn dynamic_type_preserves_at_least_one_line_without_waiting_for_a_resize() {
        assert_eq!(draft_height(44., 47.5, false), 56.);
        assert_eq!(draft_height(1_000., 76., true), 84.);
    }
}
