//! Fonts for the engine: `@font-face` and system font matching, per-character
//! fallback, shaping and the metrics Chrome derives from a font.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::style::ComputedStyle;
use crate::gridfit::GridFit;
use crate::sfnt::{Face, FontFile, PathCommand};
use crate::shape::{self, Feature};
use crate::woff2;

/// One `@font-face` rule with its font data.
#[derive(Debug, Clone)]
pub struct WebFont {
    /// The family name, lowercased.
    pub family: String,
    /// The range of weights the face covers.
    pub weight: (f32, f32),
    /// Whether the face is italic.
    pub italic: bool,
    /// The code point ranges the face may be used for. Empty means all.
    pub ranges: Vec<(u32, u32)>,
    /// The font file, which may be WOFF2.
    pub data: Rc<Vec<u8>>,
}

struct Source {
    family: String,
    weight: (f32, f32),
    italic: bool,
    ranges: Vec<(u32, u32)>,
    file: FontFile,
    /// The `wght` axis range, when the font is variable.
    wght_axis: Option<(f32, f32)>,
    has_opsz: bool,
    /// Apple's tracking table: sizes in points and the tracking, in font units, at each.
    tracking: Vec<(f32, f32)>,
}

/// Reads the horizontal, normal-track entries of a `trak` table.
fn tracking_table(file: &FontFile) -> Vec<(f32, f32)> {
    let read = || -> Option<Vec<(f32, f32)>> {
        let table = file.table(b"trak")?;
        let u16_at = |offset: usize| {
            Some(u16::from_be_bytes(
                table.get(offset..offset + 2)?.try_into().ok()?,
            ))
        };
        let i32_at = |offset: usize| {
            Some(i32::from_be_bytes(
                table.get(offset..offset + 4)?.try_into().ok()?,
            ))
        };
        let data = usize::from(u16_at(6)?);
        if data == 0 {
            return None;
        }
        let tracks = usize::from(u16_at(data)?);
        let sizes = usize::from(u16_at(data + 2)?);
        let size_table = i32_at(data + 4)? as usize;
        // The entry for track 0.0 is the one text is set with by default.
        let entry = (0..tracks)
            .map(|index| data + 8 + index * 8)
            .find(|&entry| i32_at(entry) == Some(0))?;
        let values = usize::from(u16_at(entry + 6)?);
        (0..sizes)
            .map(|index| {
                let size = i32_at(size_table + index * 4)? as f32 / 65536.0;
                let value = u16_at(values + index * 2)? as i16;
                Some((size, f32::from(value)))
            })
            .collect()
    };
    read().unwrap_or_default()
}

fn tracking_at(table: &[(f32, f32)], size: f32) -> f32 {
    let (Some(first), Some(last)) = (table.first(), table.last()) else {
        return 0.0;
    };
    if size <= first.0 {
        return first.1;
    }
    if size >= last.0 {
        return last.1;
    }
    for pair in table.windows(2) {
        let ((low, a), (high, b)) = (pair[0], pair[1]);
        if size <= high {
            return a + (b - a) * (size - low) / (high - low).max(f32::EPSILON);
        }
    }
    last.1
}

/// The source, its weight and optical size, and what is made up for.
type InstanceKey = (usize, i32, i32, bool, bool);

struct Instance {
    source: usize,
    face: Face,
    fit: std::cell::OnceCell<Option<GridFit>>,
    /// Whether strokes are made thicker, for want of a bold font.
    bold: bool,
    /// Whether glyphs are slanted, for want of an italic one.
    slanted: bool,
}

/// A positioned glyph of shaped text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    /// The font instance, as an index into the context.
    pub font: usize,
    /// The glyph id.
    pub id: u16,
    /// The pen position of the glyph, in pixels from the start of the text.
    pub x: f32,
    /// Vertical offset, in pixels upwards.
    pub y: f32,
    /// How far the pen moves after the glyph, including letter spacing.
    pub advance: f32,
    /// The byte offset in the text of the first character the glyph stands for.
    pub cluster: u32,
}

