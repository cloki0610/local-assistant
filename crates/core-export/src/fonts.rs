//! The fonts a PDF is set in, and text turned into glyphs.

use std::sync::Arc;

use krilla::text::{Font, GlyphId, KrillaGlyph};
use rustybuzz::{Face, UnicodeBuffer};

/// Fonts the phone has for what the bundled ones lack: Chinese, Japanese,
/// Korean and emoji. Bundling them would double the size of the app.
const SYSTEM: &[(&str, u32)] = &[
    // Android. The third face of the collection is simplified Chinese.
    ("/system/fonts/NotoSansCJK-Regular.ttc", 2),
    ("/system/fonts/NotoColorEmoji.ttf", 0),
    // iOS.
    ("/System/Library/Fonts/LanguageSupport/PingFang.ttc", 0),
    ("/System/Library/Fonts/Core/HiraginoKakuGothicProN.ttc", 0),
    ("/System/Library/Fonts/Core/AppleColorEmoji.ttc", 0),
    // Desktop, for development.
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", 0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Regular,
    Bold,
    Italic,
    Mono,
}

type Data = Arc<dyn AsRef<[u8]> + Send + Sync>;

struct Loaded {
    data: Data,
    index: u32,
    font: Font,
}

pub struct Fonts(Vec<Loaded>);

/// Fonts ready to measure and shape text with. Getting them ready is the slow part.
pub struct Shaper<'a>(Vec<Option<Face<'a>>>);

/// Glyphs from one font, next to each other on a line.
#[derive(Clone)]
pub struct Run {
    pub font: usize,
    pub size: f32,
    pub text: String,
    pub glyphs: Vec<KrillaGlyph>,
    pub width: f32,
}

impl Fonts {
    pub fn load() -> Self {
        let bundled: [&'static [u8]; 4] = [
            include_bytes!("../fonts/NotoSans-Regular.ttf"),
            include_bytes!("../fonts/NotoSans-Bold.ttf"),
            include_bytes!("../fonts/NotoSans-Italic.ttf"),
            include_bytes!("../fonts/NotoSansMono-Regular.ttf"),
        ];
        let mut fonts: Vec<Loaded> =
            bundled.into_iter().filter_map(|data| Loaded::new(Arc::new(data), 0)).collect();
        assert_eq!(fonts.len(), bundled.len(), "the bundled fonts are valid");
        fonts.extend(SYSTEM.iter().filter_map(|(path, index)| {
            let data = std::fs::read(path).ok()?;
            Loaded::new(Arc::new(data), *index)
        }));
        Self(fonts)
    }

    pub fn font(&self, n: usize) -> Font {
        self.0[n].font.clone()
    }

    pub fn shaper(&self) -> Shaper<'_> {
        Shaper(self.0.iter().map(|f| Face::from_slice((*f.data).as_ref(), f.index)).collect())
    }
}

impl Shaper<'_> {
    /// Shapes `text`, which has no line breaks, switching fonts where one lacks a character.
    pub fn shape(&self, text: &str, style: Style, size: f32) -> Vec<Run> {
        let faces = &self.0;
        let preferred = style as usize;
        let order = || std::iter::once(preferred).chain((0..faces.len()).filter(move |n| *n != preferred));
        let has = |n: usize, c: char| faces[n].as_ref().is_some_and(|f| f.glyph_index(c).is_some());

        let mut parts: Vec<(usize, String)> = Vec::new();
        for c in text.chars().filter(|c| !c.is_control()) {
            // Marks that change the character before them stay in its font.
            let joins = matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}');
            let font = match parts.last() {
                Some((font, _)) if joins || (c != ' ' && *font == preferred && has(*font, c)) => *font,
                _ => order().find(|n| has(*n, c)).unwrap_or(preferred),
            };
            match parts.last_mut() {
                Some((last, part)) if *last == font => part.push(c),
                _ => parts.push((font, c.to_string())),
            }
        }
        parts
            .into_iter()
            .filter_map(|(font, text)| {
                let face = faces[font].as_ref()?;
                let mut buffer = UnicodeBuffer::new();
                buffer.push_str(&text);
                buffer.guess_segment_properties();
                let shaped = rustybuzz::shape(face, &[], buffer);
                let em = face.units_per_em() as f32;
                let infos = shaped.glyph_infos();
                // Which characters each glyph stands for, so the PDF's text can be copied.
                let mut starts: Vec<usize> = infos.iter().map(|i| i.cluster as usize).collect();
                starts.push(text.len());
                starts.sort_unstable();
                let glyphs: Vec<KrillaGlyph> = infos
                    .iter()
                    .zip(shaped.glyph_positions())
                    .map(|(info, at)| {
                        let start = info.cluster as usize;
                        let end = starts[starts.partition_point(|s| *s <= start).min(starts.len() - 1)];
                        KrillaGlyph::new(
                            GlyphId::new(info.glyph_id),
                            at.x_advance as f32 / em,
                            at.x_offset as f32 / em,
                            at.y_offset as f32 / em,
                            at.y_advance as f32 / em,
                            start..end,
                            None,
                        )
                    })
                    .collect();
                let width = shaped.glyph_positions().iter().map(|p| p.x_advance as f32 / em * size).sum();
                Some(Run { font, size, text, glyphs, width })
            })
            .collect()
    }
}

impl Loaded {
    fn new(data: Data, index: u32) -> Option<Self> {
        Face::from_slice((*data).as_ref(), index)?;
        let font = Font::new(krilla::Data::from(data.clone()), index)?;
        Some(Self { data, index, font })
    }
}
