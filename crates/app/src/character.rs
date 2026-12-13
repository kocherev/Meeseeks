//! Original gallery bodies and live Studio expressions. See avatars/README.md.
mod live;
use crate::settings::Appearance;
pub use live::{Blink, Portraits, poll};
use meeseeks_studio::Mode;
use rune::{Beat, El, Image, ImageCache, Sequence, el};
use soft_glass::Theme;

include!("../avatars/catalog.rs");

// Face pivot and scale in the original 100-unit view box. Fit the expression to
// the solid part of each shape, clear of handles, ears and the narrow stems.
fn placement(character: usize) -> [f32; 3] {
    match CHARACTERS[character] {
        "Chad" => [49., 51., 1.16],
        "Controller" => [49., 46.5, 0.92],
        "Barbell" => [47.5, 50., 0.7],
        "Mug" => [40., 53., 0.99],
        "Lightbulb" => [49., 40., 1.],
        "Chat" => [49., 45., 1.06],
        "Sprout" => [49., 69., 0.73],
        "Watering Can" => [45., 63., 0.87],
        "Book" => [49., 53., 0.98],
        "Brain" => [49., 50., 1.04],
        "Bull" => [49., 58., 0.97],
        "Bunny" => [49., 63., 0.9],
        "Camera" => [49., 57., 1.],
        "Cat" => [49., 42., 0.74],
        "Cloud" => [49., 56., 0.94],
        "Egg" => [49., 55., 1.08],
        "Ghost" => [49., 49., 1.],
        "Magnifier" => [41., 43., 0.93],
        "Paint Brush" => [42., 63., 0.78],
        "Palette" => [56., 51., 0.94],
        "Rocket" => [46.5, 48., 0.79],
        "Shield" => [49., 49., 1.],
        "Star" => [49., 53., 0.8],
        "Witch Hat" => [48., 51., 0.77],
        _ => unreachable!("Every gallery body needs a face placement"),
    }
}

fn focused(mode: Mode) -> bool {
    matches!(mode, Mode::Think | Mode::Work | Mode::Reply)
}

// Each entry is one socket-free WebP. Rune owns decoding and the mip chain.
fn frame(look: Appearance, mood: Mode) -> (usize, &'static [u8]) {
    let bytes = PACKS[look.character];
    let slot = (look.material * COLORS.len() + look.color) * 2 + usize::from(focused(mood));
    let offset =
        |n: usize| u32::from_le_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap()) as usize;
    (slot, &bytes[offset(slot)..offset(slot + 1)])
}

pub(super) fn body(cache: &ImageCache, look: Appearance, mood: Mode) -> Image {
    let (slot, bytes) = frame(look, mood);
    let mut key = [0; 32];
    key[..8].copy_from_slice(b"avatar02");
    key[8..10].copy_from_slice(&[look.character as u8, slot as u8]);
    cache.load_keyed(key, bytes)
}

fn headless() -> bool {
    cfg!(feature = "preview") && rune::is_headless()
}

#[derive(Default)]
pub struct Gallery {
    ready: Option<Appearance>,
    pending: Option<Appearance>,
    bodies: Vec<Image>,
    sidebar: Vec<Image>,
}

// Sidebar characters can use colors and poses outside the current set of picker tiles.
pub fn prepare_sidebar(s: &mut crate::chat::Chat) {
    if let Some(cache) = s.images.as_ref().filter(|_| !headless()) {
        s.gallery.sidebar = crate::roster::bots(s)
            .filter_map(|id| {
                let look = s.appearance_for(id);
                (!look.meeseeks()).then(|| body(cache, look, id.mood(s)))
            })
            .collect();
    }
}

impl Gallery {
    pub fn visible(&self, cache: Option<&ImageCache>, selected: Appearance) -> Option<Appearance> {
        if cache.is_none() || headless() {
            Some(selected)
        } else {
            self.ready
        }
    }

    fn poll(&mut self, target: Option<(&ImageCache, Appearance)>) -> bool {
        let Some((cache, look)) = target.filter(|_| !headless()) else {
            if !self.bodies.is_empty() || !self.sidebar.is_empty() {
                *self = Self::default();
            }
            return false;
        };
        let current = self.pending.or(self.ready);
        if current.is_none_or(|c| (c.material, c.color) != (look.material, look.color)) {
            // A second tap supersedes the pending finish. Keep the last complete grid on screen.
            self.pending = Some(look);
            self.bodies = (0..CHARACTERS.len())
                .map(|character| body(cache, Appearance { character, ..look }, Mode::Idle))
                .collect();
        }
        // Rune's cache keeps weak references. Hold the decoded bodies through the view commit.
        if self.pending.is_some() && self.bodies.iter().chain(&self.sidebar).all(Image::is_ready) {
            self.ready = self.pending.take();
            return true;
        }
        false
    }
}

