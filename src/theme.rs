//! Colours. The window frame is a soft vertical tint and the page sits on it as a card.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

pub const fn rgb(hex: u32) -> Color {
    Color { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: 1.0 }
}

impl Color {
    pub const fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn luminance(self) -> f32 {
        (0.299 * self.r as f32 + 0.587 * self.g as f32 + 0.114 * self.b as f32) / 255.0
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Self { r: m(self.r, other.r), g: m(self.g, other.g), b: m(self.b, other.b), a: self.a }
    }

    pub fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r as f32 / 255.0, g: self.g as f32 / 255.0, b: self.b as f32 / 255.0, a: self.a }
    }

    pub fn colorref(self) -> windows::Win32::Foundation::COLORREF {
        windows::Win32::Foundation::COLORREF(self.r as u32 | (self.g as u32) << 8 | (self.b as u32) << 16)
    }

    /// Parses the `rgb(1, 2, 3)` form that `getComputedStyle` returns.
    pub fn from_css(s: &str) -> Option<Self> {
        let body = s.strip_prefix("rgb(")?.strip_suffix(')')?;
        let mut parts = body.split(',').map(|p| p.trim().parse::<u8>());
        let c = Self { r: parts.next()?.ok()?, g: parts.next()?.ok()?, b: parts.next()?.ok()?, a: 1.0 };
        parts.next().is_none().then_some(c)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub dark: bool,
    pub top: Color,
    pub bottom: Color,
    /// Page card, active tab and popups.
    pub card: Color,
    pub text: Color,
    pub dim: Color,
    pub hover: Color,
    pub line: Color,
    pub accent: Color,
    /// The active tab.
    pub tab: Color,
    /// Top and bottom of buttons that do the main thing, and of switches that are on.
    pub main: (Color, Color),
}

/// Key, name, then light (top, bottom, accent) and dark (top, bottom, accent).
type Palette = (&'static str, &'static str, [u32; 3], [u32; 3]);

pub const PALETTES: &[Palette] = &[
    ("lily", "Lily", [0xD5E8A9, 0xF1F0D6, 0x23803A], [0x1B4A30, 0x0D2A1B, 0xB4E36B]),
    ("pond", "Pond", [0xBFDDD0, 0xEEEBD0, 0x0E7A5A], [0x124643, 0x0A2827, 0x62DBB0]),
    ("dawn", "Dawn", [0xF5DDB0, 0xFBEBD3, 0x9A5E0A], [0x4A3514, 0x2A1E0D, 0xF5C06A]),
    ("coral", "Coral", [0xF7CDBB, 0xFBE8DC, 0xB2452A], [0x542A1D, 0x2F1811, 0xFFA488]),
    ("rose", "Rose", [0xF3CBDA, 0xF9E5E3, 0xB3306A], [0x4F2339, 0x2D1421, 0xFF9CC4]),
    ("sky", "Sky", [0xC9DDF2, 0xE8EBF7, 0x2463CC], [0x1B3A5E, 0x101F35, 0x8ABBFF]),
    ("lilac", "Lilac", [0xDACFEE, 0xF3E0E8, 0x7445C4], [0x3A2A62, 0x1F1738, 0xCBB0FF]),
    ("graphite", "Graphite", [0xD9DAD8, 0xECECE9, 0x3D4340], [0x323735, 0x1C1F1E, 0xD2D8D5]),
];

impl Theme {
    /// `intensity` is how strong the frame's colour is, from 0 (neutral) to 100.
    pub fn new(key: &str, dark: bool, private: bool, intensity: u8) -> Self {
        let palette = PALETTES.iter().find(|p| p.0 == key).unwrap_or(&PALETTES[0]);
        // Private windows are always dark violet, so they can't be mistaken for normal ones.
        let (dark, [top, bottom, accent]) = match (private, dark) {
            (true, _) => (true, [0x33254F, 0x1B152E, 0xC7AEFF]),
            (_, true) => (true, palette.3),
            (_, false) => (false, palette.2),
        };
        let plain = rgb(if dark { 0x242725 } else { 0xEFEFEA });
        let tint = |c: u32| if private { rgb(c) } else { plain.mix(rgb(c), intensity.min(100) as f32 / 100.0) };
        // In the dark, pages and menus keep a trace of the frame's colour. In the light they're paper.
        let (card, ink) = if dark { (rgb(0x131614).mix(tint(bottom), 0.55), rgb(0xF1F5EF)) } else { (rgb(0xFBFAF5), rgb(0x14201A)) };
        // Buttons and other accents fade along with the frame, down to the greys of Graphite.
        let fade = |c: u32, grey: u32| if private { rgb(c) } else { rgb(grey).mix(rgb(c), intensity.min(100) as f32 / 100.0) };
        let strong = if private { rgb(0x6B45BF) } else { fade(palette.2[2], 0x3D4340) };
        Self {
            dark,
            top: tint(top),
            bottom: tint(bottom),
            card,
            text: ink,
            dim: ink.alpha(0.6),
            hover: ink.alpha(if dark { 0.09 } else { 0.065 }),
            line: ink.alpha(if dark { 0.13 } else { 0.10 }),
            accent: fade(accent, if dark { 0xD2D8D5 } else { 0x3D4340 }),
            tab: if dark { rgb(0xFFFFFF).alpha(0.14) } else { rgb(0xFFFFFF) },
            main: (strong.mix(rgb(0xFFFFFF), 0.10), strong.mix(rgb(0), 0.12)),
        }
    }

