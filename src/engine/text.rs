//! Fonts for the engine: `@font-face` and system font matching, per-character
//! fallback, shaping and the metrics Chrome derives from a font.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::emoji::{self, Emoji, EmojiFont};
use super::style::ComputedStyle;
use crate::gridfit::GridFit;
use crate::sfnt::{Face, FontFile, PathCommand};
use crate::shape::{self, Feature};
use crate::values::{Rgba, Token, split_commas, tokenize};
use crate::{installed, woff, woff2};

/// Where an `@font-face` rule gets its font from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontSource {
    /// A font that is installed, by its full or PostScript name.
    Local(String),
    /// An address.
    Url(String),
}

/// What an `@font-face` rule changes about its font's metrics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Overrides {
    /// What to multiply the size by.
    pub size: f32,
    /// The ascent, as a share of the size.
    pub ascent: Option<f32>,
    /// The descent.
    pub descent: Option<f32>,
    /// The line gap.
    pub line_gap: Option<f32>,
}

impl Default for Overrides {
    fn default() -> Self {
        Self {
            size: 1.0,
            ascent: None,
            descent: None,
            line_gap: None,
        }
    }
}

/// The fonts that have arrived, by address. Ones that failed are `None`.
pub type FontFiles = HashMap<String, Option<FontFile>>;

/// Reads a font file of any kind that pages use. The files read last are remembered, since
/// the browser's own pages and a site's pages ask for the same ones over and over, and taking
/// a compressed font apart is slow.
pub fn read_font(data: &[u8]) -> Option<FontFile> {
    use std::hash::{Hash, Hasher};
    use std::sync::{Mutex, PoisonError};
    const KEPT: usize = 48;
    /// A file by its length and a hash of it, and what it read as.
    type Read = ((usize, u64), Option<FontFile>);
    static READ: Mutex<Vec<Read>> = Mutex::new(Vec::new());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    let key = (data.len(), hasher.finish());
    let known = |read: &Vec<Read>| {
        let found = read.iter().find(|(own, _)| *own == key);
        found.map(|(_, file)| file.clone())
    };
    if let Some(file) = known(&READ.lock().unwrap_or_else(PoisonError::into_inner)) {
        return file;
    }
    let file = read_font_anew(data);
    let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    if read.len() == KEPT {
        read.remove(0);
    }
    read.push((key, file.clone()));
    file
}

fn read_font_anew(data: &[u8]) -> Option<FontFile> {
    if woff2::is_woff2(data) {
        FontFile::parse(woff2::decode(data)?, 0)
    } else if woff::is_woff(data) {
        FontFile::parse(woff::decode(data)?, 0)
    } else {
        FontFile::parse(data.to_vec(), 0)
    }
}

/// A font that has not arrived yet.
struct Awaited {
    face: FontFace,
    address: String,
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
    overrides: Overrides,
    /// Whether it is an installed font rather than one that came with a page.
    installed: bool,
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
type InstanceKey = (usize, i32, i32, bool, bool, Variations);

/// Variation axes with their values, as bits.
type Variations = Vec<([u8; 4], u32)>;

fn variations(style: &ComputedStyle) -> Variations {
    let settings = style.font_variations.iter();
    settings
        .map(|(tag, value)| (*tag, value.to_bits()))
        .collect()
}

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
    /// Web fonts that have not arrived.
    awaited: Vec<Awaited>,
    /// The addresses of those that text has asked for.
    wanted: RefCell<BTreeSet<String>>,
    instances: RefCell<Vec<Instance>>,
    instance_keys: RefCell<HashMap<InstanceKey, usize>>,
    system_loaded: RefCell<HashMap<String, Vec<usize>>>,
    /// The source that has pictures for glyphs, and those pictures.
    emoji: RefCell<Option<(usize, EmojiFont)>>,
    selection: RefCell<HashMap<SelectionKey, Option<usize>>>,
    shaped: RefCell<HashMap<ShapeKey, HashMap<String, Rc<ShapedText>>>>,
    shaped_count: std::cell::Cell<usize>,
    web_count: usize,
}