pub fn avatar(
    look: Appearance,
    cache: Option<&ImageCache>,
    mood: Mode,
    key: &str,
    side: f32,
    theme: Theme,
) -> El {
    let mut face = el().size(side, side).key(key).a11y_hidden();
    if !look.meeseeks() {
        let image = match cache {
            Some(cache) => body(cache, look, mood),
            None => {
                thread_local! {
                    static PREVIEW: ImageCache = ImageCache::new(std::sync::Arc::new(|| {}));
                }
                PREVIEW.with(|c| body(c, look, mood))
            }
        };
        // Only a single-frame capture or a cache without a waker needs to wait.
        if cache.is_none() || headless() {
            let _ = image.wait();
        }
        face = face.pixels(image.pixels());
    }
    face = face.child(live::avatar(
        el().size(side, side),
        look,
        mood,
        theme.reduced_motion,
    ));
    if !focused(mood) || theme.reduced_motion {
        return face;
    }
    const TILT: &[Beat] = &[
        Beat::new(0.),
        Beat::new(0.55).rotate(-0.09).translate(0., -1.4),
        Beat::new(1.3).rotate(-0.07).translate(0., -1.),
        Beat::new(2.2),
        Beat::new(3.6),
    ];
    const WORK: &[Beat] = &[
        Beat::new(0.),
        Beat::new(0.35).rotate(0.052).translate(0., 0.65),
        Beat::new(0.72).rotate(0.018).translate(0., -0.4),
        Beat::new(1.04).rotate(0.04).translate(0., 0.38),
        Beat::new(1.44),
    ];
    let beats = if mood == Mode::Work { WORK } else { TILT };
    face.sequence(Sequence::new(beats).fps(24.).repeating())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meeseeks_studio::Face;
    use std::{collections::HashSet, sync::Arc};

    #[test]
    fn every_color_and_finish_has_distinct_idle_and_focus_bodies() {
        assert_eq!(
            MATERIALS,
            meeseeks_studio::Finish::ALL.map(meeseeks_studio::Finish::name)
        );
        assert_eq!(COLORS, meeseeks_studio::PALETTE);
        assert_eq!(PACKS.len(), CHARACTERS.len());
        let mut frames = HashSet::new();
        for character in 0..CHARACTERS.len() {
            for material in 0..MATERIALS.len() {
                for color in 0..COLORS.len() {
                    let look = Appearance {
                        character,
                        material,
                        color,
                    };
                    for mode in [Mode::Idle, Mode::Think] {
                        let (_, bytes) = frame(look, mode);
                        assert_eq!(&bytes[..4], b"RIFF");
                        assert_eq!(&bytes[8..12], b"WEBP");
                        assert_eq!(
                            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8,
                            bytes.len()
                        );
                        assert!(frames.insert(bytes), "duplicate {look:?} {mode:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn live_eyes_stay_on_the_body_from_header_to_settings() {
        let cache = ImageCache::new(Arc::new(|| {}));
        for (character, name) in CHARACTERS.iter().enumerate() {
            let look = Appearance {
                character,
                material: 1,
                color: 5,
            };
            let idle = body(&cache, look, Mode::Idle);
            let focus = body(&cache, look, Mode::Think);
            assert_ne!(idle.id(), focus.id());
            for mode in Mode::ALL {
                let image = if focused(mode) { &focus } else { &idle };
                assert_eq!(image.id(), body(&cache, look, mode).id());
                assert_eq!(image.wait().unwrap(), [240, 240]);
                assert_eq!(image.frame_count(), 1);
                let (w, h, rgba) = image.pixels().to_rgba().unwrap();
                let face = Face::on_body(mode, placement(character));
                for width in [28., 76.] {
                    let eyes = face.eyes(width);
                    for side in 0..2 {
                        let [x, y] = eyes.center(side);
                        let px = (x * w as f32 / 100.) as usize;
                        let py = (y * h as f32 / 100.) as usize;
                        let i = (py * w as usize + px) * 4;
                        assert!(
                            rgba[i + 3] > 240 && rgba[i + 2] > 170,
                            "{name} {mode:?} {width} {side}"
                        );
                    }
                }
            }
        }
    }
}