    /// The frame's colour at a point `at` (0 to 1) of the way down.
    pub fn frame(&self, at: f32) -> Color {
        self.top.mix(self.bottom, at.clamp(0.0, 1.0))
    }

    /// For surfaces floating above the card, which in the dark need to be lighter to stand out.
    pub fn raised(self) -> Self {
        Self { card: if self.dark { self.card.mix(rgb(0xFFFFFF), 0.065) } else { rgb(0xFFFFFF) }, hover: self.accent.alpha(if self.dark { 0.13 } else { 0.10 }), ..self }
    }

    /// Behind selected text.
    pub fn selection(&self) -> Color {
        self.card.mix(self.accent, if self.dark { 0.27 } else { 0.24 })
    }

    /// How far to turn the hues of the pond's picture, in degrees, and how colourful it is.
    pub fn pond(key: &str, private: bool, intensity: u8) -> (f32, f32) {
        let (turn, colour) = match key {
            _ if private => (130.0, 0.75),
            "pond" => (35.0, 1.0),
            "dawn" => (-75.0, 0.85),
            "coral" => (-105.0, 0.85),
            "rose" => (-155.0, 0.8),
            "sky" => (85.0, 0.95),
            "lilac" => (135.0, 0.85),
            "graphite" => (0.0, 0.12),
            _ => (0.0, 1.0),
        };
        // Never quite grey, so it still reads as water.
        let strength = if private { 1.0 } else { intensity.min(100) as f32 / 100.0 };
        (turn, 0.08 + (colour - 0.08_f32).max(0.0) * strength)
    }

    /// Background and ink for something that needs attention.
    pub fn warning(&self) -> (Color, Color) {
        if self.dark { (rgb(0xFFB649).alpha(0.16), rgb(0xFFC873)) } else { (rgb(0xFBE9C6), rgb(0x7D4700)) }
    }

    /// The same theme, recoloured to sit on `bg`: the toolbar takes on the page's own colour.
    pub fn on(self, bg: Color) -> Self {
        let dark = bg.luminance() < 0.55;
        let ink = if dark { rgb(0xFFFFFF) } else { rgb(0x151917) };
        Self {
            dark,
            card: bg,
            text: ink,
            dim: ink.alpha(if dark { 0.72 } else { 0.62 }),
            hover: ink.alpha(if dark { 0.14 } else { 0.075 }),
            line: ink.alpha(0.12),
            ..self
        }
    }
}

/// Tab group colours.
pub const GROUPS: [Color; 8] = [rgb(0x3E9B4F), rgb(0x2F7FD6), rgb(0x8A5BD6), rgb(0xD6478F), rgb(0xD9503C), rgb(0xD98A1F), rgb(0x1C9A9A), rgb(0x7B837D)];

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG contrast of `fg` (with its alpha) over `bg`.
    fn contrast(fg: Color, bg: Color) -> f32 {
        let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let lum = |c: Color| 0.2126 * lin(c.r as f32 / 255.0) + 0.7152 * lin(c.g as f32 / 255.0) + 0.0722 * lin(c.b as f32 / 255.0);
        let (a, b) = (lum(bg.mix(fg, fg.a)), lum(bg));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_in_every_theme() {
        for (key, ..) in PALETTES {
            for (dark, intensity) in [(false, 100), (true, 100), (false, 0), (true, 0), (false, 50)] {
                let t = Theme::new(key, dark, false, intensity);
                for bg in [t.top, t.bottom, t.card] {
                    assert!(contrast(t.text, bg) >= 7.0, "{key} dark={dark} text");
                    assert!(contrast(t.dim, bg) >= 3.5, "{key} dark={dark} dim {}", contrast(t.dim, bg));
                }
                assert!(contrast(t.accent, t.card) >= 4.0, "{key} dark={dark} accent");
                let menu = t.raised();
                for bg in [menu.card, menu.selection(), menu.card.mix(menu.hover, menu.hover.a)] {
                    assert!(contrast(t.text, bg) >= 6.0, "{key} dark={dark} menu {}", contrast(t.text, bg));
                }
                for bg in [t.main.0, t.main.1] {
                    assert!(contrast(rgb(0xFFFFFF), bg) >= 4.0, "{key} dark={dark} button {}", contrast(rgb(0xFFFFFF), bg));
                }
            }
        }
    }

    #[test]
    fn toolbar_is_readable_on_any_page_colour() {
        for hex in [0xFFFFFF, 0x000000, 0xFF4500, 0x0D1117, 0xFFD400, 0x1877F2, 0x808080, 0x00A000] {
            let bg = rgb(hex);
            let t = Theme::new("pond", false, false, 100).on(bg);
            assert!(contrast(t.text, bg) >= 3.0, "{hex:06x}: {}", contrast(t.text, bg));
        }
    }

    #[test]
    fn css_colours() {
        assert_eq!(Color::from_css("rgb(1, 2, 3)"), Some(rgb(0x010203)));
        assert_eq!(Color::from_css("rgba(1, 2, 3, 0.5)"), None);
        assert_eq!(Color::from_css("rgb(300, 2, 3)"), None);
    }
}