/// Text shaped at one font size.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapedText {
    /// The text that was shaped.
    pub text: String,
    /// The glyphs, in visual order.
    pub glyphs: Vec<Glyph>,
    /// The total advance.
    pub width: f32,
    /// The font size in pixels.
    pub size: f32,
}

/// The font measurements layout uses, as Chrome computes them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FontMetrics {
    /// The ascent, rounded to a whole pixel.
    pub ascent: f32,
    /// The descent, rounded to a whole pixel.
    pub descent: f32,
    /// The line gap.
    pub line_gap: f32,
    /// Ascent plus descent plus line gap, each rounded.
    pub line_spacing: f32,
    /// The height of a lower-case x.
    pub x_height: f32,
    /// The typical character advance, used to size form fields.
    pub average_char_width: f32,
    /// The width of the widest character.
    pub widest_char: f32,
    /// How far below the baseline the underline's centre sits.
    pub underline_offset: f32,
    /// The underline's thickness.
    pub underline_thickness: f32,
}

/// The fonts available to one page.
pub struct FontContext {
    sources: RefCell<Vec<Source>>,
    instances: RefCell<Vec<Instance>>,
    instance_keys: RefCell<HashMap<InstanceKey, usize>>,
    system_loaded: RefCell<HashMap<String, Vec<usize>>>,
    selection: RefCell<HashMap<SelectionKey, Option<usize>>>,
    shaped: RefCell<HashMap<ShapeKey, HashMap<String, Rc<ShapedText>>>>,
    shaped_count: std::cell::Cell<usize>,
    web_count: usize,
}

/// Families, weight, slant, size and character.
type SelectionKey = (Rc<Vec<String>>, i32, bool, i32, char);

/// Everything about a style that shaping depends on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ShapeKey {
    family: Rc<Vec<String>>,
    features: Rc<Vec<([u8; 4], u32)>>,
    /// Weight, size, letter spacing and word spacing, as bits.
    numbers: [u32; 4],
    italic: bool,
    tabular: bool,
}

/// How many shaped texts are kept before starting over.
const MAX_SHAPED: usize = 20_000;

impl std::fmt::Debug for FontContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontContext({} sources)", self.sources.borrow().len())
    }
}

