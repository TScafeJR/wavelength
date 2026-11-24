//! Text shaping for left-to-right Latin text: characters in, positioned
//! glyphs out.
//!
//! [`shape`] follows HarfBuzz's default shaper step for step so that a run of
//! text gets the same glyphs and advances Chrome gives it: characters map to
//! glyphs, `GSUB` lookups substitute them (ligatures, contextual alternates,
//! tabular figures), and `GPOS` lookups move them (kerning). Fonts without
//! `GPOS` kerning fall back to the legacy `kern` table.
//!
//! Out of scope: right-to-left and complex scripts, Unicode normalisation,
//! mark attachment, hiding of default-ignorable characters, language-specific
//! forms, and Apple's `morx`/`kerx` tables.

use crate::sfnt::{Bytes, Face, item_delta};

/// Lookups nested deeper than this through contextual rules are not applied.
const MAX_NESTING: u32 = 6;
/// The longest glyph sequence a contextual rule may match.
const MAX_CONTEXT: usize = 64;

const IGNORE_MARKS: u16 = 0x08;
const USE_MARK_FILTERING_SET: u16 = 0x10;

/// Mask bit carried by every glyph; features that apply everywhere use it.
const GLOBAL: u8 = 1;
/// Mask bits for the fraction features, set only around a fraction slash.
const FRAC: u8 = 2;
const NUMR: u8 = 4;
const DNOM: u8 = 8;

/// An OpenType feature setting, as in CSS `font-feature-settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feature {
    /// The four-byte feature tag, such as `tnum`.
    pub tag: [u8; 4],
    /// Zero turns the feature off and one turns it on; for features that
    /// choose among alternates, the one-based alternate to use.
    pub value: u32,
}

/// One positioned glyph of a shaped run. Distances are in font units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapedGlyph {
    /// The glyph to draw; zero is the font's "missing glyph".
    pub glyph: u16,
    /// Byte offset in the input of the first character this glyph stands for.
    pub cluster: u32,
    /// How far the pen moves after this glyph, kerning included.
    pub x_advance: f32,
    /// Horizontal shift of the glyph from the pen position.
    pub x_offset: f32,
    /// Vertical shift of the glyph from the baseline; positive is up.
    pub y_offset: f32,
}

/// Shapes left-to-right text with one face.
///
/// The features on by default are `ccmp`, `locl`, `rlig`, `liga`, `clig`,
/// `calt`, `kern`, `mark` and `mkmk` (plus the rarer `rvrn`, `rclt`, `curs`,
/// `dist`, `abvm`, `blwm`), and `frac`/`numr`/`dnom` around a fraction slash.
/// `features` adds to or overrides them.
///
/// Characters the font has no glyph for come back as glyph 0 so the caller
/// can fall back to another font. Advances start from
/// [`Face::hb_advance`], which is what HarfBuzz uses.
pub fn shape(face: &Face, text: &str, features: &[Feature]) -> Vec<ShapedGlyph> {
    let mut buffer = map_characters(face, text);
    mark_fractions(text, &mut buffer);

    let settings = feature_settings(features);
    let latin = text.chars().any(is_latin_letter);
    let gdef = Gdef::new(face);
    let coords = face.normalized_coords();

    let gsub = face.file().bytes(b"GSUB");
    if !gsub.is_empty() {
        let (stages, _) = plan(gsub, &settings, latin);
        let mut run = Run::new(gsub, false, gdef, coords, buffer);
        for stage in &stages {
            run.apply_stage(stage);
        }
        buffer = run.buffer;
    }

    for glyph in &mut buffer {
        glyph.x_advance = face.hb_advance(glyph.id);
    }
    fallback_spaces(face, &mut buffer);

    let gpos = face.file().bytes(b"GPOS");
    let mut gpos_kerns = false;
    if !gpos.is_empty() {
        let (stages, found_kern) = plan(gpos, &settings, latin);
        gpos_kerns = found_kern;
        let mut run = Run::new(gpos, true, gdef, coords, buffer);
        for stage in &stages {
            run.apply_stage(stage);
        }
        buffer = run.buffer;
    }
    let kern_requested = settings.iter().any(|s| &s.tag == b"kern");
    if kern_requested && !gpos_kerns {
        apply_kern_table(face.file().bytes(b"kern"), gdef, &mut buffer);
    }

    buffer
        .iter()
        .map(|glyph| ShapedGlyph {
            glyph: glyph.id,
            cluster: glyph.cluster,
            x_advance: glyph.x_advance,
            x_offset: glyph.x_offset,
            y_offset: glyph.y_offset,
        })
        .collect()
}

/// How a space character the font lacks is synthesised from its space glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Space {
    /// Not a synthesised space.
    None,
    /// The width of the ordinary space.
    Plain,
    /// One em divided by this number.
    EmFraction(f32),
    /// Four eighteenths of an em.
    FourEighteenths,
    /// The width of a digit.
    Figure,
    /// The width of a full stop.
    Punctuation,
    /// Half the ordinary space.
    Narrow,
}

#[derive(Debug, Clone, Copy)]
struct Glyph {
    id: u16,
    cluster: u32,
    mask: u8,
    space: Space,
    x_advance: f32,
    x_offset: f32,
    y_offset: f32,
}

