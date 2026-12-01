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

struct Instance {
    source: usize,
    face: Face,
    fit: std::cell::OnceCell<Option<GridFit>>,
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
    /// How far below the baseline the underline's centre sits.
    pub underline_offset: f32,
    /// The underline's thickness.
    pub underline_thickness: f32,
}

/// The fonts available to one page.
pub struct FontContext {
    sources: RefCell<Vec<Source>>,
    instances: RefCell<Vec<Instance>>,
    instance_keys: RefCell<HashMap<(usize, i32, i32), usize>>,
    system_loaded: RefCell<HashMap<String, Vec<usize>>>,
    selection: RefCell<HashMap<(Rc<Vec<String>>, i32, bool, i32, char), Option<usize>>>,
    web_count: usize,
}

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
        &["sans-serif", "helvetica", "helvetica neue"],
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
        &["serif", "times", "times new roman"],
        &[
            "/System/Library/Fonts/Times.ttc",
            "/System/Library/Fonts/Supplemental/Times New Roman.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
        ],
    ),
    (
        &[
            "monospace",
            "menlo",
            "ui-monospace",
            "sfmono-regular",
            "courier",
            "courier new",
        ],
        &[
            "/System/Library/Fonts/Menlo.ttc",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ],
    ),
    (
        &["apple symbols"],
        &["/System/Library/Fonts/Apple Symbols.ttf"],
    ),
];

/// Families tried, in order, for characters the styled families lack.
const LAST_RESORT: &[&str] = &[
    "system-ui",
    "sans-serif",
    "apple symbols",
    "monospace",
    "arial",
];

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
                // One platform's files are enough.
                if !indexes.is_empty()
                    && path.starts_with("/System")
                    && !path.contains("SFNS.ttf")
                    && !path.contains("Arial")
                {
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
            let prefer_lighter =
                weight < 400.0 || (weight <= 500.0 && high <= 500.0 && below > 0.0);
            if below > 0.0 {
                if weight > 500.0 {
                    1000.0 + below
                } else if prefer_lighter {
                    below
                } else {
                    below
                }
            } else if weight > 500.0 {
                above
            } else if (400.0..=500.0).contains(&weight) && low <= 500.0 {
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
                chosen = Some(self.instance(source, style.font_weight, style.font_size));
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

    fn instance(&self, source_index: usize, weight: f32, size: f32) -> usize {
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
        let key = (
            source_index,
            wght.map_or(-1, |w| (w * 16.0) as i32),
            opsz.map_or(-1, |o| (o * 16.0) as i32),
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
        // Chrome rounds Skia's negative ascent, so an ascent of exactly x.5 rounds down.
        let ascent = (f64::from(raw.hhea_ascender) * f64::from(style.font_size)
            / f64::from(face.units_per_em().max(1))
            - 0.5)
            .ceil() as f32;
        let descent = (f64::from(-raw.hhea_descender) * f64::from(style.font_size)
            / f64::from(face.units_per_em().max(1))
            + 0.5)
            .floor() as f32;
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
            average_char_width: advance_of('0').unwrap_or(style.font_size * 0.5),
            underline_offset: -raw.underline_position * scale,
            underline_thickness: raw.underline_thickness * scale,
        }
    }

    /// Shapes text in the fonts a style asks for, falling back per character.
    pub fn shape(&self, style: &ComputedStyle, text: &str) -> ShapedText {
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
        let mut flush =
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

    /// A glyph's outline at `size` pixels per em, as path commands in pixels, y up.
    ///
    /// Web fonts get the vertical grid fitting Chrome's text shows at small whole sizes.
    pub fn glyph_path(&self, font: usize, glyph: u16, size: f32) -> Vec<PathCommand> {
        let instances = self.instances.borrow();
        let Some(instance) = instances.get(font) else {
            return Vec::new();
        };
        let face = &instance.face;
        let fit = (instance.source < self.web_count && std::env::var("WL_NOFIT").is_err())
            .then(|| *instance.fit.get_or_init(|| GridFit::new(face)))
            .flatten();
        if let Some(fit) = fit {
            return fit.fitted_path(face, glyph, size);
        }
        let scale = size / f32::from(face.units_per_em().max(1));
        let mut outline = face.outline(glyph);
        for point in outline.contours.iter_mut().flatten() {
            point.x *= scale;
            point.y *= scale;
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

/// Reads the descriptors of an `@font-face` rule: family, weight range, style, ranges and the first usable URL.
pub fn parse_font_face(
    declarations: &[crate::css::Declaration],
) -> Option<(String, (f32, f32), bool, Vec<(u32, u32)>, String)> {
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
    Some((family, weight, italic, ranges, url?))
}
