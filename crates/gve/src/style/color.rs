//! Colors: the Tailwind v4 palette (oklch → sRGB), CSS color syntax, and opacity modifiers.

use gpui::{Hsla, Rgba, hsla};

use super::palette::{PALETTE, SHADES};
use super::{num, ratio, suggest};

/// A Tailwind color value after its utility prefix: `red-500`, `black/50`, `[#0b0b0d]`,
/// `white/[0.85]`.
pub(super) fn class_color(v: &str) -> Result<Hsla, String> {
    let (base, modifier) = split_modifier(v);
    let color = match base.strip_prefix('[').and_then(|b| b.strip_suffix(']')) {
        Some(css) => {
            css_color(&css.replace('_', " ")).ok_or_else(|| format!("can't parse color '{css}'"))?
        }
        None => named(base).ok_or_else(|| unknown_color(base))?,
    };
    match modifier {
        None => Ok(color),
        Some(m) => Ok(color.opacity(modifier_alpha(m)?)),
    }
}

/// An opacity modifier: `50` → 0.5, `[0.85]` → 0.85, `[85%]` → 0.85.
pub(super) fn modifier_alpha(m: &str) -> Result<f32, String> {
    match m.strip_prefix('[').and_then(|m| m.strip_suffix(']')) {
        Some(arbitrary) => ratio(arbitrary),
        None => num(m).map(|n| n / 100.),
    }
    .ok_or_else(|| format!("bad opacity modifier '/{m}'; use /50 or /[0.85]"))
}

/// `top` composited over `base` (source-over).
pub(super) fn over(top: Hsla, base: Hsla) -> Hsla {
    if top.a >= 1. {
        return top;
    }
    if top.a <= 0. {
        return base;
    }
    let (t, b): (Rgba, Rgba) = (top.into(), base.into());
    let a = t.a + b.a * (1. - t.a);
    let mix = |t: f32, b: f32| (t * top.a + b * base.a * (1. - top.a)) / a;
    Rgba {
        r: mix(t.r, b.r),
        g: mix(t.g, b.g),
        b: mix(t.b, b.b),
        a,
    }
    .into()
}

/// Whether a class color value is a legacy sRGB color: hex, `rgb()`, `hsl()`, or v4's `white`,
/// `black` and `transparent` (which are hex). CSS interpolates gradients between legacy colors
/// in sRGB and in oklab otherwise. Palette colors are oklch, and opacity modifiers use
/// `color-mix(in oklab, …)`, so neither is legacy.
pub(super) fn is_legacy(v: &str) -> bool {
    let (base, modifier) = split_modifier(v);
    let css = base
        .strip_prefix('[')
        .and_then(|b| b.strip_suffix(']'))
        .unwrap_or(base);
    let css = css.trim().to_ascii_lowercase();
    modifier.is_none()
        && (matches!(css.as_str(), "white" | "black" | "transparent")
            || ["#", "rgb", "hsl"].iter().any(|p| css.starts_with(p)))
}

/// Splits `value/modifier` at the last `/` outside brackets.
pub(super) fn split_modifier(v: &str) -> (&str, Option<&str>) {
    let mut depth = 0i32;
    let mut split = None;
    for (i, c) in v.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            '/' if depth == 0 => split = Some(i),
            _ => {}
        }
    }
    match split {
        Some(i) => (&v[..i], Some(&v[i + 1..])),
        None => (v, None),
    }
}

fn unknown_color(name: &str) -> String {
    let (family, shade) = name.rsplit_once('-').unwrap_or((name, "500"));
    let families = PALETTE
        .iter()
        .map(|(f, _)| *f)
        .chain(["white", "black", "transparent"]);
    match suggest(family, families) {
        Some(f) if PALETTE.iter().any(|(p, _)| *p == f) => {
            format!("unknown color '{name}'; did you mean {f}-{shade}?")
        }
        Some(f) => format!("unknown color '{name}'; did you mean {f}?"),
        None if matches!(name, "current" | "inherit") => {
            format!("'{name}' colors aren't supported; name the color directly")
        }
        None => format!("unknown color '{name}'"),
    }
}