fn space_kind(c: char) -> Space {
    match c {
        ' ' | '\u{A0}' => Space::Plain,
        '\u{2000}' | '\u{2002}' => Space::EmFraction(2.0),
        '\u{2001}' | '\u{2003}' | '\u{3000}' => Space::EmFraction(1.0),
        '\u{2004}' => Space::EmFraction(3.0),
        '\u{2005}' => Space::EmFraction(4.0),
        '\u{2006}' => Space::EmFraction(6.0),
        '\u{2007}' => Space::Figure,
        '\u{2008}' => Space::Punctuation,
        '\u{2009}' => Space::EmFraction(5.0),
        '\u{200A}' => Space::EmFraction(16.0),
        '\u{202F}' => Space::Narrow,
        '\u{205F}' => Space::FourEighteenths,
        _ => Space::None,
    }
}

fn map_characters(face: &Face, text: &str) -> Vec<Glyph> {
    let space_glyph = face.glyph_id(' ');
    text.char_indices()
        .map(|(offset, c)| {
            let mut space = Space::None;
            let id = face
                .glyph_id(c)
                .or_else(|| match c {
                    // The quads are canonically the en and em spaces.
                    '\u{2000}' => face.glyph_id('\u{2002}'),
                    '\u{2001}' => face.glyph_id('\u{2003}'),
                    _ => None,
                })
                .or_else(|| {
                    let kind = space_kind(c);
                    let glyph = space_glyph.filter(|_| kind != Space::None)?;
                    space = kind;
                    Some(glyph)
                })
                .or_else(|| {
                    // A non-breaking hyphen can borrow the hyphen's glyph.
                    face.glyph_id('\u{2010}').filter(|_| c == '\u{2011}')
                })
                .unwrap_or(0);
            Glyph {
                id,
                cluster: offset as u32,
                mask: GLOBAL,
                space,
                x_advance: 0.0,
                x_offset: 0.0,
                y_offset: 0.0,
            }
        })
        .collect()
}

/// Flags the digits around each fraction slash for `numr`, `dnom` and `frac`.
fn mark_fractions(text: &str, buffer: &mut [Glyph]) {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\u{2044}' {
            i += 1;
            continue;
        }
        let mut start = i;
        while start > 0 && chars[start - 1].is_ascii_digit() {
            start -= 1;
        }
        let mut end = i + 1;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
        if start < i && end > i + 1 {
            for glyph in &mut buffer[start..i] {
                glyph.mask |= NUMR | FRAC;
            }
            buffer[i].mask |= FRAC;
            for glyph in &mut buffer[i + 1..end] {
                glyph.mask |= FRAC | DNOM;
            }
        }
        i = end;
    }
}

/// A feature to look for, the glyphs it applies to and when it runs.
#[derive(Debug, Clone, Copy)]
struct Setting {
    tag: [u8; 4],
    value: u32,
    mask: u8,
    stage: usize,
}

/// HarfBuzz's default feature list for horizontal text, with the caller's
/// features merged in. Features switched off are dropped.
fn feature_settings(user: &[Feature]) -> Vec<Setting> {
    const DEFAULTS: [(&[u8; 4], u8, usize); 20] = [
        (b"rvrn", GLOBAL, 0),
        (b"ltra", GLOBAL, 1),
        (b"ltrm", GLOBAL, 1),
        (b"frac", FRAC, 1),
        (b"numr", NUMR, 1),
        (b"dnom", DNOM, 1),
        (b"abvm", GLOBAL, 1),
        (b"blwm", GLOBAL, 1),
        (b"ccmp", GLOBAL, 1),
        (b"locl", GLOBAL, 1),
        (b"mark", GLOBAL, 1),
        (b"mkmk", GLOBAL, 1),
        (b"rlig", GLOBAL, 1),
        (b"calt", GLOBAL, 1),
        (b"clig", GLOBAL, 1),
        (b"curs", GLOBAL, 1),
        (b"dist", GLOBAL, 1),
        (b"kern", GLOBAL, 1),
        (b"liga", GLOBAL, 1),
        (b"rclt", GLOBAL, 1),
    ];
    let mut settings: Vec<Setting> = DEFAULTS
        .iter()
        .map(|&(tag, mask, stage)| Setting {
            tag: *tag,
            value: 1,
            mask,
            stage,
        })
        .collect();
    for feature in user {
        match settings.iter_mut().find(|s| s.tag == feature.tag) {
            Some(setting) => {
                setting.value = feature.value;
                setting.mask = GLOBAL;
            }
            None => settings.push(Setting {
                tag: feature.tag,
                value: feature.value,
                mask: GLOBAL,
                stage: 1,
            }),
        }
    }
    settings.retain(|s| s.value != 0);
    settings
}

/// A lookup scheduled to run, with the glyphs it may touch.
#[derive(Debug, Clone, Copy)]
struct Planned {
    lookup: u16,
    mask: u8,
    value: u32,
}

/// Whether a character belongs to the Latin script. Text without any is
/// shaped with the font's default script, as a browser would.
fn is_latin_letter(c: char) -> bool {
    c.is_alphabetic()
        && matches!(
            c as u32,
            0..=0x024F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xFB00..=0xFB06
        )
}

