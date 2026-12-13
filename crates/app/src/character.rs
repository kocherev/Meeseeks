//! Live Meeseeks and the bundled gallery. See avatars/README.md.
mod live;
use crate::settings::Appearance;
pub use live::{Blink, Portraits, poll};
use rune::{AnimationControl, Beat, El, Image, ImageCache, ImageLimits, Sequence, el};
use soft_glass::{MascotState, Theme};

include!("../avatars/catalog.rs");

// Each built-in pack starts with little-endian byte offsets and a final end offset.
// Lookup borrows a single WebP, keeping the rest of the catalog out of the image cache.
pub(crate) fn clip(look: Appearance, focused: bool) -> &'static [u8] {
    let bytes = PACKS[look.character];
    let slot = (look.material * COLORS.len() + look.color) * 2 + usize::from(focused);
    let offset =
        |n: usize| u32::from_le_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap()) as usize;
    &bytes[offset(slot)..offset(slot + 1)]
}

fn load_image(cache: &ImageCache, look: Appearance, focused: bool, still: bool) -> Image {
    // A stable asset key avoids copying and hashing the WebP again on each chat update.
    let mut key = [0; 32];
    key[..8].copy_from_slice(b"avatar01");
    key[8..12].copy_from_slice(&[
        look.character as u8,
        look.material as u8,
        look.color as u8,
        focused as u8,
    ]);
    cache.load_keyed_with_limits(
        key,
        clip(look, focused),
        ImageLimits::new().with_first_frame_only(still),
    )
}

pub fn avatar(
    look: Appearance,
    cache: Option<&ImageCache>,
    mood: MascotState,
    key: &str,
    large: bool,
    theme: Theme,
) -> El {
    let side = if large { 76. } else { 32. };
    let focused = matches!(mood, MascotState::Thinking | MascotState::Talking);
    let sleeping = matches!(mood, MascotState::Sleeping);
    let face = el().size(side, side).key(key).a11y_hidden();
    let face = if look.live() {
        live::avatar(face, look, focused, sleeping, theme.reduced_motion)
    } else {
        gallery(face, cache, look, focused, sleeping, theme.reduced_motion)
    };
    if !focused || theme.reduced_motion {
        return face;
    }
    const TILT: &[Beat] = &[
        Beat::new(0.),
        Beat::new(0.55).rotate(-0.09).translate(0., -1.4),
        Beat::new(1.3).rotate(-0.07).translate(0., -1.),
        Beat::new(2.2),
        Beat::new(3.6),
    ];
    face.sequence(Sequence::new(TILT).fps(24.).repeating())
}

fn gallery(
    face: El,
    cache: Option<&ImageCache>,
    look: Appearance,
    focused: bool,
    sleeping: bool,
    still: bool,
) -> El {
    let load = |cache: &ImageCache| load_image(cache, look, focused, still && !sleeping);
    let image = match cache {
        Some(cache) => load(cache),
        None => {
            thread_local! {
                static PREVIEW: ImageCache = ImageCache::new(std::sync::Arc::new(|| {}));
            }
            PREVIEW.with(load)
        }
    };
    // A frozen preview has no future frame in which to paint an asynchronous decode.
    if cache.is_none() || cfg!(feature = "preview") {
        let _ = image.wait();
    }

    if sleeping {
        let pause = AnimationControl::new();
        pause.pause();
        pause.seek_frame(1);
        return face.pixels(&image.controlled(&pause));
    }
    face.pixels(image.pixels())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn every_choice_has_distinct_idle_and_focus_clips() {
        let mut clips = std::collections::HashSet::new();
        for character in 0..CHARACTERS.len() {
            for material in 0..MATERIALS.len() {
                for color in 0..COLORS.len() {
                    let look = Appearance {
                        character,
                        material,
                        color,
                    };
                    for focused in [false, true] {
                        let bytes = clip(look, focused);
                        assert_eq!(&bytes[..4], b"RIFF");
                        assert_eq!(&bytes[8..12], b"WEBP");
                        assert_eq!(
                            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8,
                            bytes.len()
                        );
                        assert!(clips.insert(bytes), "duplicate {look:?} {focused}");
                    }
                }
            }
        }
    }

    #[test]
    fn reduced_motion_skips_blink_without_replacing_live_image() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let load = |focused, still| {
            load_image(
                &cache,
                Appearance::load("Chad\nFluffy\nRed"),
                focused,
                still,
            )
        };
        let live = load(false, false);
        let still = load(false, true);
        let focus = load(true, false);
        for item in [&live, &still, &focus] {
            assert_eq!(item.wait().unwrap(), [192, 192]);
        }
        assert_eq!(live.frame_count(), 2);
        assert_eq!(still.frame_count(), 1);
        assert_eq!(focus.frame_count(), 1);
        assert_ne!(live.id(), still.id());
        assert_ne!(live.id(), focus.id());
        assert_eq!(live.id(), load(false, false).id());
    }
}
