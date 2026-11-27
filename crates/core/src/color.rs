use serde::{Deserialize, Serialize};
use std::fmt;

/// Straight (non-premultiplied) sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Default for Color {
    fn default() -> Self {
        Self::RED
    }
}

impl Color {
    pub const RED: Color = Color::rgb(0xFF, 0x3B, 0x30);
    pub const ORANGE: Color = Color::rgb(0xFF, 0x95, 0x00);
    pub const YELLOW: Color = Color::rgb(0xFF, 0xCC, 0x00);
    pub const GREEN: Color = Color::rgb(0x34, 0xC7, 0x59);
    pub const BLUE: Color = Color::rgb(0x00, 0x7A, 0xFF);
    pub const PURPLE: Color = Color::rgb(0xAF, 0x52, 0xDE);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);

    /// The macOS system palette used for quick color swatches.
    pub const PALETTE: [Color; 8] = [
        Color::RED,
        Color::ORANGE,
        Color::YELLOW,
        Color::GREEN,
        Color::BLUE,
        Color::PURPLE,
        Color::BLACK,
        Color::WHITE,
    ];

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        let v = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
        match s.len() {
            3 => {
                let d = |i: usize| {
                    u8::from_str_radix(s.get(i..i + 1)?, 16)
                        .ok()
                        .map(|x| x * 17)
                };
                Some(Color::rgb(d(0)?, d(1)?, d(2)?))
            }
            6 => Some(Color::rgb(v(0)?, v(2)?, v(4)?)),
            8 => Some(Color::rgba(v(0)?, v(2)?, v(4)?, v(6)?)),
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn to_rgb_string(self) -> String {
        format!("rgb({}, {}, {})", self.r, self.g, self.b)
    }

    pub fn to_hsl_string(self) -> String {
        let (h, s, l) = self.to_hsl();
        format!("hsl({:.0}, {:.0}%, {:.0}%)", h, s * 100.0, l * 100.0)
    }

    pub fn to_oklch_string(self) -> String {
        let (l, c, h) = self.to_oklch();
        format!("oklch({:.1}% {:.3} {:.1})", l * 100.0, c, h)
    }

    pub fn to_hsl(self) -> (f32, f32, f32) {
        let r = self.r as f32 / 255.0;
        let g = self.g as f32 / 255.0;
        let b = self.b as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) / 2.0;
        if max == min {
            return (0.0, 0.0, l);
        }
        let d = max - min;
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h * 60.0, s, l)
    }

    pub fn to_oklch(self) -> (f32, f32, f32) {
        let r = srgb_to_linear(self.r);
        let g = srgb_to_linear(self.g);
        let b = srgb_to_linear(self.b);
        let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        let ok_l = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
        let ok_a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let ok_b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        let c = (ok_a * ok_a + ok_b * ok_b).sqrt();
        let mut h = ok_b.atan2(ok_a).to_degrees();
        if h < 0.0 {
            h += 360.0;
        }
        (ok_l, c, if c < 1e-4 { 0.0 } else { h })
    }

    /// WCAG 2.x relative luminance.
    pub fn relative_luminance(self) -> f32 {
        0.2126 * srgb_to_linear(self.r)
            + 0.7152 * srgb_to_linear(self.g)
            + 0.0722 * srgb_to_linear(self.b)
    }

    /// WCAG 2.x contrast ratio between two opaque colors (1.0–21.0).
    pub fn contrast_ratio(self, other: Color) -> f32 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// APCA 0.0.98G lightness contrast (Lc) of `self` as text on `background`.
    pub fn apca_contrast(self, background: Color) -> f32 {
        fn y(c: Color) -> f32 {
            let f = |v: u8| (v as f32 / 255.0).powf(2.4);
            let y = 0.212_672_9 * f(c.r) + 0.715_152_2 * f(c.g) + 0.072_175 * f(c.b);
            if y < 0.022 {
                y + (0.022 - y).powf(1.414)
            } else {
                y
            }
        }
        let yt = y(self);
        let yb = y(background);
        if (yb - yt).abs() < 0.0005 {
            return 0.0;
        }
        let c = if yb > yt {
            (yb.powf(0.56) - yt.powf(0.57)) * 1.14
        } else {
            (yb.powf(0.65) - yt.powf(0.62)) * 1.14
        };
        let lc = if c.abs() < 0.1 {
            0.0
        } else if c > 0.0 {
            c - 0.027
        } else {
            c + 0.027
        };
        lc * 100.0
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

fn srgb_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Average color of RGBA pixels.
pub fn average_color(pixels: impl Iterator<Item = [u8; 4]>) -> Option<Color> {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in pixels {
        r += p[0] as u64;
        g += p[1] as u64;
        b += p[2] as u64;
        n += 1;
    }
    (n > 0).then(|| Color::rgb((r / n) as u8, (g / n) as u8, (b / n) as u8))
}

/// Darkest pixel by luminance — a good guess for the text color in an area.
pub fn darkest_color(pixels: impl Iterator<Item = [u8; 4]>) -> Option<Color> {
    pixels
        .map(|p| Color::rgb(p[0], p[1], p[2]))
        .min_by(|a, b| a.relative_luminance().total_cmp(&b.relative_luminance()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        for hex in ["#FF3B30", "#00000080", "#ABC"] {
            let c = Color::from_hex(hex).unwrap();
            assert_eq!(Color::from_hex(&c.to_hex()), Some(c));
        }
        assert_eq!(Color::from_hex("#abc"), Some(Color::rgb(0xAA, 0xBB, 0xCC)));
        assert_eq!(Color::from_hex("nope"), None);
    }

    #[test]
    fn wcag_contrast() {
        let r = Color::BLACK.contrast_ratio(Color::WHITE);
        assert!((r - 21.0).abs() < 0.01);
        assert!((Color::WHITE.contrast_ratio(Color::WHITE) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn apca_black_on_white() {
        let lc = Color::BLACK.apca_contrast(Color::WHITE);
        assert!((lc - 106.0).abs() < 1.0, "{lc}");
        let lc = Color::WHITE.apca_contrast(Color::BLACK);
        assert!((lc + 107.9).abs() < 1.0, "{lc}");
    }

    #[test]
    fn oklch_white() {
        let (l, c, _) = Color::WHITE.to_oklch();
        assert!((l - 1.0).abs() < 1e-3);
        assert!(c < 1e-3);
    }
}
