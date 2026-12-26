//! How the frames of other programs' windows should look. Only decided here; `platform::frames` does it.
use crate::color::Color;
use crate::config::{Border, Corners, Frames, Material};

/// Which colour a frame takes. Numbers are `0x00BBGGRR`, as Windows wants them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// Whatever Windows would do.
    Windows,
    Hidden,
    Colour(u32),
}

/// What is behind the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    Windows,
    Mica,
    Acrylic,
    Tabbed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub dark: bool,
    pub corners: Corners,
    pub backdrop: Backdrop,
    pub border: Paint,
    pub border_inactive: Paint,
    pub caption: Paint,
    pub text: Paint,
    /// Names of programs that are left alone, in small letters.
    pub skip: Vec<String>,
}

fn bgr(c: Color) -> u32 {
    let h = c.hex();
    let v = u32::from_str_radix(h.trim_start_matches('#').get(..6).unwrap_or("0"), 16).unwrap_or(0);
    (v & 0xff) << 16 | (v & 0xff00) | (v >> 16 & 0xff)
}

/// `None` when windows are to be left as they are.
pub fn style(cfg: &Frames, dark: bool, accent: Color) -> Option<Style> {
    if !cfg.enabled {
        return None;
    }
    let base = if dark { Color::parse("#1c1c22") } else { Color::parse("#f3f3f7") }.unwrap_or(accent);
    let (backdrop, caption, text) = match cfg.material {
        Material::Acrylic => (Backdrop::Acrylic, Paint::Windows, Paint::Windows),
        Material::Mica => (Backdrop::Mica, Paint::Windows, Paint::Windows),
        Material::Tabbed => (Backdrop::Tabbed, Paint::Windows, Paint::Windows),
        Material::Tint => {
            let ink = if dark { Color::WHITE } else { Color::BLACK };
            (Backdrop::Windows, Paint::Colour(bgr(base.mix(accent, 0.22))), Paint::Colour(bgr(ink)))
        }
        Material::Windows => (Backdrop::Windows, Paint::Windows, Paint::Windows),
    };
    let (border, border_inactive) = match cfg.border {
        Border::None => (Paint::Hidden, Paint::Hidden),
        // Hardly there: the active window is a shade lighter or darker than the rest.
        Border::Subtle => {
            let ink = if dark { Color::WHITE } else { Color::BLACK };
            (Paint::Colour(bgr(base.mix(ink, 0.18))), Paint::Colour(bgr(base.mix(ink, 0.08))))
        }
        Border::Accent => (Paint::Colour(bgr(accent)), Paint::Colour(bgr(base.mix(accent, 0.3)))),
        Border::Windows => (Paint::Windows, Paint::Windows),
    };
    let skip = cfg.skip.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
    Some(Style { dark, corners: cfg.corners, backdrop, border, border_inactive, caption, text, skip })
}

impl Style {
    /// Whether the program in this file is to be left alone. `name` or `name.exe` both do.
    pub fn skips(&self, exe: &str) -> bool {
        let file = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_lowercase();
        let stem = file.strip_suffix(".exe").unwrap_or(&file);
        self.skip.iter().any(|s| *s == file || s == stem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb;

    #[test]
    fn switched_off_means_nothing() {
        let cfg = Frames { enabled: false, ..Default::default() };
        assert_eq!(style(&cfg, true, rgb(0x7aa2f7)), None);
    }
    #[test]
    fn no_line_around_windows_unless_asked_for() {
        let s = style(&Frames::default(), true, rgb(0xff0000)).unwrap();
        assert_eq!((s.border, s.border_inactive), (Paint::Hidden, Paint::Hidden));
    }
    #[test]
    fn colours_are_turned_around_for_windows() {
        let cfg = Frames { border: Border::Accent, ..Default::default() };
        let s = style(&cfg, true, rgb(0xff0000)).unwrap();
        assert_eq!(s.border, Paint::Colour(0x0000ff));
        assert_eq!((s.backdrop, s.caption), (Backdrop::Acrylic, Paint::Windows));
    }
    #[test]
    fn tint_paints_the_title_bar_and_leaves_the_backdrop() {
        let cfg = Frames { material: Material::Tint, border: Border::Windows, ..Default::default() };
        let s = style(&cfg, false, rgb(0x7aa2f7)).unwrap();
        assert_eq!((s.backdrop, s.border, s.text), (Backdrop::Windows, Paint::Windows, Paint::Colour(0)));
        assert!(matches!(s.caption, Paint::Colour(_)));
    }
    #[test]
    fn programs_can_be_left_alone() {
        let cfg = Frames { skip: vec![" Game.EXE".into(), "obs64".into()], ..Default::default() };
        let s = style(&cfg, true, rgb(0)).unwrap();
        assert!(s.skips(r"C:\x\game.exe") && s.skips(r"D:\OBS64.exe") && !s.skips(r"C:\notepad.exe"));
    }
}