/// Families, weight, slant, size and character.
type SelectionKey = (Rc<Vec<String>>, i32, bool, i32, char, bool, Variations);

/// Everything about a style that shaping depends on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ShapeKey {
    family: Rc<Vec<String>>,
    features: Rc<Vec<([u8; 4], u32)>>,
    /// Weight, size, letter spacing and word spacing, as bits.
    numbers: [u32; 4],
    italic: bool,
    tabular: bool,
    optical: bool,
    kerning: bool,
    variations: Variations,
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

/// Characters that join others or choose between their forms, and draw nothing themselves.
const FORMS: [char; 3] = ['\u{FE0E}', '\u{FE0F}', '\u{200D}'];

/// How much thicker than drawn the system makes text of a colour: not at all when it is to be
/// plain, and otherwise in four steps, more the lighter the colour is.
pub fn smoothing(style: &ComputedStyle) -> u8 {
    if style.font_smoothing_antialiased {
        return 0;
    }
    let color = style.color;
    let luma = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    1 + (luma * 255.0).round() as u8 / 64
}

/// The family emoji come from.
const EMOJI: &str = "apple color emoji";

/// The families whose ascent browsers on this system add to, to match what pages were made with.
const RAISED: &[&str] = &["sans-serif", "helvetica", "serif", "times", "courier"];

impl FontContext {
    /// A context with the given web fonts, as far as they have arrived. System fonts load when
    /// first asked for.
    pub fn new(faces: &[FontFace], files: &FontFiles) -> Self {
        let (mut sources, mut awaited) = (Vec::new(), Vec::new());
        for face in faces {
            for place in &face.sources {
                let file = match place {
                    FontSource::Local(name) => installed::face(name),
                    FontSource::Url(address) => match files.get(address) {
                        Some(file) => file.clone(),
                        None => {
                            awaited.push(Awaited {
                                face: face.clone(),
                                address: address.clone(),
                            });
                            break;
                        }
                    },
                };
                // What does not work makes way for what comes after it.
                let Some(file) = file else {
                    continue;
                };
                let mut loaded = source(
                    file,
                    face.family.clone(),
                    Some(face.weight),
                    Some(face.italic),
                    face.ranges.clone(),
                );
                loaded.overrides = face.overrides;
                loaded.installed = matches!(place, FontSource::Local(_));
                sources.push(loaded);
                break;
            }
        }
        Self {
            shaped: RefCell::default(),
            shaped_count: std::cell::Cell::new(0),
            web_count: sources.len(),
            sources: RefCell::new(sources),
            awaited,
            wanted: RefCell::default(),
            instances: RefCell::default(),
            instance_keys: RefCell::default(),
            system_loaded: RefCell::default(),
            emoji: RefCell::default(),
            selection: RefCell::default(),
        }
    }

    /// The addresses of the fonts that text has asked for and that have not arrived.
    pub fn wanted(&self) -> Vec<String> {
        self.wanted.borrow().iter().cloned().collect()
    }

    /// Asks for the fonts some text would be set in.
    pub fn want(&self, style: &ComputedStyle, text: &str) {
        for c in text.chars() {
            self.select(style, Some(c));
        }
    }

    /// Whether the fonts of a family for a character have arrived, as far as there are any.
    pub fn has(&self, style: &ComputedStyle, text: &str) -> bool {
        text.chars().all(|c| {
            style.font_family.iter().all(|family| {
                !self
                    .awaited
                    .iter()
                    .any(|font| font.face.family == *family && in_ranges(&font.face.ranges, c))
            })
        })
    }