/// Palette names (`red-500`), `white`, `black`, `transparent`.
fn named(name: &str) -> Option<Hsla> {
    match name {
        "white" => return Some(gpui::white()),
        "black" => return Some(gpui::black()),
        "transparent" => return Some(gpui::transparent_black()),
        _ => {}
    }
    let (family, shade) = name.rsplit_once('-')?;
    let shade: u16 = shade.parse().ok()?;
    let (_, shades) = PALETTE.iter().find(|(f, _)| *f == family)?;
    let [l, c, h] = shades[SHADES.iter().position(|s| *s == shade)?];
    Some(oklch(l, c, h, 1.))
}

/// What `css_color` takes, for warnings.
pub const EXPECTED_COLOR: &str =
    "expected a color: #rrggbb, rgb(), hsl(), oklch() or a palette name like red-500";

/// CSS colors: `#rgb[a]`, `#rrggbb[aa]`, `rgb()/rgba()`, `hsl()/hsla()`, `oklch()`, plus
/// `white`/`black`/`transparent` and Tailwind palette names.
pub fn css_color(s: &str) -> Option<Hsla> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return hex_color(hex);
    }
    let Some((func, args)) = s.strip_suffix(')').and_then(|s| s.split_once('(')) else {
        return named(s);
    };
    let args: Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|a| !a.is_empty())
        .collect();
    let (main, alpha) = match args.as_slice() {
        [a, b, c] => ([*a, *b, *c], 1.),
        [a, b, c, alpha] => ([*a, *b, *c], ratio(alpha)?),
        _ => return None,
    };
    let pct = |s: &str| s.strip_suffix('%').and_then(num).map(|v| v / 100.);
    match func.trim().to_ascii_lowercase().as_str() {
        "rgb" | "rgba" => {
            let channel = |s: &str| pct(s).or_else(|| num(s).map(|v| v / 255.));
            let [r, g, b] = main.map(channel);
            Some(rgba(r?, g?, b?, alpha))
        }
        "hsl" | "hsla" => {
            let h = super::angle(main[0])?;
            let sl = |s: &str| pct(s).or_else(|| num(s).map(|v| v / 100.));
            Some(hsla(
                h.rem_euclid(360.) / 360.,
                sl(main[1])?.clamp(0., 1.),
                sl(main[2])?.clamp(0., 1.),
                alpha.clamp(0., 1.),
            ))
        }
        "oklch" => {
            let l = pct(main[0]).or_else(|| num(main[0]))?;
            // CSS: 100% chroma = 0.4.
            let c = pct(main[1]).map(|v| v * 0.4).or_else(|| num(main[1]))?;
            let h = super::angle(main[2])?;
            Some(oklch(l, c, h, alpha))
        }
        _ => None,
    }
}

fn hex_color(hex: &str) -> Option<Hsla> {
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex.into(),
        _ => return None,
    };
    let value = u32::from_str_radix(&full, 16).ok()?;
    Some(match full.len() {
        6 => gpui::rgb(value).into(),
        _ => gpui::rgba(value).into(),
    })
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> Hsla {
    let [r, g, b, a] = [r, g, b, a].map(|v| v.clamp(0., 1.));
    Rgba { r, g, b, a }.into()
}

/// oklch → sRGB, clipping out-of-gamut channels (matches the hex values Tailwind publishes).
pub(super) fn oklch(l: f32, c: f32, h: f32, alpha: f32) -> Hsla {
    let (l, c, h) = (l as f64, c as f64, (h as f64).to_radians());
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    let linear = [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    ];
    let [r, g, b] = linear.map(|x| {
        let v = if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1. / 2.4) - 0.055
        };
        v as f32
    });
    rgba(r, g, b, alpha)
}