/// Resolves features to lookups for the default language of the Latin script
/// (`latin`) or of the default script.
///
/// Returns the lookups of each stage in application order, and whether the
/// table has a `kern` feature.
fn plan(table: Bytes, settings: &[Setting], latin: bool) -> (Vec<Vec<Planned>>, bool) {
    let mut stages = vec![Vec::new(), Vec::new()];
    let scripts = table.sub(table.u16(4) as usize);
    let features = table.sub(table.u16(6) as usize);
    let find_script = |tag: &[u8; 4]| {
        (0..scripts.u16(0) as usize)
            .map(|i| scripts.at(2 + 6 * i))
            .find(|record| record.u32(0) == u32::from_be_bytes(*tag))
            .map(|record| scripts.sub(record.u16(4) as usize))
    };
    let order: [&[u8; 4]; 3] = if latin {
        [b"latn", b"DFLT", b"dflt"]
    } else {
        [b"DFLT", b"dflt", b"latn"]
    };
    let Some(script) = order.into_iter().find_map(find_script) else {
        return (stages, false);
    };
    let lang_sys = script.sub(script.u16(0) as usize);
    let feature_at = |index: u16| {
        let record = features.at(2 + 6 * index as usize);
        (record.u32(0), features.sub(record.u16(4) as usize))
    };
    let mut add = |stage: usize, feature: Bytes, mask: u8, value: u32| {
        for i in 0..feature.u16(2) as usize {
            stages[stage].push(Planned {
                lookup: feature.u16(4 + 2 * i),
                mask,
                value,
            });
        }
    };

    let required = lang_sys.u16(2);
    if !lang_sys.is_empty() && required != 0xFFFF && required < features.u16(0) {
        add(0, feature_at(required).1, GLOBAL, 1);
    }
    let mut found_kern = false;
    for setting in settings {
        let wanted = u32::from_be_bytes(setting.tag);
        let found = (0..lang_sys.u16(4) as usize)
            .map(|i| lang_sys.u16(6 + 2 * i))
            .filter(|&index| index < features.u16(0))
            .map(feature_at)
            .find(|&(tag, _)| tag == wanted);
        if let Some((_, feature)) = found {
            found_kern |= &setting.tag == b"kern";
            add(setting.stage, feature, setting.mask, setting.value);
        }
    }
    for stage in &mut stages {
        stage.sort_by_key(|planned| planned.lookup);
        stage.dedup_by(|later, kept| {
            let same = later.lookup == kept.lookup;
            if same {
                kept.mask |= later.mask;
                kept.value = kept.value.max(later.value);
            }
            same
        });
    }
    (stages, found_kern)
}

/// Looks a glyph up in a Coverage table, giving its coverage index.
fn coverage(table: Bytes, glyph: u16) -> Option<u16> {
    let count = table.u16(2) as usize;
    let (mut low, mut high) = (0, count);
    match table.u16(0) {
        1 => {
            while low < high {
                let middle = (low + high) / 2;
                let entry = table.u16(4 + 2 * middle);
                if entry < glyph {
                    low = middle + 1;
                } else if entry > glyph {
                    high = middle;
                } else {
                    return Some(middle as u16);
                }
            }
            None
        }
        2 => {
            while low < high {
                let middle = (low + high) / 2;
                let range = table.at(4 + 6 * middle);
                if range.u16(2) < glyph {
                    low = middle + 1;
                } else if range.u16(0) > glyph {
                    high = middle;
                } else {
                    return Some(range.u16(4).wrapping_add(glyph - range.u16(0)));
                }
            }
            None
        }
        _ => None,
    }
}

/// Looks a glyph up in a ClassDef table. Glyphs it leaves out are class 0.
fn class_of(table: Bytes, glyph: u16) -> u16 {
    match table.u16(0) {
        1 => {
            let index = glyph.wrapping_sub(table.u16(2));
            if glyph >= table.u16(2) && index < table.u16(4) {
                table.u16(6 + 2 * index as usize)
            } else {
                0
            }
        }
        2 => {
            let (mut low, mut high) = (0, table.u16(2) as usize);
            while low < high {
                let middle = (low + high) / 2;
                let range = table.at(4 + 6 * middle);
                if range.u16(2) < glyph {
                    low = middle + 1;
                } else if range.u16(0) > glyph {
                    high = middle;
                } else {
                    return range.u16(4);
                }
            }
            0
        }
        _ => 0,
    }
}

/// The parts of the `GDEF` table shaping needs.
#[derive(Debug, Clone, Copy)]
struct Gdef<'a> {
    classes: Bytes<'a>,
    mark_attach_classes: Bytes<'a>,
    mark_sets: Bytes<'a>,
    variations: Bytes<'a>,
}

impl<'a> Gdef<'a> {
    fn new(face: &'a Face) -> Self {
        let table = face.file().bytes(b"GDEF");
        let minor = table.u16(2);
        let none = Bytes(&[]);
        Self {
            classes: table.sub(table.u16(4) as usize),
            mark_attach_classes: table.sub(table.u16(10) as usize),
            mark_sets: if minor >= 2 {
                table.sub(table.u16(12) as usize)
            } else {
                none
            },
            variations: if minor >= 3 {
                table.sub(table.u32(14) as usize)
            } else {
                none
            },
        }
    }