const SYSTEM_FAMILIES: &[(&[&str], &[&str])] = &[
    (
        &[
            "system-ui",
            "-apple-system",
            "blinkmacsystemfont",
            "ui-sans-serif",
            ".sf ns",
        ],
        &[
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/SFNSItalic.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ],
    ),
    (
        &["sans-serif", "helvetica"],
        &[
            "/System/Library/Fonts/Helvetica.ttc",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Italic.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ],
    ),
    (
        &["helvetica neue"],
        &["/System/Library/Fonts/HelveticaNeue.ttc"],
    ),
    (
        &["arial"],
        &[
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/System/Library/Fonts/Supplemental/Arial Italic.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold Italic.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ],
    ),
    (
        &["serif", "times"],
        &[
            "/System/Library/Fonts/Times.ttc",
            "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
        ],
    ),
    (
        &["times new roman"],
        &[
            "/System/Library/Fonts/Supplemental/Times New Roman.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman Bold.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman Italic.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman Bold Italic.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf",
        ],
    ),
    (
        &["monospace", "menlo", "ui-monospace"],
        &[
            "/System/Library/Fonts/Menlo.ttc",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ],
    ),
    (
        &["courier"],
        &[
            "/System/Library/Fonts/Courier.ttc",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ],
    ),
    (
        &["courier new"],
        &[
            "/System/Library/Fonts/Supplemental/Courier New.ttf",
            "/System/Library/Fonts/Supplemental/Courier New Bold.ttf",
            "/System/Library/Fonts/Supplemental/Courier New Italic.ttf",
            "/System/Library/Fonts/Supplemental/Courier New Bold Italic.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ],
    ),
    (&["monaco"], &["/System/Library/Fonts/Monaco.ttf"]),
    (
        &["sfmono-regular", "sf mono"],
        &[
            "/System/Library/Fonts/SFNSMono.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ],
    ),
    (
        &["georgia"],
        &[
            "/System/Library/Fonts/Supplemental/Georgia.ttf",
            "/System/Library/Fonts/Supplemental/Georgia Bold.ttf",
            "/System/Library/Fonts/Supplemental/Georgia Italic.ttf",
            "/System/Library/Fonts/Supplemental/Georgia Bold Italic.ttf",
        ],
    ),
    (
        &["verdana"],
        &[
            "/System/Library/Fonts/Supplemental/Verdana.ttf",
            "/System/Library/Fonts/Supplemental/Verdana Bold.ttf",
            "/System/Library/Fonts/Supplemental/Verdana Italic.ttf",
            "/System/Library/Fonts/Supplemental/Verdana Bold Italic.ttf",
        ],
    ),
    (
        &["trebuchet ms"],
        &[
            "/System/Library/Fonts/Supplemental/Trebuchet MS.ttf",
            "/System/Library/Fonts/Supplemental/Trebuchet MS Bold.ttf",
            "/System/Library/Fonts/Supplemental/Trebuchet MS Italic.ttf",
            "/System/Library/Fonts/Supplemental/Trebuchet MS Bold Italic.ttf",
        ],
    ),
    (
        &["tahoma"],
        &[
            "/System/Library/Fonts/Supplemental/Tahoma.ttf",
            "/System/Library/Fonts/Supplemental/Tahoma Bold.ttf",
        ],
    ),
    (
        &["impact"],
        &["/System/Library/Fonts/Supplemental/Impact.ttf"],
    ),
    (
        &["arial black"],
        &["/System/Library/Fonts/Supplemental/Arial Black.ttf"],
    ),
    (
        &["comic sans ms", "cursive"],
        &[
            "/System/Library/Fonts/Supplemental/Comic Sans MS.ttf",
            "/System/Library/Fonts/Supplemental/Comic Sans MS Bold.ttf",
        ],
    ),
    (
        &["lucida grande"],
        &["/System/Library/Fonts/LucidaGrande.ttc"],
    ),
    (&["avenir"], &["/System/Library/Fonts/Avenir.ttc"]),
    (&["avenir next"], &["/System/Library/Fonts/Avenir Next.ttc"]),
    (&["optima"], &["/System/Library/Fonts/Optima.ttc"]),
    (&["palatino"], &["/System/Library/Fonts/Palatino.ttc"]),
    (
        &["gill sans"],
        &["/System/Library/Fonts/Supplemental/GillSans.ttc"],
    ),
    (
        &["rockwell"],
        &["/System/Library/Fonts/Supplemental/Rockwell.ttc"],
    ),
    (
        &["ui-serif", "new york"],
        &[
            "/System/Library/Fonts/NewYork.ttf",
            "/System/Library/Fonts/NewYorkItalic.ttf",
        ],
    ),
    (
        &["hiragino sans"],
        &["/System/Library/Fonts/Hiragino Sans GB.ttc"],
    ),
    (
        &["apple sd gothic neo"],
        &["/System/Library/Fonts/AppleSDGothicNeo.ttc"],
    ),
    (
        &["arial unicode ms"],
        &["/System/Library/Fonts/Supplemental/Arial Unicode.ttf"],
    ),
    (
        &["apple symbols"],
        &["/System/Library/Fonts/Apple Symbols.ttf"],
    ),
];

/// Families tried, in order, for characters the styled families lack.
const LAST_RESORT: &[&str] = &[
    "serif",
    "system-ui",
    "sans-serif",
    "apple symbols",
    "monospace",
    "arial",
    "hiragino sans",
    "apple sd gothic neo",
    "arial unicode ms",
];

/// The families whose ascent browsers on this system add to, to match what pages were made with.
const RAISED: &[&str] = &["sans-serif", "helvetica", "serif", "times", "courier"];

impl FontContext {
    /// A context with the given web fonts. System fonts load when first asked for.
    pub fn new(web_fonts: &[WebFont]) -> Self {
        let mut sources = Vec::new();
        for font in web_fonts {
            let bytes = if woff2::is_woff2(&font.data) {
                match woff2::decode(&font.data) {
                    Some(decoded) => decoded,
                    None => continue,
                }
            } else {
                (*font.data).clone()
            };
            let Some(file) = FontFile::parse(bytes, 0) else {
                continue;
            };
            sources.push(source(
                file,
                font.family.clone(),
                Some(font.weight),
                Some(font.italic),
                font.ranges.clone(),
            ));
        }
        Self {
            shaped: RefCell::default(),
            shaped_count: std::cell::Cell::new(0),
            web_count: sources.len(),
            sources: RefCell::new(sources),
            instances: RefCell::default(),
            instance_keys: RefCell::default(),
            system_loaded: RefCell::default(),
            selection: RefCell::default(),
        }
    }

    /// The sources of a system family, loading its files on first use.
    fn system_family(&self, family: &str) -> Vec<usize> {
        if let Some(found) = self.system_loaded.borrow().get(family) {
            return found.clone();
        }
        let mut indexes = Vec::new();
        if let Some((_, paths)) = SYSTEM_FAMILIES
            .iter()
            .find(|(names, _)| names.contains(&family))
        {
            for path in *paths {
                if path.starts_with("/usr") && !indexes.is_empty() {
                    break;
                }
                let Ok(data) = std::fs::read(path) else {
                    continue;
                };
                let data = Rc::new(data);
                for index in 0..16 {
                    let Some(file) = FontFile::parse((*data).clone(), index) else {
                        break;
                    };
                    let mut sources = self.sources.borrow_mut();
                    indexes.push(sources.len());
                    sources.push(source(file, family.to_owned(), None, None, Vec::new()));
                    if !path.ends_with(".ttc") {
                        break;
                    }
                }
                // One platform's files are enough, and a collection holds the whole family.
                if !indexes.is_empty() && path.ends_with(".ttc") {
                    break;
                }
            }
        }
        self.system_loaded
            .borrow_mut()
            .insert(family.to_owned(), indexes.clone());
        indexes
    }

    /// Picks the best source among candidates for a weight and style, for one character.
    fn best(
        &self,
        candidates: &[usize],
        weight: f32,
        italic: bool,
        c: Option<char>,
    ) -> Option<usize> {
        let sources = self.sources.borrow();
        let usable: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&index| {
                let source = &sources[index];
                c.is_none_or(|c| {
                    let code = c as u32;
                    let in_range = source.ranges.is_empty()
                        || source
                            .ranges
                            .iter()
                            .any(|&(low, high)| (low..=high).contains(&code));
                    in_range && source.file.instance(&[]).glyph_id(c).is_some()
                })
            })
            .collect();
        let styled: Vec<usize> = match usable
            .iter()
            .copied()
            .filter(|&index| sources[index].italic == italic)
            .collect::<Vec<_>>()
        {
            matching if !matching.is_empty() => matching,
            _ => usable,
        };
        // CSS weight matching: inside a range is exact; otherwise prefer the nearer side.
        let distance = |source: &Source| {
            let (low, high) = source.weight;
            if (low..=high).contains(&weight) {
                return 0.0;
            }
            let (below, above) = (weight - high, low - weight);
            if below > 0.0 {
                if weight > 500.0 {
                    1000.0 + below
                } else {
                    below
                }
            } else if weight > 500.0 || (weight >= 400.0 && low <= 500.0) {
                above
            } else {
                1000.0 + above
            }
        };
        styled
            .into_iter()
            .min_by(|&a, &b| distance(&sources[a]).total_cmp(&distance(&sources[b])))
    }

    fn family_sources(&self, family: &str) -> Vec<usize> {
        let web: Vec<usize> = {
            let sources = self.sources.borrow();
            (0..self.web_count)
                .filter(|&index| sources[index].family == family)
                .collect()
        };
        if web.is_empty() {
            self.system_family(family)
        } else {
            web
        }
    }

    /// The font instance to draw `c` with, or the primary font when `c` is `None`.
    fn select(&self, style: &ComputedStyle, c: Option<char>) -> Option<usize> {
        let key = (
            Rc::clone(&style.font_family),
            style.font_weight as i32,
            style.italic,
            (style.font_size * 64.0) as i32,
            c.unwrap_or('\0'),
        );
        if let Some(found) = self.selection.borrow().get(&key) {
            return *found;
        }
        let mut chosen = None;
        let families = style
            .font_family
            .iter()
            .map(String::as_str)
            .chain(LAST_RESORT.iter().copied());
        for family in families {
            let candidates = self.family_sources(family);
            if let Some(source) = self.best(&candidates, style.font_weight, style.italic, c) {
                chosen =
                    Some(self.instance(source, style.font_weight, style.font_size, style.italic));
                break;
            }
        }
        // With nothing covering the character, the primary font draws its missing glyph.
        if chosen.is_none() && c.is_some() {
            chosen = self.select(style, None);
        }
        self.selection.borrow_mut().insert(key, chosen);
        chosen
    }

    fn instance(&self, source_index: usize, weight: f32, size: f32, italic: bool) -> usize {
        let sources = self.sources.borrow();
        let source = &sources[source_index];
        let wght = source.wght_axis.map(|(low, high)| {
            let (range_low, range_high) = source.weight;
            weight.clamp(
                range_low.max(low),
                range_high.min(high).max(range_low.max(low)),
            )
        });
        let opsz = source.has_opsz.then_some(size);
        let bold = weight >= 600.0 && wght.unwrap_or(source.weight.1) < 600.0;
        let slanted = italic && !source.italic;
        let key = (
            source_index,
            wght.map_or(-1, |w| (w * 16.0) as i32),
            opsz.map_or(-1, |o| (o * 16.0) as i32),
            bold,
            slanted,
        );
        if let Some(found) = self.instance_keys.borrow().get(&key) {
            return *found;
        }
        let mut coords = Vec::new();
        if let Some(wght) = wght {
            coords.push((*b"wght", wght));
        }
        if let Some(opsz) = opsz {
            coords.push((*b"opsz", opsz));
        }
        let face = source.file.instance(&coords);
        let mut instances = self.instances.borrow_mut();
        instances.push(Instance {
            source: source_index,
            face,
            fit: std::cell::OnceCell::new(),
            bold,
            slanted,
        });
        let index = instances.len() - 1;
        self.instance_keys.borrow_mut().insert(key, index);
        index
    }

    /// The metrics of the primary font of a style.
    pub fn metrics(&self, style: &ComputedStyle) -> FontMetrics {
        let Some(index) = self.select(style, None) else {
            return FontMetrics::default();
        };
        let instances = self.instances.borrow();
        let face = &instances[index].face;
        let raw = face.metrics();
        let scale = style.font_size / f32::from(face.units_per_em().max(1));
        // CoreText holds the ascent and descent as 16.16 fractions of the em, so
        // values that look like exact halves round either way.
        let em_fraction = |units: f32| {
            (f64::from(units) / f64::from(face.units_per_em().max(1)) * 65536.0).round() / 65536.0
        };
        let rounded =
            |units: f32| (em_fraction(units) * f64::from(style.font_size) + 0.5).floor() as f32;
        let mut ascent = rounded(raw.hhea_ascender);
        let descent = rounded(-raw.hhea_descender);
        let source = &self.sources.borrow()[instances[index].source];
        if cfg!(target_os = "macos")
            && instances[index].source >= self.web_count
            && RAISED.contains(&source.family.as_str())
        {
            ascent += ((ascent + descent) * 0.15 + 0.5).floor();
        }
        let line_gap = raw.hhea_line_gap * scale;
        let advance_of = |c: char| face.glyph_id(c).map(|glyph| face.advance(glyph) * scale);
        let x_height = raw
            .x_height
            .filter(|height| *height > 0.0)
            .map_or(ascent * 0.56, |height| height * scale);
        FontMetrics {
            ascent,
            descent,
            line_gap,
            line_spacing: ascent + descent + line_gap.round(),
            x_height,
            average_char_width: match raw.average_width > 0.0 {
                true => raw.average_width * scale,
                false => advance_of('0').unwrap_or(style.font_size * 0.5),
            },
            widest_char: raw.widest * scale,
            underline_offset: -raw.underline_position * scale,
            underline_thickness: raw.underline_thickness * scale,
        }
    }

    /// Shapes text in the fonts a style asks for, falling back per character.
    ///
    /// The result is remembered, since laying a page out again mostly shapes the same text.
    pub fn shape(&self, style: &ComputedStyle, text: &str) -> Rc<ShapedText> {
        let key = ShapeKey {
            family: Rc::clone(&style.font_family),
            features: Rc::clone(&style.font_features),
            numbers: [
                style.font_weight,
                style.font_size,
                style.letter_spacing,
                style.word_spacing,
            ]
            .map(f32::to_bits),
            italic: style.italic,
            tabular: style.tabular_nums,
        };
        if let Some(found) = self.shaped.borrow().get(&key).and_then(|map| map.get(text)) {
            return Rc::clone(found);
        }
        let shaped = Rc::new(self.shape_anew(style, text));
        let mut cache = self.shaped.borrow_mut();
        if self.shaped_count.get() >= MAX_SHAPED {
            cache.clear();
            self.shaped_count.set(0);
        }
        self.shaped_count.set(self.shaped_count.get() + 1);
        cache
            .entry(key)
            .or_default()
            .insert(text.to_owned(), Rc::clone(&shaped));
        shaped
    }

    fn shape_anew(&self, style: &ComputedStyle, text: &str) -> ShapedText {
        let mut features: Vec<Feature> = style
            .font_features
            .iter()
            .map(|&(tag, value)| Feature { tag, value })
            .collect();
        // Letter spacing switches optional ligatures off, as the CSS specification asks.
        if style.letter_spacing != 0.0 {
            for tag in [*b"liga", *b"clig"] {
                features.push(Feature { tag, value: 0 });
            }
        }
        if style.tabular_nums {
            features.push(Feature {
                tag: *b"tnum",
                value: 1,
            });
        }
        let mut glyphs = Vec::new();
        let mut pen = 0.0f32;
        let mut run_start = 0usize;
        let mut run_font: Option<usize> = None;
        let flush =
            |font: Option<usize>, range: (usize, usize), glyphs: &mut Vec<Glyph>, pen: &mut f32| {
                let Some(font) = font else {
                    return;
                };
                if range.0 == range.1 {
                    return;
                }
                let instances = self.instances.borrow();
                let face = &instances[font].face;
                let scale = style.font_size / f32::from(face.units_per_em().max(1));
                let tracking = tracking_at(
                    &self.sources.borrow()[instances[font].source].tracking,
                    style.font_size,
                ) * scale;
                for shaped in shape::shape(face, &text[range.0..range.1], &features) {
                    // Chrome takes advances from the platform at full precision and adds what shaping changed.
                    let adjustment = shaped.x_advance - face.hb_advance(shaped.glyph);
                    let advance = (face.advance(shaped.glyph) + adjustment) * scale
                        + tracking
                        + style.letter_spacing;
                    glyphs.push(Glyph {
                        font,
                        id: shaped.glyph,
                        x: *pen + shaped.x_offset * scale + tracking / 2.0,
                        y: shaped.y_offset * scale,
                        advance,
                        cluster: shaped.cluster + range.0 as u32,
                    });
                    *pen += advance;
                }
            };
        for (offset, c) in text.char_indices() {
            let font = self.select(style, Some(c));
            if font != run_font {
                flush(run_font, (run_start, offset), &mut glyphs, &mut pen);
                run_start = offset;
                run_font = font;
            }
        }
        flush(run_font, (run_start, text.len()), &mut glyphs, &mut pen);
        if style.word_spacing != 0.0 {
            let mut shift = 0.0;
            for glyph in &mut glyphs {
                glyph.x += shift;
                if text.as_bytes().get(glyph.cluster as usize) == Some(&b' ') {
                    glyph.advance += style.word_spacing;
                    shift += style.word_spacing;
                }
            }
            pen += shift;
        }
        ShapedText {
            text: text.to_owned(),
            glyphs,
            width: pen,
            size: style.font_size,
        }
    }

    /// A glyph's outline as path commands in font units, y up, with the font's units per em.
    pub fn outline(&self, font: usize, glyph: u16) -> (Vec<PathCommand>, f32) {
        let instances = self.instances.borrow();
        match instances.get(font) {
            Some(instance) => (
                instance.face.outline(glyph).to_path(),
                f32::from(instance.face.units_per_em().max(1)),
            ),
            None => (Vec::new(), 1000.0),
        }
    }

    /// A glyph's outline at `size` pixels per em, as path commands in pixels, y up, unfitted.
    pub fn outline_at(&self, font: usize, glyph: u16, size: f32) -> Vec<PathCommand> {
        let (commands, units) = self.outline(font, glyph);
        let scale = size / units;
        commands
            .into_iter()
            .map(|command| match command {
                PathCommand::MoveTo(x, y) => PathCommand::MoveTo(x * scale, y * scale),
                PathCommand::LineTo(x, y) => PathCommand::LineTo(x * scale, y * scale),
                PathCommand::QuadTo(a, b, x, y) => {
                    PathCommand::QuadTo(a * scale, b * scale, x * scale, y * scale)
                }
                PathCommand::Close => PathCommand::Close,
            })
            .collect()
    }

    /// A glyph's outline at `size` pixels per em, as path commands in pixels, y up.
    ///
    /// Web fonts get the vertical grid fitting Chrome's text shows at small whole sizes.
    /// Fonts of the system get the strokes its own text has, unless they are to be plain.
    pub fn glyph_path(&self, font: usize, glyph: u16, size: f32, plain: bool) -> Vec<PathCommand> {
        let instances = self.instances.borrow();
        let Some(instance) = instances.get(font) else {
            return Vec::new();
        };
        let face = &instance.face;
        let fit = (instance.source < self.web_count)
            .then(|| *instance.fit.get_or_init(|| GridFit::new(face)))
            .flatten();
        let made_up = instance.bold || instance.slanted;
        if let Some(fit) = fit.filter(|_| !made_up) {
            return fit.fitted_path(face, glyph, size);
        }
        let scale = size / f32::from(face.units_per_em().max(1));
        let mut outline = face.outline(glyph);
        for point in outline.contours.iter_mut().flatten() {
            point.x *= scale;
            point.y *= scale;
        }
        if cfg!(target_os = "macos") && !plain && instance.source >= self.web_count {
            let amount = (0.0105 * size - 0.015).clamp(0.0, 0.575);
            outline.embolden(amount);
        }
        if instance.bold {
            // Between these sizes the share of the size that strokes grow by shrinks.
            let along = ((size - 9.0) / (36.0 - 9.0)).clamp(0.0, 1.0);
            outline.embolden(size * (1.0 / 24.0 + (1.0 / 32.0 - 1.0 / 24.0) * along));
        }
        if instance.slanted {
            for point in outline.contours.iter_mut().flatten() {
                point.x += point.y * 0.25;
            }
        }
        outline.to_path()
    }

    /// The family name of a font instance, for debugging.
    pub fn family_of(&self, font: usize) -> String {
        let instances = self.instances.borrow();
        let sources = self.sources.borrow();
        instances
            .get(font)
            .map(|instance| sources[instance.source].family.clone())
            .unwrap_or_default()
    }
}

fn source(
    file: FontFile,
    family: String,
    weight: Option<(f32, f32)>,
    italic: Option<bool>,
    ranges: Vec<(u32, u32)>,
) -> Source {
    let axes = file.axes();
    let wght_axis = axes
        .iter()
        .find(|axis| axis.tag == *b"wght")
        .map(|axis| (axis.min, axis.max));
    let own_weight = f32::from(file.os2_weight());
    Source {
        family,
        weight: weight.unwrap_or(match wght_axis {
            Some(range) => range,
            None => (own_weight, own_weight),
        }),
        italic: italic.unwrap_or_else(|| file.is_italic()),
        ranges,
        has_opsz: axes.iter().any(|axis| axis.tag == *b"opsz"),
        wght_axis,
        tracking: tracking_table(&file),
        file,
    }
}

/// What an `@font-face` rule says.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    /// The family name, lowercased.
    pub family: String,
    /// The range of weights the face covers.
    pub weight: (f32, f32),
    /// Whether the face is italic.
    pub italic: bool,
    /// The code point ranges the face may be used for. Empty means all.
    pub ranges: Vec<(u32, u32)>,
    /// The first usable URL.
    pub url: String,
}

