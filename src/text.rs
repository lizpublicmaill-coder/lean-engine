//! Fonts: loading system fonts, measuring text and exposing line metrics.
//! Glyph rasterisation lives in [`crate::paint::draw_text`].
//!
//! The primary family (Segoe UI, Arial, ...) is loaded up front. Script
//! fallbacks (CJK, Indic, Thai, ...) are loaded lazily the first time a
//! character is not covered by the primary font, so pages that only use Latin
//! text never pay for the large CJK font files.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fontdue::{Font, FontSettings};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FontKind {
    Regular,
    Bold,
    Italic,
    BoldItalic,
    Mono,
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(dir) = std::env::var("LEAN_ENGINE_FONT_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Ok(windir) = std::env::var("WINDIR") {
        dirs.push(Path::new(&windir).join("Fonts"));
    }
    dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
    dirs
}

/// Load the first available font from `names`. `.ttc` files are collections;
/// `(name, index)` picks the face inside them.
fn load_first(dirs: &[PathBuf], names: &[&str]) -> Option<(Font, PathBuf)> {
    for dir in dirs {
        for name in names {
            let (file, index) = match name.split_once('#') {
                Some((file, idx)) => (file, idx.parse::<u32>().unwrap_or(0)),
                None => (*name, 0),
            };
            let path = dir.join(file);
            if let Ok(bytes) = std::fs::read(&path) {
                let settings = FontSettings {
                    collection_index: index,
                    ..FontSettings::default()
                };
                if let Ok(font) = Font::from_bytes(bytes, settings) {
                    return Some((font, path));
                }
            }
        }
    }
    None
}

/// Fallback families for scripts the primary font does not cover. Order
/// matters: Simplified Chinese, Japanese, Korean, then Indic/Thai/other and
/// finally the symbol font.
const FALLBACK_REGULAR: &[&str] = &[
    "msyh.ttc",
    "simsun.ttc",
    "msgothic.ttc",
    "YuGothR.ttc",
    "malgun.ttf",
    "nirmala.ttf",
    "leelawui.ttf",
    "ebrima.ttf",
    "seguisym.ttf",
];

const FALLBACK_BOLD: &[&str] = &[
    "msyhbd.ttc",
    "msyh.ttc",
    "simsun.ttc",
    "msgothic.ttc",
    "YuGothB.ttc",
    "malgunbd.ttf",
    "malgun.ttf",
    "nirmalab.ttf",
    "leelawuib.ttf",
    "ebrimabd.ttf",
    "seguisym.ttf",
];

struct Fallbacks {
    regular: Vec<Font>,
    bold: Vec<Font>,
}

pub struct Fonts {
    regular: Option<Font>,
    bold: Option<Font>,
    italic: Option<Font>,
    bold_italic: Option<Font>,
    mono: Option<Font>,
    fallbacks: OnceLock<Fallbacks>,
    /// Path of the font file used for regular text, if any.
    pub source: Option<PathBuf>,
}

impl Fonts {
    /// Load fonts from the first directory that has them. When no font can be
    /// found the engine still works: text is measured with fixed fallbacks and
    /// glyphs are not drawn.
    pub fn load() -> Fonts {
        let dirs = candidate_dirs();
        let regular = load_first(
            &dirs,
            &["segoeui.ttf", "arial.ttf", "tahoma.ttf", "verdana.ttf", "DejaVuSans.ttf"],
        );
        let source = regular.as_ref().map(|(_, p)| p.clone());
        let regular_font = regular.map(|(f, _)| f);
        let bold = load_first(&dirs, &["segoeuib.ttf", "arialbd.ttf", "tahomabd.ttf", "verdanab.ttf"]).map(|(f, _)| f);
        let italic = load_first(&dirs, &["segoeuii.ttf", "ariali.ttf", "verdanai.ttf"]).map(|(f, _)| f);
        let bold_italic = load_first(&dirs, &["segoeuiz.ttf", "arialbi.ttf", "verdanaz.ttf"]).map(|(f, _)| f);
        let mono = load_first(&dirs, &["consola.ttf", "cour.ttf", "lucon.ttf", "DejaVuSansMono.ttf"]).map(|(f, _)| f);
        Fonts {
            regular: regular_font,
            bold,
            italic,
            bold_italic,
            mono,
            fallbacks: OnceLock::new(),
            source,
        }
    }

