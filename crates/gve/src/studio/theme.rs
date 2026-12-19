//! Studio's look in one place: black, hairline borders, one accent, so the video is the hero.

use gpui::Rgba;

pub use crate::assets::{MONO, SANS};

pub const BG: Rgba = hex(0x000000);
/// Panels, the control group and the error overlay: a hair lighter than the window.
pub const PANEL: Rgba = hex(0x0a0a0a);
/// Clips and hovered controls.
pub const RAISED: Rgba = hex(0x141414);
pub const LINE: Rgba = hex(0x1f1f1f);
pub const LINE_STRONG: Rgba = hex(0x2e2e2e);
pub const TEXT: Rgba = hex(0xededed);
pub const MUTED: Rgba = hex(0xa1a1a1);
pub const FAINT: Rgba = hex(0x666666);
pub const ACCENT: Rgba = hex(0x3b82f6);
pub const ERROR: Rgba = hex(0xef4444);
/// The coloured edges of sequence clips, in order.
pub const CLIPS: [Rgba; 5] = [
    hex(0x3b82f6),
    hex(0xa855f7),
    hex(0x22c55e),
    hex(0xf59e0b),
    hex(0x14b8a6),
];

/// UI text; numbers in mono and quiet labels are a size down.
pub const TEXT_SIZE: f32 = 13.;
pub const SMALL: f32 = 12.;
/// Ruler labels.
pub const TINY: f32 = 11.;
/// Header and transport height.
pub const BAR: f32 = 44.;
/// The window's side margin; the header, canvas, transport and timeline line up on it.
pub const GUTTER: f32 = 16.;

const fn hex(rgb: u32) -> Rgba {
    Rgba {
        r: ((rgb >> 16) & 0xff) as f32 / 255.,
        g: ((rgb >> 8) & 0xff) as f32 / 255.,
        b: (rgb & 0xff) as f32 / 255.,
        a: 1.,
    }
}

pub const fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

/// A note tag's colour: one of the clip colours, always the same for the same tag.
pub fn tag(tag: &str) -> Rgba {
    CLIPS[tag.bytes().map(usize::from).sum::<usize>() % CLIPS.len()]
}
