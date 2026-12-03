use std::fs;
use std::path::{Path, PathBuf};
use std::fmt::Debug;
use fxhash::FxHashMap;
use lazy_static::lazy_static;
use kl_hyphenate::{Standard, Language, Load};
use crate::color::Color;
use crate::geom::{Point, Rectangle, Edge};
use crate::font::{FontFamily, Font, RenderPlan};
pub use crate::metadata::TextAlign;
use crate::color::BLACK;

pub const DEFAULT_HYPH_LANG: &str = "en";

#[derive(Debug, Clone)]
pub struct RootData {
    pub start_offset: usize,
    pub spine_dir: PathBuf,
    pub rect: Rectangle,
}

#[derive(Debug, Clone)]
pub struct DrawState {
    pub position: Point,
    pub floats: FxHashMap<usize, Vec<Rectangle>>,
    pub prefix: Option<String>,
    pub min_column_widths: Vec<i32>,
    pub max_column_widths: Vec<i32>,
    pub column_widths: Vec<i32>,
    pub center_table: bool,
}

impl Default for DrawState {
    fn default() -> Self {
        DrawState {
            position: Point::default(),
            floats: FxHashMap::default(),
            prefix: None,
            min_column_widths: Vec::new(),
            max_column_widths: Vec::new(),
            column_widths: Vec::new(),
            center_table: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StyleData {
    pub display: Display,
    pub visibility: Visibility,
    pub float: Option<Float>,
    pub width: i32,
    pub height: i32,
    pub min_width: i32,
    pub max_width: Option<i32>,
    pub min_height: i32,
    pub max_height: Option<i32>,
    pub margin: Edge,
    pub auto_margins: [bool; 2],
    pub margin_top_strut: MarginStrut,
    pub margin_bottom_strut: MarginStrut,
    pub padding: Edge,
    pub background: Option<Color>,
    pub borders: [Border; 4],
    pub relative_offset: Point,
    pub start_x: i32,
    pub end_x: i32,
    pub retain_whitespace: bool,
    pub text_align: TextAlign,
    pub text_indent: i32,
    pub text_indent_ratio: Option<f32>,
    pub line_height: i32,
    pub line_height_ratio: Option<f32>,
    pub root_font_size: f32,
    pub definite_height: Option<i32>,
    pub language: Option<String>,
    pub font_kind: FontKind,
    pub font_style: FontStyle,
    pub font_weight: FontWeight,
    pub font_size: f32,
    pub font_features: Option<Vec<String>>,
    pub color: Color,
    pub letter_spacing: i32,
    pub word_spacing: WordSpacing,
    pub vertical_align: i32,
    pub list_style_type: Option<ListStyleType>,
    pub uri: Option<String>,
}

#[derive(Debug, Copy, Clone, Default)]
pub struct Border {
    pub width: i32,
    // 0 = solid, 1 = dotted, 2 = dashed.
    pub pattern: u8,
    pub color: Option<Color>,
}

#[derive(Debug, Copy, Clone)]
pub enum WordSpacing {
    Normal,
    Length(i32),
    Ratio(f32),
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Float {
    Left,
    Right,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Display {
    Block,
    Inline,
    InlineTable,
    None,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum ListStyleType {
    Disc,
    Circle,
    Square,
    Decimal,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
    LowerGreek,
    UpperGreek,
    None,
}

#[derive(Debug, Clone)]
pub struct ChildArtifact {
    // Cell decoration is deferred until the row height is known.
    pub cell_style: Option<StyleData>,
    pub sibling_style: SiblingStyle,
    pub rects: Vec<Option<Rectangle>>,
}

#[derive(Debug, Clone)]
pub struct SiblingStyle {
    pub bottom_margin: MarginStrut,
    pub padding: Edge,
    pub margin: Edge,
}

#[derive(Debug, Clone)]
pub struct LineStats {
    pub width: i32,
    pub merged_width: i32,
    pub glues_count: usize,
    pub started: bool,
}

impl Default for LineStats {
    fn default() -> Self {
        LineStats {
            width: 0,
            merged_width: 0,
            glues_count: 0,
            started: false,
        }
    }
}

impl Default for SiblingStyle {
    fn default() -> Self {
        SiblingStyle {
            bottom_margin: MarginStrut::default(),
            padding: Edge::default(),
            margin: Edge::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoopContext {
    pub index: usize,
    pub sibling_style: SiblingStyle,
    pub is_first: bool,
    pub is_last: bool,
}

impl Default for LoopContext {
    fn default() -> Self {
        LoopContext {
            index: 0,
            sibling_style: SiblingStyle::default(),
            is_first: false,
            is_last: false,
        }
    }
}

impl Default for StyleData {
    fn default() -> Self {
        StyleData {
            display: Display::Block,
            visibility: Visibility::Visible,
            float: None,
            width: 0,
            height: 0,
            min_width: 0,
            max_width: None,
            min_height: 0,
            max_height: None,
            margin: Edge::default(),
            auto_margins: [false; 2],
            margin_top_strut: MarginStrut::default(),
            margin_bottom_strut: MarginStrut::default(),
            padding: Edge::default(),
            background: None,
            borders: [Border::default(); 4],
            relative_offset: Point::default(),
            start_x: 0,
            end_x: 0,
            retain_whitespace: false,
            text_align: TextAlign::Left,
            text_indent: 0,
            text_indent_ratio: None,
            line_height: 0,
            line_height_ratio: None,
            root_font_size: 0.0,
            definite_height: None,
            language: None,
            font_kind: FontKind::Serif,
            font_style: FontStyle::Normal,
            font_weight: FontWeight::Normal,
            font_size: 0.0,
            font_features: None,
            color: BLACK,
            letter_spacing: 0,
            word_spacing: WordSpacing::Normal,
            vertical_align: 0,
            list_style_type: None,
            uri: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum InlineMaterial {
    Text(TextMaterial),
    Image(ImageMaterial),
    Float(FloatMaterial),
    Glue(GlueMaterial),
    Penalty(PenaltyMaterial),
    Box(i32),
    LineBreak,
}

impl InlineMaterial {
    pub fn offset(&self) -> Option<usize> {
        match self {
            InlineMaterial::Text(TextMaterial { offset, .. }) |
            InlineMaterial::Image(ImageMaterial { offset, .. }) |
            InlineMaterial::Float(FloatMaterial { offset, .. }) => Some(*offset),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            InlineMaterial::Text(TextMaterial { ref text, .. }) => Some(text),
            _ => None,
        }
    }

    /// An image that sits on the line like a word: a space beside it is a break opportunity.
    pub fn is_inline_image(&self) -> bool {
        matches!(self, InlineMaterial::Image(ImageMaterial { style, .. })
                 if style.display != Display::Block && style.float.is_none())
    }
}

#[derive(Debug, Clone)]
pub struct TextMaterial {
    pub offset: usize,
    pub text: String,
    pub style: StyleData,
}

#[derive(Debug, Clone)]
pub struct ImageMaterial {
    pub offset: usize,
    pub path: String,
    pub style: StyleData,
}

#[derive(Debug, Clone)]
pub struct FloatMaterial {
    pub offset: usize,
    pub inlines: Vec<InlineMaterial>,
    pub style: StyleData,
}

#[derive(Debug, Clone)]
pub struct FloatElement {
    pub width: i32,
    pub height: i32,
    pub margin: Edge,
    pub side: Float,
    pub commands: Vec<DrawCommand>,
}

#[derive(Debug, Clone)]
pub struct GlueMaterial {
    pub width: i32,
    pub stretch: i32,
    pub shrink: i32,
}

#[derive(Debug, Clone)]
pub struct PenaltyMaterial {
    pub width: i32,
    pub penalty: i32,
    pub flagged: bool,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum FontKind {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
}

#[derive(Debug, Copy, Clone)]
pub enum FontStyle {
    Normal,
    Italic,
}

#[derive(Debug, Copy, Clone)]
pub enum FontWeight {
    Normal,
    Bold,
}

pub struct Fonts {
    pub serif: FontFamily,
    pub sans_serif: FontFamily,
    pub monospace: FontFamily,
    pub cursive: Font,
    pub fantasy: Font,
}

impl Fonts {
    pub fn get_mut(&mut self, font_kind: FontKind, font_style: FontStyle, font_weight: FontWeight) -> &mut Font {
        match font_kind {
            FontKind::Serif => {
                match (font_style, font_weight) {
                    (FontStyle::Normal, FontWeight::Normal) => &mut self.serif.regular,
                    (FontStyle::Normal, FontWeight::Bold) => &mut self.serif.bold,
                    (FontStyle::Italic, FontWeight::Normal) => &mut self.serif.italic,
                    (FontStyle::Italic, FontWeight::Bold) => &mut self.serif.bold_italic,
                }
            },
            FontKind::SansSerif => {
                match (font_style, font_weight) {
                    (FontStyle::Normal, FontWeight::Normal) => &mut self.sans_serif.regular,
                    (FontStyle::Normal, FontWeight::Bold) => &mut self.sans_serif.bold,
                    (FontStyle::Italic, FontWeight::Normal) => &mut self.sans_serif.italic,
                    (FontStyle::Italic, FontWeight::Bold) => &mut self.sans_serif.bold_italic,
                }
            },
            FontKind::Monospace => {
                match (font_style, font_weight) {
                    (FontStyle::Normal, FontWeight::Normal) => &mut self.monospace.regular,
                    (FontStyle::Normal, FontWeight::Bold) => &mut self.monospace.bold,
                    (FontStyle::Italic, FontWeight::Normal) => &mut self.monospace.italic,
                    (FontStyle::Italic, FontWeight::Bold) => &mut self.monospace.bold_italic,
                }
            },
            FontKind::Cursive => &mut self.cursive,
            FontKind::Fantasy => &mut self.fantasy,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ParagraphElement {
    Text(TextElement),
    Image(ImageElement),
    Nothing,
}

#[derive(Debug, Clone)]
pub struct TextElement {
    pub offset: usize,
    pub language: Option<String>,
    pub text: String,
    pub plan: RenderPlan,
    pub font_features: Option<Vec<String>>,
    pub font_kind: FontKind,
    pub font_style: FontStyle,
    pub font_weight: FontWeight,
    pub font_size: u32,
    pub ascender: i32,
    pub descender: i32,
    pub letter_spacing: i32,
    pub vertical_align: i32,
    pub color: Color,
    pub background: Option<Color>,
    pub float: Option<Float>,  // handle float for text
    pub margin: Edge,
    pub uri: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImageElement {
    pub offset: usize,
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub vertical_align: i32,
    pub relative_offset: Point,
    pub display: Display,
    pub margin: Edge,
    pub float: Option<Float>,
    pub path: String,
    pub uri: Option<String>,
}

#[derive(Debug, Clone)]
pub enum DrawCommand {
    Text(TextCommand),
    ExtraText(TextCommand),
    Image(ImageCommand),
    Background(BackgroundCommand),
    Marker(usize),
}

#[derive(Debug, Clone)]
pub struct BackgroundCommand {
    pub offset: usize,
    pub position: Point,
    pub rect: Rectangle,
    pub color: Color,
}

#[derive(Debug, Clone)]
pub struct TextCommand {
    pub offset: usize,
    pub position: Point,
    pub text: String,
    pub plan: RenderPlan,
    pub font_kind: FontKind,
    pub font_style: FontStyle,
    pub font_weight: FontWeight,
    pub font_size: u32,
    pub color: Color,
    pub uri: Option<String>,
    pub rect: Rectangle,
}

#[derive(Debug, Clone)]
pub struct ImageCommand {
    pub offset: usize,
    pub position: Point,
    pub scale: f32,
    pub path: String,
    pub uri: Option<String>,
    pub rect: Rectangle,
}

impl DrawCommand {
    pub fn offset(&self) -> usize {
        match *self {
            DrawCommand::Text(TextCommand { offset, .. }) => offset,
            DrawCommand::ExtraText(TextCommand { offset, .. }) => offset,
            DrawCommand::Image(ImageCommand { offset, .. }) => offset,
            DrawCommand::Background(BackgroundCommand { offset, .. }) => offset,
            DrawCommand::Marker(offset) => offset,
        }
    }

    pub fn rect(&self) -> Option<Rectangle> {
        match *self {
            DrawCommand::Text(TextCommand { rect, .. }) => Some(rect),
            DrawCommand::ExtraText(TextCommand { rect, .. }) => Some(rect),
            DrawCommand::Image(ImageCommand { rect, .. }) => Some(rect),
            DrawCommand::Background(BackgroundCommand { rect, .. }) => Some(rect),
            _ => None,
        }
    }

    pub fn position_mut(&mut self) -> Option<&mut Point> {
        match *self {
            DrawCommand::Text(TextCommand { ref mut position, .. }) => Some(position),
            DrawCommand::ExtraText(TextCommand { ref mut position, .. }) => Some(position),
            DrawCommand::Image(ImageCommand { ref mut position, .. }) => Some(position),
            DrawCommand::Background(BackgroundCommand { ref mut position, .. }) => Some(position),
            _ => None,
        }
    }

    pub fn translate(&mut self, delta: Point) {
        if let Some(position) = self.position_mut() {
            *position += delta;
        }
        let rect = match self {
            DrawCommand::Text(command) | DrawCommand::ExtraText(command) => &mut command.rect,
            DrawCommand::Image(command) => &mut command.rect,
            DrawCommand::Background(command) => &mut command.rect,
            DrawCommand::Marker(..) => return,
        };
        rect.min += delta;
        rect.max += delta;
    }

    pub fn add_offset(&mut self, delta: usize) {
        let offset = match self {
            DrawCommand::Text(command) | DrawCommand::ExtraText(command) => &mut command.offset,
            DrawCommand::Image(command) => &mut command.offset,
            DrawCommand::Background(command) => &mut command.offset,
            DrawCommand::Marker(offset) => offset,
        };
        *offset += delta;
    }
}

// Keep both extrema until the whole adjoining-margin group is resolved.
// Adding a negative margin must not lose the positive part for the next sibling.
#[derive(Debug, Copy, Clone, Default)]
pub struct MarginStrut {
    positive: i32,
    negative: i32,
}

impl MarginStrut {
    pub fn new(value: i32) -> Self { Self { positive: value.max(0), negative: value.min(0) } }
    pub fn merge(&mut self, other: Self) {
        self.positive = self.positive.max(other.positive);
        self.negative = self.negative.min(other.negative);
    }
    pub fn value(self) -> i32 { self.positive + self.negative }
}

pub fn collapse_margins(a: i32, b: i32) -> i32 {
    if a >= 0 && b >= 0 {
        a.max(b)
    } else if a < 0 && b < 0 {
        a.min(b)
    } else {
        a + b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hyph_lang() {
        assert_eq!(hyph_lang("zh-latn-pinyin"), Some(Language::Chinese));
        assert_eq!(hyph_lang("EN"), Some(Language::EnglishUS));
        assert_eq!(hyph_lang("en-GB"), Some(Language::EnglishGB));
        assert_eq!(hyph_lang("DE-ZZZ"), Some(Language::German1996));
        assert_eq!(hyph_lang("de-CH-uuu"), Some(Language::GermanSwiss));
        assert_eq!(hyph_lang("y"), None);
    }
}

pub fn hyph_lang(name: &str) -> Option<Language> {
    HYPHENATION_LANGUAGES.get(name).or_else(|| {
        HYPHENATION_LANGUAGES.get(name.to_lowercase().as_str())
    }).or_else(|| {
        let name_lc = name.to_lowercase();
        let mut s = name_lc.as_str();
        while let Some(index) = s.rfind('-') {
            s = &s[..index];
            let opt = HYPHENATION_LANGUAGES.get(s);
            if opt.is_some() {
                return opt;
            }
        }
        None
    }).cloned()
}

lazy_static! {
pub static ref HYPHENATION_LANGUAGES: FxHashMap<&'static str, Language> = [
    ("af", Language::Afrikaans),
    ("hy", Language::Armenian),
    ("as", Language::Assamese),
    ("eu", Language::Basque),
    ("be", Language::Belarusian),
    ("bn", Language::Bengali),
    ("bg", Language::Bulgarian),
    ("ca", Language::Catalan),
    ("zh-latn-pinyin", Language::Chinese),
    ("cop", Language::Coptic),
    ("hr", Language::Croatian),
    ("cs", Language::Czech),
    ("da", Language::Danish),
    ("nl", Language::Dutch),
    ("en-gb", Language::EnglishGB),
    ("en-us", Language::EnglishUS),
    ("en", Language::EnglishUS),
    ("eo", Language::Esperanto),
    ("et", Language::Estonian),
    ("mul-ethi", Language::Ethiopic),
    ("fi", Language::Finnish),
    ("fr", Language::French),
    ("fur", Language::Friulan),
    ("gl", Language::Galician),
    ("ka", Language::Georgian),
    ("de", Language::German1996),
    ("de-1901", Language::German1901),
    ("de-1996", Language::German1996),
    ("de-ch-1901", Language::GermanSwiss),
    ("de-ch", Language::GermanSwiss),
    ("grc", Language::GreekAncient),
    ("el-monoton", Language::GreekMono),
    ("el-polyton", Language::GreekPoly),
    ("gu", Language::Gujarati),
    ("hi", Language::Hindi),
    ("hu", Language::Hungarian),
    ("is", Language::Icelandic),
    ("id", Language::Indonesian),
    ("ia", Language::Interlingua),
    ("ga", Language::Irish),
    ("it", Language::Italian),
    ("kn", Language::Kannada),
    ("kmr", Language::Kurmanji),
    ("la", Language::Latin),
    ("la-x-classic", Language::LatinClassic),
    ("la-x-liturgic", Language::LatinLiturgical),
    ("lv", Language::Latvian),
    ("lt", Language::Lithuanian),
    ("mk", Language::Macedonian),
    ("ml", Language::Malayalam),
    ("mr", Language::Marathi),
    ("mn-cyrl", Language::Mongolian),
    ("nb", Language::NorwegianBokmal),
    ("nn", Language::NorwegianNynorsk),
    ("oc", Language::Occitan),
    ("or", Language::Oriya),
    ("pi", Language::Pali),
    ("pa", Language::Panjabi),
    ("pms", Language::Piedmontese),
    ("pl", Language::Polish),
    ("pt", Language::Portuguese),
    ("ro", Language::Romanian),
    ("rm", Language::Romansh),
    ("ru", Language::Russian),
    ("sa", Language::Sanskrit),
    ("sr-cyrl", Language::SerbianCyrillic),
    ("sh-cyrl", Language::SerbocroatianCyrillic),
    ("sh-latn", Language::SerbocroatianLatin),
    ("cu", Language::SlavonicChurch),
    ("sk", Language::Slovak),
    ("sl", Language::Slovenian),
    ("es", Language::Spanish),
    ("sv", Language::Swedish),
    ("ta", Language::Tamil),
    ("te", Language::Telugu),
    ("th", Language::Thai),
    ("tr", Language::Turkish),
    ("tk", Language::Turkmen),
    ("uk", Language::Ukrainian),
    ("hsb", Language::Uppersorbian),
    ("cy", Language::Welsh)].iter().cloned().collect();

pub static ref HYPHENATION_PATTERNS: FxHashMap<Language, Standard> = {
    let mut map = FxHashMap::default();
    for lang in HYPHENATION_LANGUAGES.values() {
        if map.contains_key(lang) {
            continue;
        }
        let base = Path::new("hyphenation-patterns")
                        .join(lang.code());
        let path = base.with_extension("standard.bincode");
        if let Ok(mut patterns) = Standard::from_path(*lang, path) {
            let path = base.with_extension("bounds");
            if let Ok(pair) = fs::read_to_string(path) {
                let bounds = pair.trim_end().split(' ')
                                 .filter_map(|s| s.parse().ok())
                                 .collect::<Vec<usize>>();
                if bounds.len() == 2 {
                    patterns.minima.0 = bounds[0];
                    patterns.minima.1 = bounds[1];
                }
            }
            map.insert(*lang, patterns);
        }
    }
    map
};

pub static ref EM_SPACE_RATIOS: FxHashMap<char, f32> = [
    // En quad.
    ('\u{2000}', 0.5),
    // Em quad.
    ('\u{2001}', 1.0),
    // En space.
    ('\u{2002}', 0.5),
    // Em space.
    ('\u{2003}', 1.0),
    // Three-per-em space.
    ('\u{2004}', 0.33),
    // Four-per-em space.
    ('\u{2005}', 0.25),
    // Six-per-em space.
    ('\u{2006}', 0.16)].iter().cloned().collect();

pub static ref WORD_SPACE_RATIOS: FxHashMap<char, f32> = [
    // Tabulation
    ('\t', 4.0),
    // No-break space
    ('\u{00A0}', 1.0),
    // Narrow no-break space
    ('\u{202F}', 0.5),
    // Thin space.
    ('\u{2009}', 0.5),
    // Hair space.
    ('\u{200A}', 0.25)].iter().cloned().collect();
}

pub const FONT_SPACES: &str = " \u{2007}\u{2008}";