    pub fn has_fonts(&self) -> bool {
        self.regular.is_some()
    }

    pub fn get(&self, kind: FontKind) -> Option<&Font> {
        let specific = match kind {
            FontKind::Regular => &self.regular,
            FontKind::Bold => &self.bold,
            FontKind::Italic => &self.italic,
            FontKind::BoldItalic => &self.bold_italic,
            FontKind::Mono => &self.mono,
        };
        specific.as_ref().or(self.regular.as_ref()).or(self.mono.as_ref())
    }

    fn fallbacks(&self) -> &Fallbacks {
        self.fallbacks.get_or_init(|| {
            let dirs = candidate_dirs();
            Fallbacks {
                regular: FALLBACK_REGULAR
                    .iter()
                    .filter_map(|name| load_first(&dirs, &[name]).map(|(f, _)| f))
                    .collect(),
                bold: FALLBACK_BOLD
                    .iter()
                    .filter_map(|name| load_first(&dirs, &[name]).map(|(f, _)| f))
                    .collect(),
            }
        })
    }

    /// Pick the font that should draw `ch` for `kind`: the primary font when
    /// it has the glyph, otherwise the first fallback that does. Returns the
    /// font together with a stable slot id (used as part of the glyph cache
    /// key; `0` is the primary font).
    pub fn resolve(&self, kind: FontKind, ch: char) -> Option<(u32, &Font)> {
        if let Some(font) = self.get(kind) {
            if font.has_glyph(ch) {
                return Some((0, font));
            }
        }
        let fb = self.fallbacks();
        let prefer_bold = matches!(kind, FontKind::Bold | FontKind::BoldItalic);
        if prefer_bold {
            if let Some((i, font)) = fb.bold.iter().enumerate().find(|(_, f)| f.has_glyph(ch)) {
                return Some((1000 + i as u32, font));
            }
        }
        if let Some((i, font)) = fb.regular.iter().enumerate().find(|(_, f)| f.has_glyph(ch)) {
            return Some((1 + i as u32, font));
        }
        if !prefer_bold {
            if let Some((i, font)) = fb.bold.iter().enumerate().find(|(_, f)| f.has_glyph(ch)) {
                return Some((1000 + i as u32, font));
            }
        }
        None
    }

    /// Advance width of a single character in pixels.
    pub fn measure(&self, kind: FontKind, px: f32, ch: char) -> f32 {
        match self.resolve(kind, ch) {
            Some((_, font)) => font.metrics(ch, px).advance_width,
            None => {
                if ch == ' ' {
                    px * 0.3
                } else {
                    px * 0.55
                }
            }
        }
    }

    /// Advance width of a string in pixels (no kerning yet).
    pub fn text_width(&self, kind: FontKind, px: f32, text: &str) -> f32 {
        text.chars().map(|ch| self.measure(kind, px, ch)).sum()
    }

    /// Height of a line box for the given font and size.
    pub fn line_height(&self, kind: FontKind, px: f32) -> f32 {
        match self.get(kind).and_then(|font| font.horizontal_line_metrics(px)) {
            Some(m) => m.new_line_size.max(px * 1.1),
            None => px * 1.3,
        }
    }

    /// Distance from the top of a line box to the baseline.
    pub fn ascent(&self, kind: FontKind, px: f32) -> f32 {
        match self.get(kind).and_then(|font| font.horizontal_line_metrics(px)) {
            Some(m) => m.ascent,
            None => px * 0.8,
        }
    }
}