    /// Whether a lookup with these flags passes over the glyph.
    fn skips(&self, glyph: u16, flags: u16, mark_set: u16) -> bool {
        let class = class_of(self.classes, glyph);
        // Classes 1 to 3 line up with the ignore-base/ligature/mark flag bits.
        if (1..=3).contains(&class) && flags & (1 << class) != 0 {
            return true;
        }
        if class != 3 {
            return false;
        }
        if flags & USE_MARK_FILTERING_SET != 0 {
            let offset = self.mark_sets.u32(4 + 4 * mark_set as usize) as usize;
            let in_set = mark_set < self.mark_sets.u16(2)
                && coverage(self.mark_sets.sub(offset), glyph).is_some();
            return !in_set;
        }
        let attach_type = flags >> 8;
        attach_type != 0 && attach_type != class_of(self.mark_attach_classes, glyph)
    }
}

/// How the values of a contextual rule are compared with glyphs.
#[derive(Debug, Clone, Copy)]
enum Matcher<'a> {
    /// The value is a glyph id.
    Glyph,
    /// The value is a class in this ClassDef.
    Class(Bytes<'a>),
    /// The value is the offset of a Coverage table from this base.
    Coverage(Bytes<'a>),
}

impl Matcher<'_> {
    fn matches(self, glyph: u16, value: u16) -> bool {
        match self {
            Matcher::Glyph => glyph == value,
            Matcher::Class(classes) => class_of(classes, glyph) == value,
            Matcher::Coverage(base) => coverage(base.sub(value as usize), glyph).is_some(),
        }
    }
}

/// A list of `count` 16-bit values to match against consecutive glyphs.
#[derive(Debug, Clone, Copy)]
struct Sequence<'a> {
    values: Bytes<'a>,
    count: usize,
    matcher: Matcher<'a>,
}

/// The lookup currently being applied.
#[derive(Debug, Clone, Copy)]
struct Active {
    index: u16,
    flags: u16,
    mark_set: u16,
    mask: u8,
    value: u32,
}

/// One pass of a layout table (`GSUB` or `GPOS`) over the glyph buffer.
struct Run<'a> {
    lookups: Bytes<'a>,
    positioning: bool,
    gdef: Gdef<'a>,
    coords: &'a [i32],
    buffer: Vec<Glyph>,
    max_len: usize,
}

impl<'a> Run<'a> {
    fn new(
        table: Bytes<'a>,
        positioning: bool,
        gdef: Gdef<'a>,
        coords: &'a [i32],
        buffer: Vec<Glyph>,
    ) -> Self {
        Self {
            lookups: table.sub(table.u16(8) as usize),
            positioning,
            gdef,
            coords,
            max_len: buffer.len().saturating_mul(64).max(1024),
            buffer,
        }
    }

    fn apply_stage(&mut self, stage: &[Planned]) {
        for planned in stage {
            let Some((active, _)) = self.open(planned.lookup, planned.mask, planned.value) else {
                continue;
            };
            // Bounds the work a looping font can cause.
            let mut budget = self.buffer.len().saturating_mul(8).max(4096);
            let mut at = 0;
            while at < self.buffer.len() && budget > 0 {
                budget -= 1;
                let glyph = self.buffer[at];
                let eligible = glyph.mask & active.mask != 0
                    && !self.gdef.skips(glyph.id, active.flags, active.mark_set);
                at = eligible
                    .then(|| self.apply_at(planned.lookup, at, planned.mask, planned.value, 0))
                    .flatten()
                    .unwrap_or(at + 1);
            }
        }
    }

    fn open(&self, index: u16, mask: u8, value: u32) -> Option<(Active, Bytes<'a>)> {
        if index >= self.lookups.u16(0) {
            return None;
        }
        let lookup = self
            .lookups
            .sub(self.lookups.u16(2 + 2 * index as usize) as usize);
        let flags = lookup.u16(2);
        let mark_set = if flags & USE_MARK_FILTERING_SET != 0 {
            lookup.u16(6 + 2 * lookup.u16(4) as usize)
        } else {
            0
        };
        let active = Active {
            index,
            flags,
            mark_set,
            mask,
            value,
        };
        Some((active, lookup))
    }

    /// Tries a lookup's subtables at one position. On success returns the
    /// position to continue from.
    fn apply_at(
        &mut self,
        index: u16,
        at: usize,
        mask: u8,
        value: u32,
        depth: u32,
    ) -> Option<usize> {
        if depth > MAX_NESTING || at >= self.buffer.len() {
            return None;
        }
        let (active, lookup) = self.open(index, mask, value)?;
        let extension = if self.positioning { 9 } else { 7 };
        for i in 0..lookup.u16(4) as usize {
            let mut kind = lookup.u16(0);
            let mut subtable = lookup.sub(lookup.u16(6 + 2 * i) as usize);
            if kind == extension {
                kind = subtable.u16(2);
                subtable = subtable.sub(subtable.u32(4) as usize);
            }
            let applied = match (self.positioning, kind) {
                (false, 1) => self.single_substitution(subtable, at),
                (false, 2) => self.multiple_substitution(subtable, at),
                (false, 3) => self.alternate_substitution(subtable, at, &active),
                (false, 4) => self.ligature_substitution(subtable, at, &active),
                (false, 5) | (true, 7) => self.context(subtable, at, &active, false, depth),
                (false, 6) | (true, 8) => self.context(subtable, at, &active, true, depth),
                (true, 1) => self.single_adjustment(subtable, at),
                (true, 2) => self.pair_adjustment(subtable, at, &active),
                _ => None,
            };
            if applied.is_some() {
                return applied;
            }
        }
        None
    }

