//! The six UI styles, named after the SpaceXSI fleet: a dark and a light
//! palette each, and their font. OLED is the dark palette on pure black,
//! whatever the style. The shapes of each style live in `Theme` (widgets.slint).

use crate::{Colors, Theme};
use slint::Color;
use std::path::Path;

pub(crate) const DESIGNS: [&str; 6] = ["grok", "starlink", "mission", "starship", "mars", "dragon"];

/// Palette in the order of the `Colors` fields, as 0xRRGGBBAA: bg, panel,
/// input, line, frame, text, muted, accent, on-accent, track, hover, press,
/// brand, danger, warn.
type Palette = [u32; 15];

// Secondary text on the dark palettes stays at #b0b0b0 or brighter: the
// software renderer has no hinting, and darker grey turns blurry on black.

/// Grok: neutral and monochrome, like Grok Bot itself.
const GROK: [Palette; 2] = [
    [
        0x171717ff, 0x212121ff, 0x2a2a2aff, 0xffffff1a, 0x383838ff, 0xecececff, 0xb4b4b4ff,
        0xecececff, 0x171717ff, 0x333333ff, 0xffffff0f, 0xffffff1c, 0x10a37fff, 0xf87171ff,
        0xf5a524ff,
    ],
    [
        0xffffffff, 0xf9f9f9ff, 0xffffffff, 0x0000001a, 0xe0e0e0ff, 0x0d0d0dff, 0x5d5d5dff,
        0x0d0d0dff, 0xffffffff, 0xe8e8e8ff, 0x0000000d, 0x00000017, 0x0f8f70ff, 0xdc2626ff,
        0xc2750aff,
    ],
];
/// Starlink: deep-space navy and satellite blue, on borderless bento cards.
const STARLINK: [Palette; 2] = [
    [
        0x0b1020ff, 0x111830ff, 0x18213dff, 0x8fa8ff1f, 0x26304dff, 0xeef2ffff, 0xb4bfdcff,
        0x6e9bffff, 0x06102aff, 0x222c49ff, 0x8fa8ff14, 0x8fa8ff24, 0x34d399ff, 0xf87171ff,
        0xfbbf24ff,
    ],
    [
        0xf5f7fcff, 0xffffffff, 0xffffffff, 0x1b2a5a1f, 0xd9dfeeff, 0x0c1430ff, 0x4d5878ff,
        0x2f5fe0ff, 0xffffffff, 0xe3e8f4ff, 0x1b2a5a0d, 0x1b2a5a17, 0x0f8f63ff, 0xd93636ff,
        0xb26a00ff,
    ],
];
/// Mission Control: launch telemetry, green on black in a monospace font.
const MISSION: [Palette; 2] = [
    [
        0x0a0c0aff, 0x0e110eff, 0x141814ff, 0x7cff9a1f, 0x243024ff, 0xe3f5e6ff, 0xb0c4b4ff,
        0x4ade80ff, 0x04140aff, 0x1d241eff, 0x7cff9a12, 0x7cff9a1f, 0x4ade80ff, 0xff6b6bff,
        0xf5c451ff,
    ],
    [
        0xf3f6f1ff, 0xfbfcfaff, 0xffffffff, 0x0f3d1a1f, 0xcfd9cfff, 0x0b1a0fff, 0x4b5d50ff,
        0x15803dff, 0xffffffff, 0xe0e8dfff, 0x0f3d1a0d, 0x0f3d1a17, 0x15803dff, 0xc0392bff,
        0x8a6100ff,
    ],
];
/// Starship: stainless steel plates.
const STARSHIP: [Palette; 2] = [
    [
        0x16181bff, 0x1d2024ff, 0x262a2fff, 0xffffff1a, 0x393e45ff, 0xeef1f4ff, 0xb6bcc4ff,
        0xcfd6deff, 0x15181cff, 0x30353cff, 0xffffff0f, 0xffffff1c, 0x5fd38dff, 0xff8a8aff,
        0xf2c14eff,
    ],
    [
        0xeceff2ff, 0xf6f8faff, 0xffffffff, 0x1a22301a, 0xcdd3daff, 0x12161bff, 0x535b66ff,
        0x3b4652ff, 0xffffffff, 0xdde2e8ff, 0x1a22300d, 0x1a223017, 0x1f8a54ff, 0xc42b1cff,
        0x9d5d00ff,
    ],
];
/// Mars: rust and red dust.
const MARS: [Palette; 2] = [
    [
        0x160d0aff, 0x1f1410ff, 0x2a1b15ff, 0xffb4961f, 0x3d2a22ff, 0xf7ece6ff, 0xd0b8adff,
        0xff6a3dff, 0x1a0802ff, 0x33221bff, 0xffb49614, 0xffb49624, 0x7bd88fff, 0xff6b6bff,
        0xffc04dff,
    ],
    [
        0xfaf3eeff, 0xfffaf6ff, 0xffffffff, 0x5a24101f, 0xead8ccff, 0x2a120aff, 0x6e5146ff,
        0xc2410cff, 0xffffffff, 0xf0e0d6ff, 0x5a24100d, 0x5a241017, 0x1f8a4cff, 0xc0262dff,
        0x9a5b00ff,
    ],
];
/// Dragon: the capsule's splashdown, ocean teal.
const DRAGON: [Palette; 2] = [
    [
        0x0a1416ff, 0x0f1c1fff, 0x152629ff, 0x8ff0e61f, 0x22383bff, 0xe8f7f5ff, 0xacc9c5ff,
        0x2dd4bfff, 0x032421ff, 0x1c2f32ff, 0x8ff0e612, 0x8ff0e620, 0x34d399ff, 0xf87171ff,
        0xfbbf24ff,
    ],
    [
        0xf1f8f7ff, 0xfbfefdff, 0xffffffff, 0x0b3b371f, 0xcfe3e0ff, 0x06201dff, 0x46625eff,
        0x0f766eff, 0xffffffff, 0xdcebe9ff, 0x0b3b370d, 0x0b3b3717, 0x15803dff, 0xc0392bff,
        0x8a6100ff,
    ],
];

