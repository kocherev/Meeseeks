#![forbid(unsafe_code)]
mod art;
mod dye;
mod expression;
mod gpu;
mod mesh;
mod model;
mod motion;
mod paint;
mod slices;
mod tuft;
mod volume;

pub use art::{Finish, Portrait, Renderer};
pub use motion::{Face, Mode};
pub const PALETTE: [(&str, &str); 8] = [
    ("Red", "#e44c46"),
    ("Orange", "#ff6a1a"),
    ("Amber", "#f8a01c"),
    ("Green", "#1fbf68"),
    ("Teal", "#14b3a5"),
    ("Blue", "#1f7cf2"),
    ("Purple", "#8b5cf6"),
    ("Pink", "#ec4899"),
];