    fn skips(&self, at: usize, active: &Active) -> bool {
        self.gdef
            .skips(self.buffer[at].id, active.flags, active.mark_set)
    }

    /// The next glyph after `at` the lookup does not pass over.
    fn next(&self, at: usize, active: &Active) -> Option<usize> {
        (at + 1..self.buffer.len()).find(|&i| !self.skips(i, active))
    }

    /// The nearest glyph before `at` the lookup does not pass over.
    fn previous(&self, at: usize, active: &Active) -> Option<usize> {
        (0..at).rev().find(|&i| !self.skips(i, active))
    }

    fn single_substitution(&mut self, table: Bytes, at: usize) -> Option<usize> {
        let glyph = self.buffer[at].id;
        let index = coverage(table.sub(table.u16(2) as usize), glyph)?;
        let replacement = match table.u16(0) {
            1 => glyph.wrapping_add(table.u16(4)),
            2 if index < table.u16(4) => table.u16(6 + 2 * index as usize),
            _ => return None,
        };
        self.buffer[at].id = replacement;
        Some(at + 1)
    }

    fn multiple_substitution(&mut self, table: Bytes, at: usize) -> Option<usize> {
        let index = coverage(table.sub(table.u16(2) as usize), self.buffer[at].id)?;
        if table.u16(0) != 1 || index >= table.u16(4) {
            return None;
        }
        let sequence = table.sub(table.u16(6 + 2 * index as usize) as usize);
        let count = sequence.u16(0) as usize;
        if self.buffer.len() + count > self.max_len {
            return None;
        }
        let original = self.buffer[at];
        let replacements = (0..count).map(|i| Glyph {
            id: sequence.u16(2 + 2 * i),
            ..original
        });
        self.buffer.splice(at..=at, replacements);
        Some(at + count)
    }

    fn alternate_substitution(
        &mut self,
        table: Bytes,
        at: usize,
        active: &Active,
    ) -> Option<usize> {
        let index = coverage(table.sub(table.u16(2) as usize), self.buffer[at].id)?;
        if table.u16(0) != 1 || index >= table.u16(4) {
            return None;
        }
        let set = table.sub(table.u16(6 + 2 * index as usize) as usize);
        if active.value == 0 || active.value > u32::from(set.u16(0)) {
            return None;
        }
        self.buffer[at].id = set.u16(2 * active.value as usize);
        Some(at + 1)
    }

    fn ligature_substitution(&mut self, table: Bytes, at: usize, active: &Active) -> Option<usize> {
        let index = coverage(table.sub(table.u16(2) as usize), self.buffer[at].id)?;
        if table.u16(0) != 1 || index >= table.u16(4) {
            return None;
        }
        let set = table.sub(table.u16(6 + 2 * index as usize) as usize);
        for i in 0..set.u16(0) as usize {
            let ligature = set.sub(set.u16(2 + 2 * i) as usize);
            let components = ligature.u16(2) as usize;
            if components == 0 {
                continue;
            }
            let rest = Sequence {
                values: ligature.at(4),
                count: components - 1,
                matcher: Matcher::Glyph,
            };
            let Some(positions) = self.match_input(at, rest, active) else {
                continue;
            };
            let last = *positions.last()?;
            let cluster = self.buffer[at..=last].iter().map(|g| g.cluster).min()?;
            if components > 1 {
                for glyph in &mut self.buffer[at..=last] {
                    glyph.cluster = cluster;
                }
                self.buffer[at].space = Space::None;
            }
            self.buffer[at].id = ligature.u16(0);
            // Drop the absorbed components but keep any marks between them.
            for &position in positions[1..].iter().rev() {
                self.buffer.remove(position);
            }
            return Some(last + 2 - positions.len());
        }
        None
    }

    /// Matches the glyphs after `at` against `rest`, passing over ignored
    /// glyphs. Returns the matched positions, starting with `at` itself.
    fn match_input(&self, at: usize, rest: Sequence, active: &Active) -> Option<Vec<usize>> {
        if rest.count >= MAX_CONTEXT {
            return None;
        }
        let mut positions = Vec::with_capacity(rest.count + 1);
        positions.push(at);
        let mut current = at;
        for i in 0..rest.count {
            current = self.next(current, active)?;
            let glyph = self.buffer[current];
            if glyph.mask & active.mask == 0
                || !rest.matcher.matches(glyph.id, rest.values.u16(2 * i))
            {
                return None;
            }
            positions.push(current);
        }
        Some(positions)
    }

    fn match_backtrack(&self, at: usize, sequence: Sequence, active: &Active) -> bool {
        let mut current = at;
        (0..sequence.count).all(|i| {
            self.previous(current, active).is_some_and(|position| {
                current = position;
                sequence
                    .matcher
                    .matches(self.buffer[position].id, sequence.values.u16(2 * i))
            })
        })
    }

    fn match_lookahead(&self, last: usize, sequence: Sequence, active: &Active) -> bool {
        let mut current = last;
        (0..sequence.count).all(|i| {
            self.next(current, active).is_some_and(|position| {
                current = position;
                sequence
                    .matcher
                    .matches(self.buffer[position].id, sequence.values.u16(2 * i))
            })
        })
    }