fn palettes(design: &str) -> &'static [Palette; 2] {
    match design {
        "starlink" => &STARLINK,
        "mission" => &MISSION,
        "starship" => &STARSHIP,
        "mars" => &MARS,
        "dragon" => &DRAGON,
        _ => &GROK,
    }
}

/// The dark palette on pure black: surfaces are set apart by their borders.
fn oled(dark: &Palette) -> Palette {
    let mut palette = *dark;
    palette[..5].copy_from_slice(&[0x000000ff, 0x000000ff, 0x121212ff, 0xffffff24, 0x242424ff]);
    // Text on the accent was the background colour: keep it on black too.
    if dark[8] == dark[0] {
        palette[8] = 0x000000ff;
    }
    palette[9..12].copy_from_slice(&[0x2a2a2aff, 0xffffff12, 0xffffff1f]);
    palette
}

fn colors(palette: &Palette) -> Colors {
    let c = |index: usize| {
        let [r, g, b, a] = palette[index].to_be_bytes();
        Color::from_argb_u8(a, r, g, b)
    };
    Colors {
        bg: c(0),
        panel: c(1),
        input: c(2),
        line: c(3),
        frame: c(4),
        text: c(5),
        muted: c(6),
        accent: c(7),
        on_accent: c(8),
        track: c(9),
        hover: c(10),
        press: c(11),
        brand: c(12),
        danger: c(13),
        warn: c(14),
    }
}

fn has_font(file: &str) -> bool {
    std::env::var_os("SystemRoot")
        .is_some_and(|root| Path::new(&root).join("Fonts").join(file).is_file())
}

fn font(design: &str) -> &'static str {
    match design {
        "mission" => crate::mono_font(),
        // Windows 11's own font; Windows 10 lacks it and keeps Geist.
        "starship" if has_font("SegUIVar.ttf") => "Segoe UI Variable Text",
        _ => "Geist",
    }
}

/// A stored style name, or Grok.
pub(crate) fn known(design: &str) -> &'static str {
    DESIGNS
        .into_iter()
        .find(|known| *known == design.trim())
        .unwrap_or("grok")
}

pub(crate) fn apply(theme: &Theme, design: &str) {
    let design = known(design);
    let [dark, light] = palettes(design);
    theme.set_dark_colors(colors(dark));
    theme.set_light_colors(colors(light));
    theme.set_oled_colors(colors(&oled(dark)));
    theme.set_font(font(design).into());
    theme.set_design(design.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(rgba: u32) -> u32 {
        let [r, g, b, _] = rgba.to_be_bytes();
        (r as u32 + g as u32 + b as u32) / 3
    }

    #[test]
    fn palettes_keep_secondary_text_readable() {
        for design in DESIGNS {
            let [dark, light] = palettes(design);
            assert!(grey(dark[6]) >= 0xb0, "{design} muted {:08x}", dark[6]);
            assert!(grey(oled(dark)[6]) >= 0xb0, "{design} OLED muted");
            assert_eq!(oled(dark)[0], 0x000000ff, "{design} OLED background");
            assert!(
                grey(light[6]) <= 0x70,
                "{design} light muted {:08x}",
                light[6]
            );
            // Text on the accent contrasts with it, in both palettes.
            for palette in [dark, light] {
                let gap = grey(palette[7]).abs_diff(grey(palette[8]));
                assert!(gap >= 0x60, "{design} accent text {gap:#x}");
            }
        }
    }

    #[test]
    fn unknown_styles_fall_back_to_grok() {
        assert_eq!(known("mars"), "mars");
        assert_eq!(known("mission\n"), "mission");
        assert_eq!(known("classic"), "grok");
        assert_eq!(known(""), "grok");
    }

    #[test]
    fn grok_keeps_the_original_oled_palette() {
        let oled = oled(&GROK[0]);
        assert_eq!(
            oled[..5],
            [0x000000ff, 0x000000ff, 0x121212ff, 0xffffff24, 0x242424ff]
        );
        assert_eq!(oled[8], 0x000000ff);
        assert_eq!(oled[9..12], [0x2a2a2aff, 0xffffff12, 0xffffff1f]);
    }
}