    /// The sources of a system family, loading its files on first use.
    fn system_family(&self, family: &str) -> Vec<usize> {
        if let Some(found) = self.system_loaded.borrow().get(family) {
            return found.clone();
        }
        let mut indexes = Vec::new();
        if family == EMOJI
            && let Some((pictures, font)) = emoji::open()
            && let Some(file) = FontFile::parse(font, 0)
        {
            let mut sources = self.sources.borrow_mut();
            indexes.push(sources.len());
            *self.emoji.borrow_mut() = Some((sources.len(), pictures));
            sources.push(source(file, family.to_owned(), None, None, Vec::new()));
        }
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
        if indexes.is_empty() {
            for file in installed::family(family) {
                let mut sources = self.sources.borrow_mut();
                indexes.push(sources.len());
                sources.push(source(file, family.to_owned(), None, None, Vec::new()));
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
                    in_ranges(&source.ranges, c) && source.file.instance(&[]).glyph_id(c).is_some()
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
        styled.into_iter().min_by(|&a, &b| {
            let distance = |index: usize| distance(sources[index].weight, weight);
            distance(a).total_cmp(&distance(b))
        })
    }

    /// Asks for a font of a family that has not arrived, if it would be better than `found`.
    fn await_better(&self, family: &str, style: &ComputedStyle, c: char, found: Option<usize>) {
        let key = |italic: bool, weight: (f32, f32)| {
            (italic != style.italic, distance(weight, style.font_weight))
        };
        let fits = |font: &&Awaited| font.face.family == family && in_ranges(&font.face.ranges, c);
        let better = |a: (bool, f32), b: (bool, f32)| {
            let order = a.0.cmp(&b.0).then(a.1.total_cmp(&b.1));
            order.is_lt()
        };
        let mut best: Option<(&Awaited, (bool, f32))> = None;
        for font in self.awaited.iter().filter(fits) {
            let key = key(font.face.italic, font.face.weight);
            if best.is_none_or(|(_, seen)| better(key, seen)) {
                best = Some((font, key));
            }
        }
        let Some((font, awaited)) = best else {
            return;
        };
        let have = found.map(|index| {
            let source = &self.sources.borrow()[index];
            key(source.italic, source.weight)
        });
        if have.is_none_or(|have| better(awaited, have)) {
            self.wanted.borrow_mut().insert(font.address.clone());
        }
    }

    fn family_sources(&self, family: &str) -> Vec<usize> {
        let web: Vec<usize> = {
            let sources = self.sources.borrow();
            (0..self.web_count)
                .filter(|&index| sources[index].family == family)
                .collect()
        };
        let awaits = || self.awaited.iter().any(|font| font.face.family == family);
        if web.is_empty() && !awaits() {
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
            style.optical_sizing,
            variations(style),
        );
        if let Some(found) = self.selection.borrow().get(&key) {
            return *found;
        }
        let mut chosen = None;
        let families = style
            .font_family
            .iter()
            .map(String::as_str)
            .chain(c.filter(|&c| emoji::is_emoji(c)).map(|_| EMOJI))
            .chain(LAST_RESORT.iter().copied());
        for family in families {
            let candidates = self.family_sources(family);
            let found = self.best(&candidates, style.font_weight, style.italic, c);
            if !self.awaited.is_empty() {
                // The first font is the one that has a space.
                self.await_better(family, style, c.unwrap_or(' '), found);
            }
            if let Some(source) = found {
                chosen = Some(self.instance(source, style));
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

    /// The font instance to draw `c` with as a picture, or as any other character if it is none.
    fn select_emoji(&self, style: &ComputedStyle, c: char) -> Option<usize> {
        let candidates = self.family_sources(EMOJI);
        match self.best(&candidates, style.font_weight, style.italic, Some(c)) {
            Some(source) if !c.is_ascii() => Some(self.instance(source, style)),
            _ => self.select(style, Some(c)),
        }
    }

    fn instance(&self, source_index: usize, style: &ComputedStyle) -> usize {
        let (weight, size, italic) = (style.font_weight, style.font_size, style.italic);
        let sources = self.sources.borrow();
        let source = &sources[source_index];
        let wght = source.wght_axis.map(|(low, high)| {
            let (range_low, range_high) = source.weight;
            weight.clamp(
                range_low.max(low),
                range_high.min(high).max(range_low.max(low)),
            )
        });
        let opsz = (source.has_opsz && style.optical_sizing).then_some(size);
        let bold = weight >= 600.0 && wght.unwrap_or(source.weight.1) < 600.0;
        let slanted = italic && !source.italic;
        let key = (
            source_index,
            wght.map_or(-1, |w| (w * 16.0) as i32),
            opsz.map_or(-1, |o| (o * 16.0) as i32),
            bold,
            slanted,
            variations(style),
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
        // What is asked for by name goes before everything else.
        for (tag, value) in style.font_variations.iter() {
            coords.retain(|(known, _): &([u8; 4], f32)| known != tag);
            coords.push((*tag, *value));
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
        let overrides = self.sources.borrow()[instances[index].source].overrides;
        let size = style.font_size * overrides.size;
        let scale = size / f32::from(face.units_per_em().max(1));
        // CoreText holds the ascent and descent as 16.16 fractions of the em, so
        // values that look like exact halves round either way.
        let em_fraction = |units: f32| {
            (f64::from(units) / f64::from(face.units_per_em().max(1)) * 65536.0).round() / 65536.0
        };
        let rounded = |units: f32| (em_fraction(units) * f64::from(size) + 0.5).floor() as f32;
        let given = |share: Option<f32>| share.map(|share| (share * size + 0.5).floor());
        let mut ascent = given(overrides.ascent).unwrap_or(rounded(raw.hhea_ascender));
        let descent = given(overrides.descent).unwrap_or(rounded(-raw.hhea_descender));
        let source = &self.sources.borrow()[instances[index].source];
        if cfg!(target_os = "macos")
            && instances[index].source >= self.web_count
            && RAISED.contains(&source.family.as_str())
        {
            ascent += ((ascent + descent) * 0.15 + 0.5).floor();
        }
        let line_gap = match overrides.line_gap {
            Some(share) => share * size,
            None => raw.hhea_line_gap * scale,
        };
        let advance_of = |c: char| face.glyph_id(c).map(|glyph| face.advance(glyph) * scale);
        let x_height = raw
            .x_height
            .filter(|height| *height > 0.0)
            .map_or(ascent * 0.56, |height| height * scale);
        // What Chrome makes of fonts that say how wide their letters are, and of others.
        let counted = raw.average_width > 0.0;
        let average = match counted {
            true => advance_of('x').map(|x| x.max(x.round())),
            false => advance_of('0'),
        };
        let average = average.unwrap_or(style.font_size * 0.5);
        FontMetrics {
            ascent,
            descent,
            line_gap,
            line_spacing: ascent + descent + line_gap.round(),
            x_height,
            average_char_width: average,
            widest_char: match counted {
                true => average.max((raw.hhea_ascender * scale).round()),
                false => 0.0,
            },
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
            optical: style.optical_sizing,
            kerning: style.kerning,
            variations: variations(style),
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
        if !style.kerning {
            features.push(Feature {
                tag: *b"kern",
                value: 0,
            });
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
                let adjust = self.sources.borrow()[instances[font].source].overrides.size;
                let scale = style.font_size * adjust / f32::from(face.units_per_em().max(1));
                let tracking = tracking_at(
                    &self.sources.borrow()[instances[font].source].tracking,
                    style.font_size,
                ) * scale;
                let pictures = self
                    .emoji
                    .borrow()
                    .as_ref()
                    .is_some_and(|(source, _)| *source == instances[font].source);
                for shaped in shape::shape(face, &text[range.0..range.1], &features) {
                    let at = shaped.cluster as usize + range.0;
                    // These choose between forms of what comes before them.
                    if text.get(at..).is_some_and(|rest| rest.starts_with(FORMS)) {
                        continue;
                    }
                    if pictures {
                        let advance = (emoji::shown_size(style.font_size) + 0.5).floor()
                            + style.letter_spacing;
                        glyphs.push(Glyph {
                            font,
                            id: shaped.glyph,
                            x: *pen,
                            y: 0.0,
                            advance,
                            cluster: at as u32,
                        });
                        *pen += advance;
                        continue;
                    }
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
            let font = match text[offset + c.len_utf8()..].starts_with('\u{FE0F}') {
                _ if FORMS.contains(&c) && run_font.is_some() => run_font,
                true => self.select_emoji(style, c),
                false => self.select(style, Some(c)),
            };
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

    /// The picture of a glyph, if it is one that has a picture.
    pub fn emoji(&self, font: usize, glyph: u16, size: f32) -> Option<Emoji> {
        let emoji = self.emoji.borrow();
        let (source, pictures) = emoji.as_ref()?;
        let instances = self.instances.borrow();
        (instances.get(font)?.source == *source)
            .then(|| pictures.picture(glyph, size))
            .flatten()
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

    fn adjust(&self, instance: Option<&Instance>) -> f32 {
        let sources = self.sources.borrow();
        instance.map_or(1.0, |instance| sources[instance.source].overrides.size)
    }

    /// The layers a glyph of several colours is made of, from the bottom up: the glyph to fill
    /// and the colour, which is the text's own where there is none.
    pub fn layers(&self, font: usize, glyph: u16) -> Option<Vec<(u16, Option<Rgba>)>> {
        let instances = self.instances.borrow();
        let file = instances.get(font)?.face.file();
        let (colr, cpal) = (file.table(b"COLR")?, file.table(b"CPAL")?);
        let short = |table: &[u8], at: usize| -> Option<usize> {
            let pair: [u8; 2] = table.get(at..at + 2)?.try_into().ok()?;
            Some(u16::from_be_bytes(pair).into())
        };
        let long = |table: &[u8], at: usize| -> Option<usize> {
            let four: [u8; 4] = table.get(at..at + 4)?.try_into().ok()?;
            Some(u32::from_be_bytes(four) as usize)
        };
        let (count, bases) = (short(colr, 2)?, long(colr, 4)?);
        let layers = long(colr, 8)?;
        let record = |index: usize| bases + index * 6;
        let (mut low, mut high) = (0, count);
        while low < high {
            let middle = usize::midpoint(low, high);
            match short(colr, record(middle))? < usize::from(glyph) {
                true => low = middle + 1,
                false => high = middle,
            }
        }
        if low >= count || short(colr, record(low))? != usize::from(glyph) {
            return None;
        }
        let (first, number) = (short(colr, record(low) + 2)?, short(colr, record(low) + 4)?);
        let (colors, start) = (long(cpal, 8)?, short(cpal, 12)?);
        (first..first + number)
            .map(|layer| {
                let part = short(colr, layers + layer * 4)? as u16;
                let entry = short(colr, layers + layer * 4 + 2)?;
                let color = match entry {
                    0xFFFF => None,
                    entry => {
                        let at = colors + (start + entry) * 4;
                        let [b, g, r, a]: [u8; 4] = cpal.get(at..at + 4)?.try_into().ok()?;
                        let [r, g, b, a] = [r, g, b, a].map(|part| f32::from(part) / 255.0);
                        Some(Rgba { r, g, b, a })
                    }
                };
                Some((part, color))
            })
            .collect()
    }

    /// A glyph's outline at `size` pixels per em, as path commands in pixels, y up, unfitted.
    pub fn outline_at(&self, font: usize, glyph: u16, size: f32) -> Vec<PathCommand> {
        let (commands, units) = self.outline(font, glyph);
        let instances = self.instances.borrow();
        let scale = size * self.adjust(instances.get(font)) / units;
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
    /// Unless it is to be plain, text gets the thicker strokes the system gives it.
    pub fn glyph_path(
        &self,
        font: usize,
        glyph: u16,
        size: f32,
        smoothing: u8,
    ) -> Vec<PathCommand> {
        let instances = self.instances.borrow();
        let Some(instance) = instances.get(font) else {
            return Vec::new();
        };
        let face = &instance.face;
        let size = size * self.adjust(Some(instance));
        let installed = self.sources.borrow()[instance.source].installed;
        let fit = (instance.source < self.web_count && !installed)
            .then(|| *instance.fit.get_or_init(|| GridFit::new(face)))
            .flatten();
        let made_up = instance.bold || instance.slanted;
        let mut outline = match fit.filter(|_| !made_up) {
            Some(fit) => fit.fitted(face, glyph, size),
            None => {
                let scale = size / f32::from(face.units_per_em().max(1));
                let mut outline = face.outline(glyph);
                for point in outline.contours.iter_mut().flatten() {
                    point.x *= scale;
                    point.y *= scale;
                }
                outline
            }
        };
        if cfg!(target_os = "macos") && smoothing > 0 {
            // Measured from the system's text: strokes grow on both sides, and upwards only.
            let small = ((size - 7.5) / 4.5).clamp(0.0, 1.0);
            let light = 1.0 + 0.69 * f32::from(smoothing - 1);
            let amount = (0.0103 * size).min(0.57) * small * light;
            outline.embolden(amount);
            for point in outline.contours.iter_mut().flatten() {
                point.y += amount / 2.0;
            }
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

fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let holds = |&(low, high): &(u32, u32)| (low..=high).contains(&(c as u32));
    ranges.is_empty() || ranges.iter().any(holds)
}

/// How far a range of weights is from a wanted one. Inside is exact; otherwise the nearer side
/// is better, as CSS has it.
fn distance((low, high): (f32, f32), weight: f32) -> f32 {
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
        overrides: Overrides::default(),
        installed: true,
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
    /// Where to look for it, in order.
    pub sources: Vec<FontSource>,
    /// What it changes about the font's metrics.
    pub overrides: Overrides,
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
    let percent = |name: &str| -> Option<f32> {
        let value = get(name)?.trim().strip_suffix('%')?;
        Some(value.parse::<f32>().ok()?.max(0.0) / 100.0)
    };
    Some(FontFace {
        family,
        weight,
        italic,
        ranges,
        sources: font_sources(get("src")?),
        overrides: Overrides {
            size: percent("size-adjust").unwrap_or(1.0),
            ascent: percent("ascent-override"),
            descent: percent("descent-override"),
            line_gap: percent("line-gap-override"),
        },
    })
}

/// Reads the value of `src`, leaving out formats the engine cannot read.
pub fn font_sources(src: &str) -> Vec<FontSource> {
    const FORMATS: [&str; 8] = [
        "woff2",
        "woff",
        "truetype",
        "opentype",
        "woff2-variations",
        "woff-variations",
        "truetype-variations",
        "opentype-variations",
    ];
    let tokens = tokenize(src);
    let mut sources = Vec::new();
    for part in split_commas(&tokens) {
        let (mut found, mut supported) = (None, true);
        for token in part {
            let Token::Function(name, arguments) = token else {
                continue;
            };
            let words: Vec<&str> = arguments
                .iter()
                .filter_map(|argument| match argument {
                    Token::Str(text) | Token::Ident(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            match (name.as_str(), words.first()) {
                ("url", Some(target)) => found = Some(FontSource::Url((*target).to_owned())),
                ("local", Some(_)) => found = Some(FontSource::Local(words.join(" "))),
                ("format", Some(format)) => {
                    supported = FORMATS.contains(&format.to_ascii_lowercase().as_str());
                }
                ("tech", Some(_)) => {
                    let unknown = ["color-colrv1", "color-svg", "color-sbix", "color-cbdt"];
                    supported &= !words.iter().any(|word| unknown.contains(word));
                }
                _ => {}
            }
        }
        sources.extend(found.filter(|_| supported));
    }
    sources
}