    /// Contextual and chaining contextual lookups, all three formats.
    fn context(
        &mut self,
        table: Bytes<'a>,
        at: usize,
        active: &Active,
        chained: bool,
        depth: u32,
    ) -> Option<usize> {
        let glyph = self.buffer[at].id;
        let format = table.u16(0);
        if format == 3 {
            let matcher = Matcher::Coverage(table);
            let mut cursor = 2;
            let mut list = |skip_first: bool| {
                let count = table.u16(cursor) as usize;
                let values = table.at(cursor + 2);
                cursor += 2 + 2 * count;
                (values, count, skip_first)
            };
            let (backtrack, input, lookahead, records, record_count);
            if chained {
                backtrack = list(false);
                input = list(true);
                lookahead = list(false);
                record_count = table.u16(cursor) as usize;
                records = table.at(cursor + 2);
            } else {
                let count = table.u16(2) as usize;
                backtrack = (table, 0, false);
                input = (table.at(6), count, true);
                lookahead = (table, 0, false);
                record_count = table.u16(4) as usize;
                records = table.at(6 + 2 * count);
            }
            if input.1 == 0 || !matcher.matches(glyph, input.0.u16(0)) {
                return None;
            }
            let sequence = |(values, count, skip_first): (Bytes<'a>, usize, bool)| Sequence {
                values: if skip_first { values.at(2) } else { values },
                count: if skip_first { count - 1 } else { count },
                matcher,
            };
            return self.apply_rule(
                at,
                sequence(backtrack),
                sequence(input),
                sequence(lookahead),
                (records, record_count),
                active,
                depth,
            );
        }

        let index = coverage(table.sub(table.u16(2) as usize), glyph)?;
        let (matchers, set_index, sets) = match (format, chained) {
            (1, _) => ([Matcher::Glyph; 3], index, 4),
            (2, false) => {
                let classes = table.sub(table.u16(4) as usize);
                ([Matcher::Class(classes); 3], class_of(classes, glyph), 6)
            }
            (2, true) => {
                let classes = |at: usize| Matcher::Class(table.sub(table.u16(at) as usize));
                let input = table.sub(table.u16(6) as usize);
                (
                    [classes(4), classes(6), classes(8)],
                    class_of(input, glyph),
                    10,
                )
            }
            _ => return None,
        };
        if set_index >= table.u16(sets) {
            return None;
        }
        let set = table.sub(table.u16(sets + 2 + 2 * set_index as usize) as usize);
        for i in 0..set.u16(0) as usize {
            let rule = set.sub(set.u16(2 + 2 * i) as usize);
            if rule.is_empty() {
                continue;
            }
            let mut cursor = 0;
            let mut list = |matcher: Matcher<'a>, skip_first: bool| {
                let count = rule.u16(cursor) as usize;
                let listed = if skip_first {
                    count.saturating_sub(1)
                } else {
                    count
                };
                let values = rule.at(cursor + 2);
                cursor += 2 + 2 * listed;
                Sequence {
                    values,
                    count: listed,
                    matcher,
                }
            };
            let (backtrack, input, lookahead, records);
            if chained {
                backtrack = list(matchers[0], false);
                input = list(matchers[1], true);
                lookahead = list(matchers[2], false);
                records = (rule.at(cursor + 2), rule.u16(cursor) as usize);
            } else {
                let count = (rule.u16(0) as usize).saturating_sub(1);
                let empty = Sequence {
                    values: rule,
                    count: 0,
                    matcher: Matcher::Glyph,
                };
                backtrack = empty;
                lookahead = empty;
                input = Sequence {
                    values: rule.at(4),
                    count,
                    matcher: matchers[1],
                };
                records = (rule.at(4 + 2 * count), rule.u16(2) as usize);
            }
            let applied = self.apply_rule(at, backtrack, input, lookahead, records, active, depth);
            if applied.is_some() {
                return applied;
            }
        }
        None
    }

    /// Matches one contextual rule at `at` and, if it fits, runs its nested
    /// lookups. `input` lists the glyphs after the first.
    #[allow(clippy::too_many_arguments)]
    fn apply_rule(
        &mut self,
        at: usize,
        backtrack: Sequence,
        input: Sequence,
        lookahead: Sequence,
        (records, record_count): (Bytes, usize),
        active: &Active,
        depth: u32,
    ) -> Option<usize> {
        let mut positions = self.match_input(at, input, active)?;
        let last = *positions.last()?;
        if !self.match_backtrack(at, backtrack, active)
            || !self.match_lookahead(last, lookahead, active)
        {
            return None;
        }
        let mut end = last + 1;
        for i in 0..record_count {
            let sequence_index = records.u16(4 * i) as usize;
            let nested = records.u16(4 * i + 2);
            if sequence_index >= positions.len() || (sequence_index == 0 && nested == active.index)
            {
                continue;
            }
            let before = self.buffer.len();
            let position = positions[sequence_index];
            if self
                .apply_at(nested, position, active.mask, active.value, depth + 1)
                .is_none()
            {
                continue;
            }
            // A nested lookup that changed the glyph count shifts what follows.
            let after = self.buffer.len();
            if after > before {
                let grown = after - before;
                if positions.len() + grown > MAX_CONTEXT {
                    break;
                }
                end += grown;
                for later in &mut positions[sequence_index + 1..] {
                    *later += grown;
                }
                for k in 0..grown {
                    positions.insert(sequence_index + 1 + k, position + 1 + k);
                }
            } else if after < before {
                let shrunk = before - after;
                end = end.saturating_sub(shrunk).max(position);
                let dropped = shrunk.min(positions.len() - sequence_index - 1);
                positions.drain(sequence_index + 1..sequence_index + 1 + dropped);
                for later in &mut positions[sequence_index + 1..] {
                    *later = later.saturating_sub(shrunk).max(position);
                }
            }
        }
        Some(end.min(self.buffer.len()).max(at))
    }

    fn single_adjustment(&mut self, table: Bytes, at: usize) -> Option<usize> {
        let index = coverage(table.sub(table.u16(2) as usize), self.buffer[at].id)?;
        let format = table.u16(4);
        let record = match table.u16(0) {
            1 => table.at(6),
            2 if index < table.u16(6) => table.at(8 + value_size(format) * index as usize),
            _ => return None,
        };
        self.adjust(at, format, record, table);
        Some(at + 1)
    }

    fn pair_adjustment(&mut self, table: Bytes, at: usize, active: &Active) -> Option<usize> {
        let index = coverage(table.sub(table.u16(2) as usize), self.buffer[at].id)?;
        let second_at = self.next(at, active)?;
        let second = self.buffer[second_at].id;
        let (format1, format2) = (table.u16(4), table.u16(6));
        let (size1, size2) = (value_size(format1), value_size(format2));
        let (base, record) = match table.u16(0) {
            1 => {
                if index >= table.u16(8) {
                    return None;
                }
                let set = table.sub(table.u16(10 + 2 * index as usize) as usize);
                let record_size = 2 + size1 + size2;
                let (mut low, mut high) = (0, set.u16(0) as usize);
                let mut found = None;
                while low < high {
                    let middle = (low + high) / 2;
                    let record = set.at(2 + record_size * middle);
                    if record.u16(0) < second {
                        low = middle + 1;
                    } else if record.u16(0) > second {
                        high = middle;
                    } else {
                        found = Some(record.at(2));
                        break;
                    }
                }
                (set, found?)
            }
            2 => {
                let class1 = class_of(table.sub(table.u16(8) as usize), self.buffer[at].id);
                let class2 = class_of(table.sub(table.u16(10) as usize), second);
                let (count1, count2) = (table.u16(12), table.u16(14));
                if class1 >= count1 || class2 >= count2 {
                    return None;
                }
                let cell = class1 as usize * count2 as usize + class2 as usize;
                (table, table.at(16 + (size1 + size2) * cell))
            }
            _ => return None,
        };
        self.adjust(at, format1, record, base);
        self.adjust(second_at, format2, record.at(size1), base);
        // A pair that positions its second glyph consumes it.
        Some(if size2 > 0 { second_at + 1 } else { second_at })
    }

    /// Applies a GPOS ValueRecord to one glyph. Device offsets are relative
    /// to `base`.
    fn adjust(&mut self, at: usize, format: u16, record: Bytes, base: Bytes) {
        let mut cursor = 0;
        let mut values = [0.0f32; 4];
        for (bit, value) in values.iter_mut().enumerate() {
            if format & (1 << bit) != 0 {
                *value = f32::from(record.i16(cursor));
                cursor += 2;
            }
        }
        for (bit, value) in values.iter_mut().enumerate() {
            if format & (0x10 << bit) != 0 {
                let device = base.sub(record.u16(cursor) as usize);
                cursor += 2;
                // 0x8000 marks a variation index rather than hinting deltas.
                if device.u16(4) == 0x8000 {
                    let (outer, inner) = (device.u16(0), device.u16(2));
                    *value += item_delta(self.gdef.variations, outer, inner, self.coords);
                }
            }
        }
        let glyph = &mut self.buffer[at];
        glyph.x_offset += values[0];
        glyph.y_offset += values[1];
        glyph.x_advance += values[2];
    }
}