impl FontFace {
    /// The face with its font file.
    pub fn loaded(self, data: Vec<u8>) -> WebFont {
        WebFont {
            family: self.family,
            weight: self.weight,
            italic: self.italic,
            ranges: self.ranges,
            data: Rc::new(data),
        }
    }
}

/// Reads the descriptors of an `@font-face` rule.
pub fn parse_font_face(declarations: &[crate::css::Declaration]) -> Option<FontFace> {
    let get = |name: &str| {
        declarations
            .iter()
            .rev()
            .find(|declaration| declaration.name == name)
            .map(|declaration| declaration.value.as_str())
    };
    let family = get("font-family")?
        .trim()
        .trim_matches(['"', '\''])
        .to_ascii_lowercase();
    let weight = match get("font-weight") {
        Some(value) => {
            let numbers: Vec<f32> = value
                .split_whitespace()
                .filter_map(|part| match part {
                    "normal" => Some(400.0),
                    "bold" => Some(700.0),
                    other => other.parse().ok(),
                })
                .collect();
            match numbers[..] {
                [single] => (single, single),
                [low, high] => (low.min(high), low.max(high)),
                _ => (400.0, 400.0),
            }
        }
        None => (400.0, 400.0),
    };
    let italic = get("font-style")
        .is_some_and(|value| value.starts_with("italic") || value.starts_with("oblique"));
    let mut ranges = Vec::new();
    for part in get("unicode-range").unwrap_or_default().split(',') {
        let Some(range) = part
            .trim()
            .strip_prefix("U+")
            .or_else(|| part.trim().strip_prefix("u+"))
        else {
            continue;
        };
        let parsed = match range.split_once('-') {
            Some((low, high)) => u32::from_str_radix(low, 16)
                .ok()
                .zip(u32::from_str_radix(high, 16).ok()),
            None if range.contains('?') => u32::from_str_radix(&range.replace('?', "0"), 16)
                .ok()
                .zip(u32::from_str_radix(&range.replace('?', "F"), 16).ok()),
            None => u32::from_str_radix(range, 16).ok().map(|code| (code, code)),
        };
        ranges.extend(parsed);
    }
    // The first source whose format is not one the engine cannot read.
    let tokens = crate::values::tokenize(get("src")?);
    let mut url = None;
    for part in crate::values::split_commas(&tokens) {
        let mut candidate = None;
        let mut supported = true;
        for token in part {
            if let crate::values::Token::Function(name, arguments) = token {
                match (name.as_str(), arguments.first()) {
                    ("url", Some(crate::values::Token::Str(target))) => {
                        candidate = Some(target.clone())
                    }
                    (
                        "format",
                        Some(
                            crate::values::Token::Str(format) | crate::values::Token::Ident(format),
                        ),
                    ) => {
                        supported = matches!(
                            format.as_str(),
                            "woff2"
                                | "truetype"
                                | "opentype"
                                | "woff2-variations"
                                | "truetype-variations"
                        );
                    }
                    _ => {}
                }
            }
        }
        if supported && candidate.is_some() {
            url = candidate;
            break;
        }
    }
    Some(FontFace {
        family,
        weight,
        italic,
        ranges,
        url: url?,
    })
}
