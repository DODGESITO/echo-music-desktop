//! Ajustes → Apariencia: accent color and background, the same choices (and the same
//! `themeAccent` / `themeBackground` values) as the Kotlin `AccentTheme` and `BackgroundTheme`.

use slint::Color;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use store::Preferences;

/// Saved name and color, in the order the settings show them.
pub const ACCENTS: [(&str, u32); 8] = [
    ("RED", 0xED5564),
    ("BLUE", 0x4F8EF7),
    ("GREEN", 0x3DDC84),
    ("PURPLE", 0x9C6ADE),
    ("ORANGE", 0xFF8A3D),
    ("PINK", 0xFF5FA2),
    ("CYAN", 0x22C3D6),
    ("YELLOW", 0xF5C542),
];

/// Saved name and background, surface, elevated surface and border colors.
pub const BACKGROUNDS: [(&str, [u32; 4]); 3] = [
    ("DARK", [0x080808, 0x121212, 0x1A1A1A, 0x262626]),
    ("BLACK", [0x000000, 0x0B0B0B, 0x141414, 0x222222]),
    ("GRAPHITE", [0x141416, 0x1E1E21, 0x28282C, 0x36363B]),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub accent: Color,
    pub background: Color,
    pub surface: Color,
    pub elevated: Color,
    pub border: Color,
}

type Painter = Box<dyn Fn(Colors)>;

thread_local! {
    static CURRENT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static WINDOWS: RefCell<HashMap<&'static str, Painter>> = RefCell::new(HashMap::new());
}

/// Indexes of the saved accent and background (unknown names fall back to the defaults).
pub fn saved(prefs: &Preferences) -> (usize, usize) {
    let (accent, background) = prefs.theme();
    (
        ACCENTS.iter().position(|a| a.0 == accent).unwrap_or(0),
        BACKGROUNDS
            .iter()
            .position(|b| b.0 == background)
            .unwrap_or(0),
    )
}

pub fn colors_for(accent: usize, background: usize) -> Colors {
    let rgb = |v: u32| Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let a = ACCENTS.get(accent).unwrap_or(&ACCENTS[0]).1;
    let b = BACKGROUNDS.get(background).unwrap_or(&BACKGROUNDS[0]).1;
    Colors {
        accent: rgb(a),
        background: rgb(b[0]),
        surface: rgb(b[1]),
        elevated: rgb(b[2]),
        border: rgb(b[3]),
    }
}

pub fn current() -> Colors {
    let (a, b) = CURRENT.with(Cell::get);
    colors_for(a, b)
}

/// Registers a window to recolor (replacing an older one with the same name) and paints it now.
pub fn add_window(name: &'static str, paint: impl Fn(Colors) + 'static) {
    paint(current());
    WINDOWS.with(|w| w.borrow_mut().insert(name, Box::new(paint)));
}

/// Switches the colors of every open window.
pub fn set(accent: usize, background: usize) {
    CURRENT.with(|c| c.set((accent, background)));
    let colors = current();
    WINDOWS.with(|w| w.borrow().values().for_each(|paint| paint(colors)));
}

/// Paints `$window`'s `Theme` global now and whenever the appearance changes.
macro_rules! theme_window {
    ($name:expr, $window:expr) => {{
        let weak = $window.as_weak();
        $crate::appearance::add_window($name, move |c| {
            if let Some(w) = weak.upgrade() {
                let t = w.global::<$crate::Theme>();
                t.set_accent(c.accent);
                t.set_background(c.background);
                t.set_surface(c.surface);
                t.set_surface_elevated(c.elevated);
                t.set_border(c.border);
            }
        });
    }};
}
pub(crate) use theme_window;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_the_kotlin_theme() {
        let c = colors_for(0, 0);
        assert_eq!(c.accent, Color::from_rgb_u8(0xED, 0x55, 0x64));
        assert_eq!(c.background, Color::from_rgb_u8(0x08, 0x08, 0x08));
        assert_eq!(colors_for(99, 99), c);
    }
}