/// The byte size of a ValueRecord with this format.
fn value_size(format: u16) -> usize {
    2 * format.count_ones() as usize
}

/// Kerning from the legacy `kern` table (version 0, format 0 subtables).
fn apply_kern_table(kern: Bytes, gdef: Gdef, buffer: &mut [Glyph]) {
    if kern.is_empty() || kern.u16(0) != 0 {
        return;
    }
    let mut subtable = kern.at(4);
    for _ in 0..kern.u16(2) {
        let length = subtable.u16(2) as usize;
        let coverage = subtable.u16(4);
        // Horizontal, not minimum, not cross-stream, format 0.
        if coverage & 0xFF07 == 0x0001 {
            let pairs = subtable.at(14);
            let pair_count = subtable.u16(6) as usize;
            let mut at = 0;
            while at < buffer.len() {
                let next =
                    (at + 1..buffer.len()).find(|&i| !gdef.skips(buffer[i].id, IGNORE_MARKS, 0));
                let Some(next) = next else {
                    break;
                };
                let key = (u32::from(buffer[at].id) << 16) | u32::from(buffer[next].id);
                let (mut low, mut high) = (0, pair_count);
                while low < high {
                    let middle = (low + high) / 2;
                    let entry = pairs.u32(6 * middle);
                    if entry < key {
                        low = middle + 1;
                    } else if entry > key {
                        high = middle;
                    } else {
                        // Split across the pair so the pen stays monotonic.
                        let half = f32::from(pairs.i16(6 * middle + 4)) / 2.0;
                        buffer[at].x_advance += half;
                        buffer[next].x_advance += half;
                        buffer[next].x_offset += half;
                        break;
                    }
                }
                at = next;
            }
        }
        if length < 6 {
            break;
        }
        subtable = subtable.at(length);
    }
}

/// Gives space characters the font lacks their conventional widths.
fn fallback_spaces(face: &Face, buffer: &mut [Glyph]) {
    let em = f32::from(face.units_per_em());
    let advance_of = |c: char| face.glyph_id(c).map(|glyph| face.hb_advance(glyph));
    for glyph in buffer {
        let advance = match glyph.space {
            Space::None | Space::Plain => continue,
            Space::EmFraction(parts) => Some(em / parts),
            Space::FourEighteenths => Some(em * 4.0 / 18.0),
            Space::Figure => ('0'..='9').find_map(advance_of),
            Space::Punctuation => advance_of('.').or_else(|| advance_of(',')),
            Space::Narrow => Some(face.hb_advance(glyph.id) / 2.0),
        };
        if let Some(advance) = advance {
            glyph.x_advance = advance;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::sfnt::FontFile;

    fn font(name: &str) -> FontFile {
        let path = format!("{}/tests/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
        FontFile::parse(std::fs::read(path).unwrap(), 0).unwrap()
    }

    fn public_sans(weight: f32) -> Face {
        font("publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf").instance(&[(*b"wght", weight)])
    }

    fn syne() -> Face {
        font("syne-8vIH7w4qzmVxm2BL9G78HEY.ttf").instance(&[])
    }

    fn glyphs(shaped: &[ShapedGlyph]) -> Vec<(u16, u32)> {
        shaped.iter().map(|g| (g.glyph, g.cluster)).collect()
    }

    const OFF: fn(&[u8; 4]) -> Feature = |tag| Feature {
        tag: *tag,
        value: 0,
    };
    const ON: fn(&[u8; 4]) -> Feature = |tag| Feature {
        tag: *tag,
        value: 1,
    };

    #[test]
    fn empty_text_shapes_to_nothing() {
        assert!(shape(&syne(), "", &[]).is_empty());
    }

    #[test]
    fn kerning_varies_with_weight() {
        // HarfBuzz: "AV" in Public Sans at 400 and 700.
        let regular = shape(&public_sans(400.0), "AV", &[]);
        assert_eq!(glyphs(&regular), [(1, 0), (54, 1)]);
        assert_eq!(regular[0].x_advance, 1191.875);
        assert_eq!(regular[1].x_advance, 1345.0);
        let bold = shape(&public_sans(700.0), "AV", &[]);
        assert_eq!(bold[0].x_advance, 1231.75);

        let face = public_sans(400.0);
        let unkerned = shape(&face, "AV", &[OFF(b"kern")]);
        assert_eq!(unkerned[0].x_advance, face.hb_advance(1));
        assert!(unkerned[0].x_advance > regular[0].x_advance);
    }

    #[test]
    fn ligatures_merge_clusters_and_can_be_switched_off() {
        let face = syne();
        // HarfBuzz: "ffi" becomes one glyph covering all three letters.
        let shaped = shape(&face, "office", &[]);
        assert_eq!(glyphs(&shaped), [(95, 0), (123, 1), (69, 4), (73, 5)]);
        let plain = shape(&face, "office", &[OFF(b"liga")]);
        assert_eq!(plain.len(), 6);
        assert_eq!(plain[3].cluster, 3);
    }

    #[test]
    fn tabular_figures_are_opt_in() {
        let face = public_sans(400.0);
        let one = face.glyph_id('1').unwrap();
        let proportional = shape(&face, "11", &[]);
        assert_eq!(proportional[0].glyph, one);
        let tabular = shape(&face, "11", &[ON(b"tnum")]);
        assert_ne!(tabular[0].glyph, one);
        let zero = shape(&face, "0", &[ON(b"tnum")]);
        assert_eq!(tabular[0].x_advance, zero[0].x_advance);
    }

    #[test]
    fn fraction_slash_builds_fractions() {
        let face = public_sans(400.0);
        let plain: Vec<u16> = "1⁄2".chars().map(|c| face.glyph_id(c).unwrap()).collect();
        let shaped = shape(&face, "1⁄2", &[]);
        assert_eq!(shaped.len(), 3);
        assert_ne!(shaped[0].glyph, plain[0]);
        assert_ne!(shaped[2].glyph, plain[2]);
        // An ordinary slash leaves the digits alone.
        let ordinary = shape(&face, "1/2", &[]);
        assert_eq!(ordinary[0].glyph, plain[0]);
    }

    #[test]
    fn missing_characters_become_glyph_zero() {
        let shaped = shape(&syne(), "a\u{4E2D}b", &[]);
        assert_eq!(shaped[1].glyph, 0);
        assert_eq!(glyphs(&shaped)[2].1, 4);
    }

    #[test]
    fn missing_spaces_borrow_the_space_glyph() {
        let face = syne();
        let space = face.glyph_id(' ').unwrap();
        assert_eq!(face.glyph_id('\u{2003}'), None);
        let shaped = shape(&face, "\u{2003}\u{2009}", &[]);
        assert_eq!((shaped[0].glyph, shaped[0].x_advance), (space, 1000.0));
        assert_eq!((shaped[1].glyph, shaped[1].x_advance), (space, 200.0));
    }
}
