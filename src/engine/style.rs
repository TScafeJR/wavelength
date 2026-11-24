//! Computed styles: the typed value of every supported property for one element.

use std::rc::Rc;

use crate::values::{CssColor, LengthPct, Rgba, Token, Units, parse_color, split_commas};

/// How an element takes part in layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum Display {
    None,
    Contents,
    Block,
    FlowRoot,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    ListItem,
    Table,
    InlineTable,
    TableRowGroup,
    TableRow,
    TableCell,
    TableCaption,
}

impl Display {
    /// Whether the box sits on a line with its siblings.
    pub fn is_inline_level(self) -> bool {
        matches!(
            self,
            Self::Inline
                | Self::InlineBlock
                | Self::InlineFlex
                | Self::InlineGrid
                | Self::InlineTable
        )
    }

    /// The display a box takes when it is a flex or grid item, floated or positioned.
    pub fn blockified(self) -> Self {
        match self {
            Self::Inline | Self::InlineBlock => Self::Block,
            Self::InlineFlex => Self::Flex,
            Self::InlineGrid => Self::Grid,
            Self::InlineTable => Self::Table,
            Self::TableRowGroup | Self::TableRow | Self::TableCell | Self::TableCaption => {
                Self::Block
            }
            other => other,
        }
    }
}

/// The `position` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

/// A box size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    /// `auto`.
    Auto,
    /// `none`, for maximum sizes.
    None,
    /// A length or percentage.
    Length(LengthPct),
    /// `min-content`.
    MinContent,
    /// `max-content`.
    MaxContent,
    /// `fit-content`.
    FitContent,
}

impl Size {
    /// The length, if this is one.
    pub fn length(self) -> Option<LengthPct> {
        match self {
            Size::Length(length) => Some(length),
            _ => None,
        }
    }
}

/// The `overflow` of one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum Overflow {
    Visible,
    Hidden,
    Clip,
    Scroll,
    Auto,
}

impl Overflow {
    /// Whether content is cut off at the padding edge.
    pub fn clips(self) -> bool {
        self != Overflow::Visible
    }

    /// Whether the box is a scroll container.
    pub fn scrolls(self) -> bool {
        matches!(self, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
    }
}

/// A border line style. Everything that draws is painted solid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum BorderStyle {
    None,
    Solid,
    Dashed,
    Dotted,
}

/// The `text-align` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum TextAlign {
    Start,
    Left,
    Center,
    Right,
    Justify,
    /// `-webkit-center`, which also centres block children.
    WebkitCenter,
}

/// The `text-transform` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// How white space in text is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WhiteSpace {
    /// Whether runs of white space collapse to one space.
    pub collapse: bool,
    /// Whether newlines in the source are kept as line breaks.
    pub preserve_newlines: bool,
    /// Whether lines may wrap.
    pub wrap: bool,
}

/// The `text-wrap-style` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum TextWrapStyle {
    Auto,
    Balance,
    Pretty,
}

/// The `line-height` property.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    /// Whatever the font recommends.
    Normal,
    /// A multiple of the font size.
    Number(f32),
    /// A fixed height in pixels.
    Px(f32),
}

/// The `vertical-align` property.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    /// A shift up from the baseline in pixels.
    Length(f32),
}

/// Alignment keywords shared by the flex and grid properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum Align {
    Auto,
    Normal,
    Stretch,
    Start,
    End,
    Center,
    Baseline,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// One track size in a grid template.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackSize {
    /// `auto`.
    Auto,
    /// `min-content`.
    MinContent,
    /// `max-content`.
    MaxContent,
    /// A length or percentage.
    Length(LengthPct),
    /// A flexible `fr` share.
    Fr(f32),
}

/// A grid track: `minmax(min, max)`, where plain sizes use themselves for both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Track {
    /// The minimum sizing function.
    pub min: TrackSize,
    /// The maximum sizing function.
    pub max: TrackSize,
}

impl Track {
    /// An `auto` track.
    pub const AUTO: Self = Self {
        min: TrackSize::Auto,
        max: TrackSize::Auto,
    };
}

/// A grid template: explicit tracks, with an optional auto-repeated section.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackList {
    /// Tracks before the auto-repeat, or all of them when there is none.
    pub tracks: Vec<Track>,
    /// The tracks of a `repeat(auto-fill | auto-fit, …)` section, and whether it is `auto-fit`.
    pub auto_repeat: Option<(Vec<Track>, bool)>,
    /// Tracks after the auto-repeat.
    pub trailing: Vec<Track>,
}

/// One edge of a grid placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridLine {
    /// `auto`.
    Auto,
    /// A line number, negative when counted from the end.
    Line(i32),
    /// `span N`.
    Span(u32),
}

/// A CSS gradient stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// The colour.
    pub color: CssColor,
    /// The position along the gradient, if given.
    pub position: Option<LengthPct>,
}

/// A background image.
#[derive(Debug, Clone, PartialEq)]
pub enum Image {
    /// `linear-gradient()`, with its angle in degrees clockwise from "to top".
    Linear {
        /// The direction, in degrees.
        angle: LinearDirection,
        /// The colour stops.
        stops: Vec<GradientStop>,
    },
    /// `radial-gradient()` with an explicit or keyword size.
    Radial {
        /// The ellipse radii, or `None` for `farthest-corner`.
        size: Option<(LengthPct, LengthPct)>,
        /// Whether the shape is a circle sized by a keyword.
        circle: bool,
        /// The centre.
        position: (LengthPct, LengthPct),
        /// The colour stops.
        stops: Vec<GradientStop>,
    },
}

/// The direction of a linear gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinearDirection {
    /// An angle in degrees.
    Angle(f32),
    /// Towards a side or corner: (horizontal, vertical) each -1, 0 or 1.
    To(i8, i8),
}

/// One `box-shadow`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    /// The horizontal offset.
    pub x: f32,
    /// The vertical offset.
    pub y: f32,
    /// The blur radius.
    pub blur: f32,
    /// The spread distance.
    pub spread: f32,
    /// The colour.
    pub color: CssColor,
    /// Whether the shadow is drawn inside the box.
    pub inset: bool,
}

/// One function of a `transform` list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransformOp {
    /// `translate(x, y)`.
    Translate(LengthPct, LengthPct),
    /// `scale(x, y)`.
    Scale(f32, f32),
    /// `rotate(deg)`.
    Rotate(f32),
    /// `skew(x, y)` in degrees.
    Skew(f32, f32),
    /// `matrix(a, b, c, d, e, f)`.
    Matrix([f32; 6]),
}

/// An SVG `fill` or `stroke`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Paint {
    /// Nothing is drawn.
    None,
    /// A solid colour.
    Color(CssColor),
}

/// The marker a list item draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the variants are the CSS keywords")]
pub enum ListStyle {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
}

/// Which lines decorate text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecorationLines {
    /// An underline.
    pub underline: bool,
    /// A line through the middle.
    pub line_through: bool,
    /// A line above.
    pub overline: bool,
}

/// What a parser needs besides the tokens.
#[derive(Debug, Clone, Copy)]
pub struct Cx<'a> {
    /// What relative units resolve against.
    pub units: Units,
    /// The parent's computed style.
    pub parent: &'a ComputedStyle,
}

type Lp = LengthPct;

macro_rules! properties {
    ($( $css:literal => $field:ident : $ty:ty = $initial:expr, $inherited:literal, $parser:expr; )*) => {
        /// The computed value of every supported property.
        #[derive(Debug, Clone, PartialEq)]
        #[allow(missing_docs, reason = "each field is the CSS property of the same name")]
        pub struct ComputedStyle {
            $(pub $field: $ty,)*
        }

        impl ComputedStyle {
            /// Every property at its initial value.
            pub fn initial() -> Self {
                Self { $($field: $initial,)* }
            }

            /// The style a child starts from: inherited properties copied, the rest initial.
            pub fn inherit(parent: &Self) -> Self {
                let initial = Self::initial();
                Self { $($field: if $inherited { parent.$field.clone() } else { initial.$field },)* }
            }

            /// Copies one longhand from another style. Returns false for unknown names.
            pub fn copy_longhand(&mut self, name: &str, from: &Self) -> bool {
                match name {
                    $($css => self.$field = from.$field.clone(),)*
                    _ => return false,
                }
                true
            }

            /// Whether the named longhand inherits by default.
            pub fn is_inherited(name: &str) -> bool {
                match name {
                    $($css => $inherited,)*
                    _ => false,
                }
            }

            /// Parses and sets one longhand. Returns false for unknown names.
            pub fn set_longhand(&mut self, name: &str, tokens: &[Token], cx: &Cx<'_>) -> bool {
                match name {
                    $($css => {
                        let parse: fn(&[Token], &Cx<'_>) -> Option<$ty> = $parser;
                        if let Some(value) = parse(tokens, cx) {
                            self.$field = value;
                        }
                    })*
                    _ => return false,
                }
                true
            }
        }
    };
}

properties! {
    "display" => display: Display = Display::Inline, false, display;
    "position" => position: Position = Position::Static, false, |t, _| keyword(t, &[
        ("static", Position::Static), ("relative", Position::Relative), ("absolute", Position::Absolute),
        ("fixed", Position::Fixed), ("sticky", Position::Sticky), ("-webkit-sticky", Position::Sticky)]);
    "top" => top: Option<Lp> = None, false, auto_or_length;
    "right" => right: Option<Lp> = None, false, auto_or_length;
    "bottom" => bottom: Option<Lp> = None, false, auto_or_length;
    "left" => left: Option<Lp> = None, false, auto_or_length;
    "z-index" => z_index: Option<i32> = None, false, |t, cx| match one(t)? {
        token if token.is_ident("auto") => Some(None),
        token => cx.units.number(token).map(|n| Some(n as i32)),
    };
    "float" => float: bool = false, false, |t, _| keyword(t, &[("none", false), ("left", true), ("right", true)]);
    "box-sizing" => border_box: bool = false, false, |t, _| keyword(t, &[("border-box", true), ("content-box", false)]);
    "width" => width: Size = Size::Auto, false, size;
    "height" => height: Size = Size::Auto, false, size;
    "min-width" => min_width: Size = Size::Auto, false, size;
    "min-height" => min_height: Size = Size::Auto, false, size;
    "max-width" => max_width: Size = Size::None, false, size;
    "max-height" => max_height: Size = Size::None, false, size;
    "margin-top" => margin_top: Option<Lp> = Some(Lp::ZERO), false, auto_or_length;
    "margin-right" => margin_right: Option<Lp> = Some(Lp::ZERO), false, auto_or_length;
    "margin-bottom" => margin_bottom: Option<Lp> = Some(Lp::ZERO), false, auto_or_length;
    "margin-left" => margin_left: Option<Lp> = Some(Lp::ZERO), false, auto_or_length;
    "padding-top" => padding_top: Lp = Lp::ZERO, false, non_negative_length;
    "padding-right" => padding_right: Lp = Lp::ZERO, false, non_negative_length;
    "padding-bottom" => padding_bottom: Lp = Lp::ZERO, false, non_negative_length;
    "padding-left" => padding_left: Lp = Lp::ZERO, false, non_negative_length;
    "border-top-width" => border_top_width: f32 = 3.0, false, border_width;
    "border-right-width" => border_right_width: f32 = 3.0, false, border_width;
    "border-bottom-width" => border_bottom_width: f32 = 3.0, false, border_width;
    "border-left-width" => border_left_width: f32 = 3.0, false, border_width;
    "border-top-style" => border_top_style: BorderStyle = BorderStyle::None, false, border_style;
    "border-right-style" => border_right_style: BorderStyle = BorderStyle::None, false, border_style;
    "border-bottom-style" => border_bottom_style: BorderStyle = BorderStyle::None, false, border_style;
    "border-left-style" => border_left_style: BorderStyle = BorderStyle::None, false, border_style;
    "border-top-color" => border_top_color: CssColor = CssColor::Current(1.0), false, color;
    "border-right-color" => border_right_color: CssColor = CssColor::Current(1.0), false, color;
    "border-bottom-color" => border_bottom_color: CssColor = CssColor::Current(1.0), false, color;
    "border-left-color" => border_left_color: CssColor = CssColor::Current(1.0), false, color;
    "border-top-left-radius" => radius_top_left: (Lp, Lp) = (Lp::ZERO, Lp::ZERO), false, radius;
    "border-top-right-radius" => radius_top_right: (Lp, Lp) = (Lp::ZERO, Lp::ZERO), false, radius;
    "border-bottom-right-radius" => radius_bottom_right: (Lp, Lp) = (Lp::ZERO, Lp::ZERO), false, radius;
    "border-bottom-left-radius" => radius_bottom_left: (Lp, Lp) = (Lp::ZERO, Lp::ZERO), false, radius;
    "overflow-x" => overflow_x: Overflow = Overflow::Visible, false, overflow;
    "overflow-y" => overflow_y: Overflow = Overflow::Visible, false, overflow;
    "opacity" => opacity: f32 = 1.0, false, |t, cx| cx.units.fraction(one(t)?).map(|o| o.clamp(0.0, 1.0));
    "visibility" => visible: bool = true, true, |t, _| keyword(t, &[("visible", true), ("hidden", false), ("collapse", false)]);
    "transform" => transform: Rc<Vec<TransformOp>> = Rc::new(Vec::new()), false, transform;
    "translate" => translate: Option<(Lp, Lp)> = None, false, |t, cx| {
        if t.len() == 1 && t[0].is_ident("none") { return Some(None); }
        let x = cx.units.length_pct(t.first()?)?;
        let y = match t.get(1) { Some(token) => cx.units.length_pct(token)?, None => Lp::ZERO };
        Some(Some((x, y)))
    };
    "rotate" => rotate: Option<f32> = None, false, |t, cx| {
        if t.len() == 1 && t[0].is_ident("none") { return Some(None); }
        cx.units.angle(t.last()?).map(Some)
    };
    "scale" => scale: Option<(f32, f32)> = None, false, |t, cx| {
        if t.len() == 1 && t[0].is_ident("none") { return Some(None); }
        let x = cx.units.fraction(t.first()?)?;
        let y = match t.get(1) { Some(token) => cx.units.fraction(token)?, None => x };
        Some(Some((x, y)))
    };
    "transform-origin" => transform_origin: (Lp, Lp) = (Lp { px: 0.0, pct: 50.0 }, Lp { px: 0.0, pct: 50.0 }), false, |t, cx| position(t, cx);
    "background-color" => background_color: CssColor = CssColor::Rgba(Rgba::TRANSPARENT), false, color;
    "background-image" => background_image: Rc<Vec<Image>> = Rc::new(Vec::new()), false, background_image;
    "box-shadow" => box_shadow: Rc<Vec<Shadow>> = Rc::new(Vec::new()), false, box_shadow;
    "outline-width" => outline_width: f32 = 3.0, false, border_width;
    "outline-style" => outline_style: BorderStyle = BorderStyle::None, false, border_style;
    "outline-color" => outline_color: CssColor = CssColor::Current(1.0), false, color;
    "outline-offset" => outline_offset: f32 = 0.0, false, |t, cx| cx.units.length(one(t)?);
    "clip-path" => clip_inset: Option<[Lp; 4]> = None, false, clip_path;
    "aspect-ratio" => aspect_ratio: Option<f32> = None, false, |t, cx| {
        let numbers: Vec<f32> = t.iter().filter_map(|token| cx.units.number(token)).collect();
        match numbers[..] {
            [ratio] => Some(Some(ratio)),
            [width, height] if height != 0.0 => Some(Some(width / height)),
            _ if t.iter().all(|token| token.is_ident("auto")) => Some(None),
            _ => None,
        }
    };
    "flex-direction" => flex_column: bool = false, false, |t, _| keyword(t, &[("row", false), ("row-reverse", false), ("column", true), ("column-reverse", true)]);
    "flex-wrap" => flex_wrap: bool = false, false, |t, _| keyword(t, &[("nowrap", false), ("wrap", true), ("wrap-reverse", true)]);
    "justify-content" => justify_content: Align = Align::Normal, false, align;
    "align-items" => align_items: Align = Align::Normal, false, align;
    "align-self" => align_self: Align = Align::Auto, false, align;
    "align-content" => align_content: Align = Align::Normal, false, align;
    "justify-items" => justify_items: Align = Align::Normal, false, align;
    "justify-self" => justify_self: Align = Align::Auto, false, align;
    "flex-grow" => flex_grow: f32 = 0.0, false, |t, cx| cx.units.number(one(t)?).filter(|n| *n >= 0.0);
    "flex-shrink" => flex_shrink: f32 = 1.0, false, |t, cx| cx.units.number(one(t)?).filter(|n| *n >= 0.0);
    "flex-basis" => flex_basis: Size = Size::Auto, false, size;
    "order" => order: i32 = 0, false, |t, cx| cx.units.number(one(t)?).map(|n| n as i32);
    "row-gap" => row_gap: Lp = Lp::ZERO, false, gap;
    "column-gap" => column_gap: Lp = Lp::ZERO, false, gap;
    "grid-template-columns" => grid_template_columns: Rc<TrackList> = Rc::new(TrackList::default()), false, track_list;
    "grid-template-rows" => grid_template_rows: Rc<TrackList> = Rc::new(TrackList::default()), false, track_list;
    "grid-auto-columns" => grid_auto_columns: Track = Track::AUTO, false, |t, cx| track(one(t)?, cx);
    "grid-auto-rows" => grid_auto_rows: Track = Track::AUTO, false, |t, cx| track(one(t)?, cx);
    "grid-auto-flow" => grid_flow_column: bool = false, false, |t, _| Some(t.iter().any(|token| token.is_ident("column")));
    "grid-column-start" => grid_column_start: GridLine = GridLine::Auto, false, grid_line;
    "grid-column-end" => grid_column_end: GridLine = GridLine::Auto, false, grid_line;
    "grid-row-start" => grid_row_start: GridLine = GridLine::Auto, false, grid_line;
    "grid-row-end" => grid_row_end: GridLine = GridLine::Auto, false, grid_line;
    "container-type" => container: bool = false, false, |t, _| keyword(t, &[("normal", false), ("inline-size", true), ("size", true)]);
    "container-name" => container_name: Rc<Vec<String>> = Rc::new(Vec::new()), false, |t, _| {
        Some(Rc::new(t.iter().filter_map(Token::ident).filter(|name| *name != "none").map(str::to_owned).collect()))
    };
    "animation-name" => animation_name: Option<Rc<str>> = None, false, |t, _| match one(t)? {
        Token::Ident(name) if name == "none" => Some(None),
        Token::Ident(name) | Token::Str(name) => Some(Some(Rc::from(name.to_ascii_lowercase()))),
        _ => None,
    };
    "animation-iteration-count" => animation_infinite: bool = false, false, |t, _| Some(one(t)?.is_ident("infinite"));
    "animation-fill-mode" => animation_fills_forwards: bool = false, false, |t, _| keyword(t, &[("none", false), ("backwards", false), ("forwards", true), ("both", true)]);
    "will-change" => will_change_stacking: bool = false, false, |t, _| Some(t.iter().any(|token| matches!(token.ident(), Some("transform" | "opacity" | "filter" | "top" | "left" | "bottom" | "right" | "z-index" | "translate" | "scale" | "rotate"))));
    "isolation" => isolate: bool = false, false, |t, _| keyword(t, &[("auto", false), ("isolate", true)]);
    "text-decoration-line" => decoration_line: DecorationLines = DecorationLines::default(), false, |t, _| {
        let has = |name: &str| t.iter().any(|token| token.is_ident(name));
        (has("none") || has("underline") || has("line-through") || has("overline")).then(|| DecorationLines {
            underline: has("underline"), line_through: has("line-through"), overline: has("overline"),
        })
    };
    "text-decoration-color" => decoration_color: CssColor = CssColor::Current(1.0), false, color;
    "text-decoration-thickness" => decoration_thickness: Option<f32> = None, false, |t, cx| match one(t)? {
        token if token.is_ident("auto") || token.is_ident("from-font") => Some(None),
        token => cx.units.length(token).map(Some),
    };
    "text-underline-offset" => underline_offset: Option<f32> = None, true, |t, cx| match one(t)? {
        token if token.is_ident("auto") => Some(None),
        token => cx.units.length(token).map(Some),
    };
    "text-overflow" => text_overflow_ellipsis: bool = false, false, |t, _| keyword(t, &[("clip", false), ("ellipsis", true)]);
    "vertical-align" => vertical_align: VerticalAlign = VerticalAlign::Baseline, false, |t, cx| {
        keyword(t, &[("baseline", VerticalAlign::Baseline), ("sub", VerticalAlign::Sub), ("super", VerticalAlign::Super),
            ("top", VerticalAlign::Top), ("text-top", VerticalAlign::TextTop), ("middle", VerticalAlign::Middle),
            ("bottom", VerticalAlign::Bottom), ("text-bottom", VerticalAlign::TextBottom)])
            .or_else(|| {
                let length = cx.units.length_pct(one(t)?)?;
                Some(VerticalAlign::Length(length.px + length.pct / 100.0 * cx.units.lh))
            })
    };
    "object-fit" => object_fit_contain: bool = false, false, |t, _| Some(one(t)?.is_ident("contain"));
    "appearance" => appearance_none: bool = false, false, |t, _| Some(one(t)?.is_ident("none"));
    "table-layout" => table_fixed: bool = false, false, |t, _| keyword(t, &[("auto", false), ("fixed", true)]);
    "content" => content: Option<Rc<str>> = None, false, |t, _| match t {
        [Token::Str(text)] => Some(Some(Rc::from(text.as_str()))),
        [token] if token.is_ident("none") || token.is_ident("normal") => Some(None),
        _ => None,
    };

    "color" => color: Rgba = Rgba::BLACK, true, |t, cx| Some(parse_color(one(t)?, &cx.units)?.resolve(cx.parent.color));
    "font-family" => font_family: Rc<Vec<String>> = Rc::new(Vec::new()), true, font_family;
    "font-size" => font_size: f32 = 16.0, true, font_size;
    "font-weight" => font_weight: f32 = 400.0, true, |t, cx| match one(t)? {
        Token::Ident(name) => match name.as_str() {
            "normal" => Some(400.0),
            "bold" => Some(700.0),
            "bolder" => Some(match cx.parent.font_weight { w if w < 350.0 => 400.0, w if w < 550.0 => 700.0, _ => 900.0 }),
            "lighter" => Some(match cx.parent.font_weight { w if w < 550.0 => 100.0, w if w < 750.0 => 400.0, _ => 700.0 }),
            _ => None,
        },
        token => cx.units.number(token).filter(|w| (1.0..=1000.0).contains(w)),
    };
    "font-style" => italic: bool = false, true, |t, _| Some(match t.first()?.ident()? {
        "normal" => false,
        "italic" | "oblique" => true,
        _ => return None,
    });
    "line-height" => line_height: LineHeight = LineHeight::Normal, true, line_height;
    "font-feature-settings" => font_features: Rc<Vec<([u8; 4], u32)>> = Rc::new(Vec::new()), true, font_features;
    "font-variation-settings" => font_variations: Rc<Vec<([u8; 4], f32)>> = Rc::new(Vec::new()), true, |t, cx| {
        if t.len() == 1 && t[0].is_ident("normal") { return Some(Rc::new(Vec::new())); }
        let mut settings = Vec::new();
        for part in split_commas(t) {
            let [Token::Str(tag), value] = part else { return None; };
            settings.push((tag_of(tag)?, cx.units.number(value)?));
        }
        Some(Rc::new(settings))
    };
    "font-variant-numeric" => tabular_nums: bool = false, true, |t, _| Some(t.iter().any(|token| token.is_ident("tabular-nums")));
    "-webkit-font-smoothing" => font_smoothing_antialiased: bool = false, true, |t, _| keyword(t, &[("auto", false), ("subpixel-antialiased", false), ("antialiased", true), ("none", true)]);
    "letter-spacing" => letter_spacing: f32 = 0.0, true, |t, cx| match one(t)? {
        token if token.is_ident("normal") => Some(0.0),
        token => cx.units.length(token),
    };
    "word-spacing" => word_spacing: f32 = 0.0, true, |t, cx| match one(t)? {
        token if token.is_ident("normal") => Some(0.0),
        token => cx.units.length(token),
    };
    "text-align" => text_align: TextAlign = TextAlign::Start, true, |t, _| keyword(t, &[
        ("start", TextAlign::Start), ("left", TextAlign::Left), ("center", TextAlign::Center), ("right", TextAlign::Right),
        ("end", TextAlign::Right), ("justify", TextAlign::Justify), ("-webkit-center", TextAlign::WebkitCenter),
        ("-moz-center", TextAlign::WebkitCenter), ("-webkit-match-parent", TextAlign::Start)]);
    "text-transform" => text_transform: TextTransform = TextTransform::None, true, |t, _| keyword(t, &[
        ("none", TextTransform::None), ("uppercase", TextTransform::Uppercase),
        ("lowercase", TextTransform::Lowercase), ("capitalize", TextTransform::Capitalize)]);
    "white-space-collapse" => white_space_collapse: (bool, bool) = (true, false), true, |t, _| keyword(t, &[
        ("collapse", (true, false)), ("preserve", (false, true)), ("preserve-breaks", (true, true)), ("break-spaces", (false, true))]);
    "text-wrap-mode" => text_wrap: bool = true, true, |t, _| keyword(t, &[("wrap", true), ("nowrap", false)]);
    "text-wrap-style" => text_wrap_style: TextWrapStyle = TextWrapStyle::Auto, true, |t, _| keyword(t, &[
        ("auto", TextWrapStyle::Auto), ("balance", TextWrapStyle::Balance), ("pretty", TextWrapStyle::Pretty), ("stable", TextWrapStyle::Auto)]);
    "overflow-wrap" => overflow_wrap_anywhere: bool = false, true, |t, _| keyword(t, &[("normal", false), ("break-word", true), ("anywhere", true)]);
    "word-break" => word_break_all: bool = false, true, |t, _| keyword(t, &[("normal", false), ("break-all", true), ("keep-all", false), ("break-word", true)]);
    "text-indent" => text_indent: Lp = Lp::ZERO, true, |t, cx| cx.units.length_pct(one(t)?);
    "tab-size" => tab_size: f32 = 8.0, true, |t, cx| cx.units.number(one(t)?);
    "list-style-type" => list_style: ListStyle = ListStyle::Disc, true, |t, _| Some(match one(t)? {
        Token::Ident(name) => match name.as_str() {
            "none" => ListStyle::None,
            "disc" => ListStyle::Disc,
            "circle" => ListStyle::Circle,
            "square" => ListStyle::Square,
            _ => ListStyle::Decimal,
        },
        _ => return None,
    });
    "list-style-position" => list_inside: bool = false, true, |t, _| keyword(t, &[("outside", false), ("inside", true)]);
    "border-collapse" => border_collapse: bool = false, true, |t, _| keyword(t, &[("separate", false), ("collapse", true)]);
    "border-spacing" => border_spacing: (f32, f32) = (0.0, 0.0), true, |t, cx| {
        let x = cx.units.length(t.first()?)?;
        let y = match t.get(1) { Some(token) => cx.units.length(token)?, None => x };
        Some((x, y))
    };
    "fill" => fill: Paint = Paint::Color(CssColor::Rgba(Rgba::BLACK)), true, paint;
    "stroke" => stroke: Paint = Paint::None, true, paint;
    "stroke-width" => stroke_width: f32 = 1.0, true, |t, cx| cx.units.length(one(t)?).or_else(|| cx.units.number(one(t)?));
    "stroke-linecap" => stroke_linecap: u8 = 0, true, |t, _| keyword(t, &[("butt", 0), ("round", 1), ("square", 2)]);
    "stroke-linejoin" => stroke_linejoin: u8 = 0, true, |t, _| keyword(t, &[("miter", 0), ("round", 1), ("bevel", 2)]);
    "stroke-miterlimit" => stroke_miterlimit: f32 = 4.0, true, |t, cx| cx.units.number(one(t)?);
    "stroke-dasharray" => stroke_dasharray: Rc<Vec<f32>> = Rc::new(Vec::new()), true, |t, cx| {
        if t.len() == 1 && t[0].is_ident("none") { return Some(Rc::new(Vec::new())); }
        let values: Option<Vec<f32>> = t.iter().filter(|token| **token != Token::Comma)
            .map(|token| cx.units.length(token).or_else(|| cx.units.number(token))).collect();
        values.map(Rc::new)
    };
    "stroke-dashoffset" => stroke_dashoffset: f32 = 0.0, true, |t, cx| cx.units.length(one(t)?).or_else(|| cx.units.number(one(t)?));
    "fill-rule" => fill_even_odd: bool = false, true, |t, _| keyword(t, &[("nonzero", false), ("evenodd", true)]);
    "clip-rule" => clip_even_odd: bool = false, true, |t, _| keyword(t, &[("nonzero", false), ("evenodd", true)]);
    "fill-opacity" => fill_opacity: f32 = 1.0, true, |t, cx| cx.units.fraction(one(t)?).map(|o| o.clamp(0.0, 1.0));
    "stroke-opacity" => stroke_opacity: f32 = 1.0, true, |t, cx| cx.units.fraction(one(t)?).map(|o| o.clamp(0.0, 1.0));
}

impl ComputedStyle {
    /// The white-space behaviour of text in this box.
    pub fn white_space(&self) -> WhiteSpace {
        WhiteSpace {
            collapse: self.white_space_collapse.0,
            preserve_newlines: self.white_space_collapse.1,
            wrap: self.text_wrap,
        }
    }

    /// The used border widths as (top, right, bottom, left): zero where the style draws nothing.
    pub fn border_widths(&self) -> [f32; 4] {
        let used = |style: BorderStyle, width: f32| {
            if style == BorderStyle::None {
                0.0
            } else {
                width
            }
        };
        [
            used(self.border_top_style, self.border_top_width),
            used(self.border_right_style, self.border_right_width),
            used(self.border_bottom_style, self.border_bottom_width),
            used(self.border_left_style, self.border_left_width),
        ]
    }

    /// Whether the box is taken out of flow by its position.
    pub fn is_out_of_flow(&self) -> bool {
        matches!(self.position, Position::Absolute | Position::Fixed)
    }

    /// Whether any transform applies to the box.
    pub fn has_transform(&self) -> bool {
        !self.transform.is_empty()
            || self.translate.is_some()
            || self.rotate.is_some()
            || self.scale.is_some()
    }

    /// Whether the box starts a stacking context.
    pub fn is_stacking_context(&self) -> bool {
        (self.z_index.is_some() && self.position != Position::Static)
            || matches!(self.position, Position::Fixed | Position::Sticky)
            || self.opacity < 1.0
            || self.has_transform()
            || self.will_change_stacking
            || self.isolate
            || self.clip_inset.is_some()
            || self.container
    }
}

fn one(tokens: &[Token]) -> Option<&Token> {
    match tokens {
        [token] => Some(token),
        _ => None,
    }
}

fn keyword<T: Copy>(tokens: &[Token], table: &[(&str, T)]) -> Option<T> {
    let name = one(tokens)?.ident()?;
    table
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, value)| *value)
}

fn display(tokens: &[Token], _: &Cx<'_>) -> Option<Display> {
    keyword(
        tokens,
        &[
            ("none", Display::None),
            ("contents", Display::Contents),
            ("block", Display::Block),
            ("flow-root", Display::FlowRoot),
            ("inline", Display::Inline),
            ("inline-block", Display::InlineBlock),
            ("flex", Display::Flex),
            ("inline-flex", Display::InlineFlex),
            ("grid", Display::Grid),
            ("inline-grid", Display::InlineGrid),
            ("list-item", Display::ListItem),
            ("table", Display::Table),
            ("inline-table", Display::InlineTable),
            ("table-row-group", Display::TableRowGroup),
            ("table-header-group", Display::TableRowGroup),
            ("table-footer-group", Display::TableRowGroup),
            ("table-row", Display::TableRow),
            ("table-cell", Display::TableCell),
            ("table-caption", Display::TableCaption),
            ("-webkit-box", Display::Flex),
        ],
    )
}

fn auto_or_length(tokens: &[Token], cx: &Cx<'_>) -> Option<Option<Lp>> {
    let token = one(tokens)?;
    if token.is_ident("auto") {
        return Some(None);
    }
    cx.units.length_pct(token).map(Some)
}

fn non_negative_length(tokens: &[Token], cx: &Cx<'_>) -> Option<Lp> {
    cx.units
        .length_pct(one(tokens)?)
        .filter(|length| length.px >= 0.0 || length.has_percent())
}

fn size(tokens: &[Token], cx: &Cx<'_>) -> Option<Size> {
    let token = one(tokens)?;
    Some(match token {
        Token::Ident(name) => match name.as_str() {
            "auto" => Size::Auto,
            "none" => Size::None,
            "min-content" | "-webkit-min-content" => Size::MinContent,
            "max-content" | "-webkit-max-content" => Size::MaxContent,
            "fit-content" | "-webkit-fit-content" | "-moz-fit-content" => Size::FitContent,
            "content" => Size::Auto,
            _ => return None,
        },
        Token::Function(name, _) if name == "fit-content" => Size::FitContent,
        _ => {
            let length = cx.units.length_pct(token)?;
            if length.px < 0.0 && !length.has_percent() {
                return None;
            }
            // `calc(infinity * 1px)` stands for "no limit".
            Size::Length(Lp {
                px: length.px.min(3.355_443e7),
                pct: length.pct,
            })
        }
    })
}

fn border_width(tokens: &[Token], cx: &Cx<'_>) -> Option<f32> {
    let token = one(tokens)?;
    match token.ident() {
        Some("thin") => Some(1.0),
        Some("medium") => Some(3.0),
        Some("thick") => Some(5.0),
        Some(_) => None,
        // Chrome snaps border widths down to whole device pixels, but never to zero.
        None => cx.units.length(token).filter(|w| *w >= 0.0).map(|width| {
            if width > 0.0 && width < 1.0 {
                1.0
            } else {
                width.floor()
            }
        }),
    }
}

fn border_style(tokens: &[Token], _: &Cx<'_>) -> Option<BorderStyle> {
    keyword(
        tokens,
        &[
            ("none", BorderStyle::None),
            ("hidden", BorderStyle::None),
            ("solid", BorderStyle::Solid),
            ("dashed", BorderStyle::Dashed),
            ("dotted", BorderStyle::Dotted),
            ("double", BorderStyle::Solid),
            ("groove", BorderStyle::Solid),
            ("ridge", BorderStyle::Solid),
            ("inset", BorderStyle::Solid),
            ("outset", BorderStyle::Solid),
            ("auto", BorderStyle::Solid),
        ],
    )
}

fn color(tokens: &[Token], cx: &Cx<'_>) -> Option<CssColor> {
    parse_color(one(tokens)?, &cx.units)
}

fn paint(tokens: &[Token], cx: &Cx<'_>) -> Option<Paint> {
    let token = one(tokens)?;
    if token.is_ident("none") {
        return Some(Paint::None);
    }
    parse_color(token, &cx.units).map(Paint::Color)
}

fn radius(tokens: &[Token], cx: &Cx<'_>) -> Option<(Lp, Lp)> {
    let horizontal = cx.units.length_pct(tokens.first()?)?;
    let vertical = match tokens.get(1) {
        Some(token) => cx.units.length_pct(token)?,
        None => horizontal,
    };
    Some((horizontal, vertical))
}

fn overflow(tokens: &[Token], _: &Cx<'_>) -> Option<Overflow> {
    keyword(
        tokens,
        &[
            ("visible", Overflow::Visible),
            ("hidden", Overflow::Hidden),
            ("clip", Overflow::Clip),
            ("scroll", Overflow::Scroll),
            ("auto", Overflow::Auto),
            ("overlay", Overflow::Auto),
        ],
    )
}

fn align(tokens: &[Token], _: &Cx<'_>) -> Option<Align> {
    // `safe` / `unsafe` / `first` / `last` modifiers are dropped.
    let name = tokens
        .iter()
        .filter_map(Token::ident)
        .find(|name| !matches!(*name, "safe" | "unsafe" | "first" | "last"))?;
    Some(match name {
        "auto" => Align::Auto,
        "normal" => Align::Normal,
        "stretch" => Align::Stretch,
        "flex-start" | "start" | "self-start" | "left" => Align::Start,
        "flex-end" | "end" | "self-end" | "right" => Align::End,
        "center" => Align::Center,
        "baseline" => Align::Baseline,
        "space-between" => Align::SpaceBetween,
        "space-around" => Align::SpaceAround,
        "space-evenly" => Align::SpaceEvenly,
        _ => return None,
    })
}

fn gap(tokens: &[Token], cx: &Cx<'_>) -> Option<Lp> {
    let token = one(tokens)?;
    if token.is_ident("normal") {
        return Some(Lp::ZERO);
    }
    cx.units.length_pct(token)
}

fn track_size(token: &Token, cx: &Cx<'_>) -> Option<TrackSize> {
    Some(match token {
        Token::Ident(name) => match name.as_str() {
            "auto" => TrackSize::Auto,
            "min-content" => TrackSize::MinContent,
            "max-content" => TrackSize::MaxContent,
            _ => return None,
        },
        Token::Dimension(value, unit) if unit == "fr" => TrackSize::Fr(*value),
        _ => TrackSize::Length(cx.units.length_pct(token)?),
    })
}

fn track(token: &Token, cx: &Cx<'_>) -> Option<Track> {
    match token {
        Token::Function(name, arguments) if name == "minmax" => {
            let parts = split_commas(arguments);
            let [min, max] = parts[..] else {
                return None;
            };
            let min = track_size(one(min)?, cx)?;
            Some(Track {
                // A flexible minimum is invalid and behaves as auto.
                min: if matches!(min, TrackSize::Fr(_)) {
                    TrackSize::Auto
                } else {
                    min
                },
                max: track_size(one(max)?, cx)?,
            })
        }
        Token::Function(name, arguments) if name == "fit-content" => {
            let limit = cx.units.length_pct(one(arguments)?)?;
            Some(Track {
                min: TrackSize::Auto,
                max: TrackSize::Length(limit),
            })
        }
        _ => {
            let size = track_size(token, cx)?;
            Some(match size {
                TrackSize::Fr(_) => Track {
                    min: TrackSize::Auto,
                    max: size,
                },
                _ => Track {
                    min: size,
                    max: size,
                },
            })
        }
    }
}

fn track_list(tokens: &[Token], cx: &Cx<'_>) -> Option<Rc<TrackList>> {
    let mut list = TrackList::default();
    if tokens.len() == 1 && tokens[0].is_ident("none") {
        return Some(Rc::new(list));
    }
    for token in tokens {
        match token {
            // Line names.
            Token::Delim('[' | ']') => {}
            Token::Function(name, arguments) if name == "repeat" => {
                let comma = arguments.iter().position(|t| *t == Token::Comma)?;
                let tracks: Vec<Track> = arguments[comma + 1..]
                    .iter()
                    .filter(|t| !matches!(t, Token::Delim('[' | ']')))
                    .map(|t| track(t, cx))
                    .collect::<Option<_>>()?;
                match &arguments[..comma] {
                    [Token::Number(count)] => {
                        for _ in 0..(*count as usize).min(1000) {
                            list_target(&mut list).extend(tracks.iter().copied());
                        }
                    }
                    [Token::Ident(kind)] if kind == "auto-fill" || kind == "auto-fit" => {
                        list.auto_repeat = Some((tracks, kind == "auto-fit"));
                    }
                    _ => return None,
                }
            }
            Token::Ident(name)
                if !matches!(name.as_str(), "auto" | "min-content" | "max-content") =>
            {
                // A line name inside brackets, or `subgrid`.
            }
            _ => {
                let parsed = track(token, cx)?;
                list_target(&mut list).push(parsed);
            }
        }
    }
    Some(Rc::new(list))
}

fn list_target(list: &mut TrackList) -> &mut Vec<Track> {
    if list.auto_repeat.is_some() {
        &mut list.trailing
    } else {
        &mut list.tracks
    }
}

fn grid_line(tokens: &[Token], cx: &Cx<'_>) -> Option<GridLine> {
    match tokens {
        [token] if token.is_ident("auto") => Some(GridLine::Auto),
        [Token::Ident(span), count] if span == "span" => {
            Some(GridLine::Span(cx.units.number(count)?.max(1.0) as u32))
        }
        [token] => Some(GridLine::Line(cx.units.number(token)? as i32)),
        _ => None,
    }
}

fn transform(tokens: &[Token], cx: &Cx<'_>) -> Option<Rc<Vec<TransformOp>>> {
    if tokens.len() == 1 && tokens[0].is_ident("none") {
        return Some(Rc::new(Vec::new()));
    }
    let mut operations = Vec::new();
    for token in tokens {
        let Token::Function(name, arguments) = token else {
            return None;
        };
        let arguments: Vec<&Token> = arguments.iter().filter(|t| **t != Token::Comma).collect();
        let length = |index: usize| match arguments.get(index) {
            Some(token) => cx.units.length_pct(token),
            None => Some(Lp::ZERO),
        };
        let number = |index: usize| arguments.get(index).and_then(|t| cx.units.fraction(t));
        let angle = |index: usize| match arguments.get(index) {
            Some(token) => cx.units.angle(token),
            None => Some(0.0),
        };
        operations.push(match name.as_str() {
            "translate" | "translate3d" => TransformOp::Translate(length(0)?, length(1)?),
            "translatex" => TransformOp::Translate(length(0)?, Lp::ZERO),
            "translatey" => TransformOp::Translate(Lp::ZERO, length(0)?),
            "translatez" => continue,
            "scale" | "scale3d" => {
                let x = number(0)?;
                TransformOp::Scale(x, number(1).unwrap_or(x))
            }
            "scalex" => TransformOp::Scale(number(0)?, 1.0),
            "scaley" => TransformOp::Scale(1.0, number(0)?),
            "scalez" => continue,
            "rotate" | "rotatez" => TransformOp::Rotate(angle(0)?),
            "rotatex" | "rotatey" => {
                if angle(0)? == 0.0 {
                    continue;
                }
                return None;
            }
            "skew" => TransformOp::Skew(angle(0)?, angle(1)?),
            "skewx" => TransformOp::Skew(angle(0)?, 0.0),
            "skewy" => TransformOp::Skew(0.0, angle(0)?),
            "matrix" => {
                let mut matrix = [0.0; 6];
                for (index, slot) in matrix.iter_mut().enumerate() {
                    *slot = number(index)?;
                }
                TransformOp::Matrix(matrix)
            }
            _ => return None,
        });
    }
    Some(Rc::new(operations))
}

/// Parses a `<position>` such as `center top` or `50% 0px`.
fn position(tokens: &[Token], cx: &Cx<'_>) -> Option<(Lp, Lp)> {
    let pct = |pct: f32| Lp { px: 0.0, pct };
    let mut x = None;
    let mut y = None;
    let mut plain = Vec::new();
    for token in tokens {
        match token.ident() {
            Some("left") => x = Some(pct(0.0)),
            Some("right") => x = Some(pct(100.0)),
            Some("top") => y = Some(pct(0.0)),
            Some("bottom") => y = Some(pct(100.0)),
            Some("center") => plain.push(pct(50.0)),
            Some(_) => return None,
            None => plain.push(cx.units.length_pct(token)?),
        }
    }
    let mut plain = plain.into_iter();
    if x.is_none() {
        x = plain.next();
    }
    if y.is_none() {
        y = plain.next();
    }
    Some((x.unwrap_or(pct(50.0)), y.unwrap_or(pct(50.0))))
}

fn gradient_stops(parts: &[&[Token]], cx: &Cx<'_>) -> Option<Vec<GradientStop>> {
    let mut stops = Vec::new();
    for part in parts {
        let mut color = None;
        let mut positions = Vec::new();
        for token in *part {
            match parse_color(token, &cx.units) {
                Some(parsed) => color = Some(parsed),
                None => positions.push(cx.units.length_pct(token)?),
            }
        }
        let color = color?;
        if positions.is_empty() {
            stops.push(GradientStop {
                color,
                position: None,
            });
        }
        for position in positions {
            stops.push(GradientStop {
                color,
                position: Some(position),
            });
        }
    }
    (stops.len() >= 2).then_some(stops)
}

fn background_image(tokens: &[Token], cx: &Cx<'_>) -> Option<Rc<Vec<Image>>> {
    let mut images = Vec::new();
    for layer in split_commas(tokens) {
        let [token] = layer else {
            return None;
        };
        match token {
            Token::Ident(name) if name == "none" => {}
            Token::Function(name, arguments) if name == "linear-gradient" => {
                let mut parts = split_commas(arguments);
                let mut angle = LinearDirection::Angle(180.0);
                if let Some(first) = parts.first() {
                    let first: Vec<&Token> = first
                        .iter()
                        .filter(|t| {
                            !(t.is_ident("in")
                                || t.is_ident("oklab")
                                || t.is_ident("srgb")
                                || t.is_ident("oklch"))
                        })
                        .collect();
                    let consumed = match first[..] {
                        [] => true,
                        [single]
                            if cx.units.angle(single).is_some()
                                && !matches!(single, Token::Number(_)) =>
                        {
                            angle = LinearDirection::Angle(cx.units.angle(single)?);
                            true
                        }
                        [to, ..] if to.is_ident("to") => {
                            let (mut h, mut v) = (0, 0);
                            for side in &first[1..] {
                                match side.ident()? {
                                    "left" => h = -1,
                                    "right" => h = 1,
                                    "top" => v = -1,
                                    "bottom" => v = 1,
                                    _ => return None,
                                }
                            }
                            angle = LinearDirection::To(h, v);
                            true
                        }
                        _ => false,
                    };
                    if consumed {
                        parts.remove(0);
                    }
                }
                images.push(Image::Linear {
                    angle,
                    stops: gradient_stops(&parts, cx)?,
                });
            }
            Token::Function(name, arguments) if name == "radial-gradient" => {
                let mut parts = split_commas(arguments);
                let mut size = None;
                let mut circle = false;
                let mut center = (Lp { px: 0.0, pct: 50.0 }, Lp { px: 0.0, pct: 50.0 });
                let first = *parts.first()?;
                let is_config = first.iter().any(|t| {
                    matches!(
                        t.ident(),
                        Some(
                            "at" | "circle"
                                | "ellipse"
                                | "closest-side"
                                | "farthest-corner"
                                | "farthest-side"
                                | "closest-corner"
                        )
                    )
                }) || first.iter().all(|t| parse_color(t, &cx.units).is_none());
                if is_config {
                    let at = first.iter().position(|t| t.is_ident("at"));
                    let (shape, place) = match at {
                        Some(at) => (&first[..at], Some(&first[at + 1..])),
                        None => (first, None),
                    };
                    let lengths: Vec<Lp> = shape
                        .iter()
                        .filter_map(|t| cx.units.length_pct(t))
                        .collect();
                    circle = shape.iter().any(|t| t.is_ident("circle"));
                    match lengths[..] {
                        [radius] => size = Some((radius, radius)),
                        [rx, ry] => size = Some((rx, ry)),
                        _ => {}
                    }
                    if let Some(place) = place {
                        center = position(place, cx)?;
                    }
                    parts.remove(0);
                }
                images.push(Image::Radial {
                    size,
                    circle,
                    position: center,
                    stops: gradient_stops(&parts, cx)?,
                });
            }
            _ => {}
        }
    }
    Some(Rc::new(images))
}

fn box_shadow(tokens: &[Token], cx: &Cx<'_>) -> Option<Rc<Vec<Shadow>>> {
    if tokens.len() == 1 && tokens[0].is_ident("none") {
        return Some(Rc::new(Vec::new()));
    }
    let mut shadows = Vec::new();
    for layer in split_commas(tokens) {
        let mut lengths = Vec::new();
        let mut shadow_color = CssColor::Current(1.0);
        let mut inset = false;
        for token in layer {
            if token.is_ident("inset") {
                inset = true;
            } else if let Some(length) = cx.units.length(token) {
                lengths.push(length);
            } else {
                shadow_color = parse_color(token, &cx.units)?;
            }
        }
        let (x, y) = (*lengths.first()?, *lengths.get(1)?);
        shadows.push(Shadow {
            x,
            y,
            blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
            spread: lengths.get(3).copied().unwrap_or(0.0),
            color: shadow_color,
            inset,
        });
    }
    Some(Rc::new(shadows))
}

fn clip_path(tokens: &[Token], cx: &Cx<'_>) -> Option<Option<[Lp; 4]>> {
    match one(tokens)? {
        Token::Ident(name) if name == "none" => Some(None),
        Token::Function(name, arguments) if name == "inset" => {
            let lengths: Vec<Lp> = arguments
                .iter()
                .take_while(|t| !t.is_ident("round"))
                .map(|t| cx.units.length_pct(t))
                .collect::<Option<_>>()?;
            let [top, right, bottom, left] = match lengths[..] {
                [all] => [all; 4],
                [v, h] => [v, h, v, h],
                [t, h, b] => [t, h, b, h],
                [t, r, b, l] => [t, r, b, l],
                _ => return None,
            };
            Some(Some([top, right, bottom, left]))
        }
        _ => None,
    }
}

fn font_family(tokens: &[Token], _: &Cx<'_>) -> Option<Rc<Vec<String>>> {
    let mut families = Vec::new();
    for part in split_commas(tokens) {
        match part {
            [Token::Str(name)] => families.push(name.to_ascii_lowercase()),
            [] => return None,
            idents => {
                let words: Option<Vec<&str>> = idents.iter().map(Token::ident).collect();
                families.push(words?.join(" "));
            }
        }
    }
    Some(Rc::new(families))
}

fn font_size(tokens: &[Token], cx: &Cx<'_>) -> Option<f32> {
    let token = one(tokens)?;
    let parent = cx.parent.font_size;
    let size = match token.ident() {
        Some("xx-small") => 9.0,
        Some("x-small") => 10.0,
        Some("small") => 13.0,
        Some("medium") => 16.0,
        Some("large") => 18.0,
        Some("x-large") => 24.0,
        Some("xx-large") => 32.0,
        Some("xxx-large") => 48.0,
        Some("smaller") => parent / 1.2,
        Some("larger") => parent * 1.2,
        Some(_) => return None,
        None => {
            let units = Units {
                em: parent,
                ..cx.units
            };
            let length = units.length_pct(token)?;
            length.px + length.pct * parent / 100.0
        }
    };
    (size.is_finite() && size >= 0.0).then_some(size)
}

fn line_height(tokens: &[Token], cx: &Cx<'_>) -> Option<LineHeight> {
    let token = one(tokens)?;
    if token.is_ident("normal") {
        return Some(LineHeight::Normal);
    }
    if let Some(number) = cx.units.number(token) {
        return (number >= 0.0).then_some(LineHeight::Number(number));
    }
    let length = cx.units.length_pct(token)?;
    Some(LineHeight::Px(length.px + length.pct * cx.units.em / 100.0))
}

fn tag_of(text: &str) -> Option<[u8; 4]> {
    text.as_bytes().try_into().ok()
}

fn font_features(tokens: &[Token], cx: &Cx<'_>) -> Option<Rc<Vec<([u8; 4], u32)>>> {
    if tokens.len() == 1 && tokens[0].is_ident("normal") {
        return Some(Rc::new(Vec::new()));
    }
    let mut features = Vec::new();
    for part in split_commas(tokens) {
        let (tag, value) = match part {
            [Token::Str(tag)] => (tag, 1),
            [Token::Str(tag), Token::Ident(state)] => (tag, u32::from(state != "off")),
            [Token::Str(tag), value] => (tag, cx.units.number(value)? as u32),
            _ => return None,
        };
        features.push((tag_of(tag)?, value));
    }
    Some(Rc::new(features))
}

/// The four sides in CSS order.
const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

fn four<'a>(tokens: &'a [Token]) -> Option<[&'a [Token]; 4]> {
    let part = |index: usize| std::slice::from_ref(&tokens[index]);
    Some(match tokens.len() {
        1 => [part(0); 4],
        2 => [part(0), part(1), part(0), part(1)],
        3 => [part(0), part(1), part(2), part(1)],
        4 => [part(0), part(1), part(2), part(3)],
        _ => return None,
    })
}

fn pair<'a>(tokens: &'a [Token]) -> Option<[&'a [Token]; 2]> {
    let part = |index: usize| std::slice::from_ref(&tokens[index]);
    Some(match tokens.len() {
        1 => [part(0); 2],
        2 => [part(0), part(1)],
        _ => return None,
    })
}

/// One longhand a shorthand expands to: its name and value.
pub type Expanded = Vec<(String, Vec<Token>)>;

fn ident(name: &str) -> Vec<Token> {
    vec![Token::Ident(name.to_owned())]
}

/// Maps a logical property name to its physical one for left-to-right horizontal text.
fn physical(name: &str) -> Option<String> {
    let replaced = [
        ("inline-start", "left"),
        ("inline-end", "right"),
        ("block-start", "top"),
        ("block-end", "bottom"),
    ]
    .iter()
    .find(|(logical, _)| name.contains(logical))
    .map(|(logical, side)| name.replace(logical, side));
    replaced.or_else(|| match name {
        "inline-size" => Some("width".to_owned()),
        "block-size" => Some("height".to_owned()),
        "min-inline-size" => Some("min-width".to_owned()),
        "min-block-size" => Some("min-height".to_owned()),
        "max-inline-size" => Some("max-width".to_owned()),
        "max-block-size" => Some("max-height".to_owned()),
        _ => None,
    })
}

/// Expands a shorthand into longhands. Returns `None` when `name` is not a
/// shorthand, and an empty list when the value is invalid.
pub fn expand_shorthand(name: &str, tokens: &[Token], cx: &Cx<'_>) -> Option<Expanded> {
    let mut out: Expanded = Vec::new();
    let mut push = |name: &str, value: &[Token]| out.push((name.to_owned(), value.to_vec()));
    // CSS-wide keywords apply to every longhand; expand with a harmless sample value.
    let wide = matches!(tokens, [Token::Ident(k)] if matches!(k.as_str(), "inherit" | "initial" | "unset" | "revert" | "revert-layer"));
    match name {
        "margin" | "padding" | "inset" | "border-width" | "border-style" | "border-color" => {
            let sides = if wide {
                [tokens; 4]
            } else {
                four(tokens).unwrap_or([&[]; 4])
            };
            for (side, value) in SIDES.iter().zip(sides) {
                let longhand = match name {
                    "inset" => (*side).to_owned(),
                    "margin" | "padding" => format!("{name}-{side}"),
                    _ => format!("border-{side}-{}", &name[7..]),
                };
                push(&longhand, value);
            }
        }
        "margin-inline"
        | "margin-block"
        | "padding-inline"
        | "padding-block"
        | "inset-inline"
        | "inset-block"
        | "border-inline-width"
        | "border-block-width"
        | "border-inline-style"
        | "border-block-style"
        | "border-inline-color"
        | "border-block-color" => {
            let both = if wide {
                [tokens; 2]
            } else {
                pair(tokens).unwrap_or([&[]; 2])
            };
            let block = name.contains("block");
            let (first, second) = if block {
                ("top", "bottom")
            } else {
                ("left", "right")
            };
            for (side, value) in [first, second].iter().zip(both) {
                let longhand = if name.starts_with("inset") {
                    (*side).to_owned()
                } else if let Some(rest) = name.strip_prefix("border-") {
                    let part = rest.rsplit('-').next().unwrap_or_default();
                    format!("border-{side}-{part}")
                } else {
                    format!("{}-{side}", name.split('-').next().unwrap_or_default())
                };
                push(&longhand, value);
            }
        }
        "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "outline"
        | "border-inline"
        | "border-block"
        | "border-inline-start"
        | "border-inline-end"
        | "border-block-start"
        | "border-block-end" => {
            let (mut width, mut style, mut border_color) =
                (ident("medium"), ident("none"), ident("currentcolor"));
            if wide {
                (width, style, border_color) = (tokens.to_vec(), tokens.to_vec(), tokens.to_vec());
            } else {
                for token in tokens {
                    let single = std::slice::from_ref(token);
                    if border_style(single, cx).is_some() {
                        style = single.to_vec();
                    } else if border_width(single, cx).is_some() {
                        width = single.to_vec();
                    } else if parse_color(token, &cx.units).is_some() {
                        border_color = single.to_vec();
                    } else {
                        return Some(Vec::new());
                    }
                }
            }
            if name == "outline" {
                push("outline-width", &width);
                push("outline-style", &style);
                push("outline-color", &border_color);
            } else {
                let sides: &[&str] = match name {
                    "border" => &SIDES,
                    "border-inline" => &["left", "right"],
                    "border-block" => &["top", "bottom"],
                    "border-inline-start" => &["left"],
                    "border-inline-end" => &["right"],
                    "border-block-start" => &["top"],
                    "border-block-end" => &["bottom"],
                    _ => {
                        std::slice::from_ref(&SIDES[SIDES.iter().position(|s| name.ends_with(s))?])
                    }
                };
                for side in sides {
                    push(&format!("border-{side}-width"), &width);
                    push(&format!("border-{side}-style"), &style);
                    push(&format!("border-{side}-color"), &border_color);
                }
            }
        }
        "border-radius" => {
            let slash = tokens.iter().position(|t| *t == Token::Slash);
            let (horizontal, vertical) = match slash {
                Some(slash) => (&tokens[..slash], &tokens[slash + 1..]),
                None => (tokens, tokens),
            };
            let (Some(h), Some(v)) = (four(horizontal), four(vertical)) else {
                return Some(Vec::new());
            };
            let corners = ["top-left", "top-right", "bottom-right", "bottom-left"];
            for (index, corner) in corners.iter().enumerate() {
                let mut value = h[index].to_vec();
                if slash.is_some() {
                    value.extend_from_slice(v[index]);
                }
                push(&format!("border-{corner}-radius"), &value);
            }
        }
        "border-top-radius" => {}
        "overflow" => {
            let both = if wide {
                [tokens; 2]
            } else {
                pair(tokens).unwrap_or([&[]; 2])
            };
            push("overflow-x", both[0]);
            push("overflow-y", both[1]);
        }
        "gap" | "grid-gap" => {
            let both = if wide {
                [tokens; 2]
            } else {
                pair(tokens).unwrap_or([&[]; 2])
            };
            push("row-gap", both[0]);
            push("column-gap", both[1]);
        }
        "place-items" | "place-content" | "place-self" => {
            let both = if wide {
                [tokens; 2]
            } else {
                pair(tokens).unwrap_or([&[]; 2])
            };
            let suffix = &name[6..];
            push(&format!("align-{suffix}"), both[0]);
            push(&format!("justify-{suffix}"), both[1]);
        }
        "flex-flow" => {
            for token in tokens {
                let single = std::slice::from_ref(token);
                let direction = matches!(
                    token.ident(),
                    Some("row" | "row-reverse" | "column" | "column-reverse")
                );
                push(
                    if direction {
                        "flex-direction"
                    } else {
                        "flex-wrap"
                    },
                    single,
                );
            }
        }
        "flex" => {
            let number = |value: f32| vec![Token::Number(value)];
            let (grow, shrink, basis) = match tokens {
                _ if wide => (tokens.to_vec(), tokens.to_vec(), tokens.to_vec()),
                [Token::Ident(k)] if k == "none" => (number(0.0), number(0.0), ident("auto")),
                [Token::Ident(k)] if k == "auto" => (number(1.0), number(1.0), ident("auto")),
                _ => {
                    let mut numbers = Vec::new();
                    let mut basis = None;
                    for token in tokens {
                        match token {
                            Token::Number(value) if numbers.len() < 2 && basis.is_none() => {
                                numbers.push(*value)
                            }
                            Token::Number(value) if *value == 0.0 => {
                                basis = Some(vec![token.clone()])
                            }
                            _ => basis = Some(vec![token.clone()]),
                        }
                    }
                    let zero_percent = vec![Token::Percentage(0.0)];
                    (
                        number(numbers.first().copied().unwrap_or(1.0)),
                        number(numbers.get(1).copied().unwrap_or(1.0)),
                        basis.unwrap_or(zero_percent),
                    )
                }
            };
            push("flex-grow", &grow);
            push("flex-shrink", &shrink);
            push("flex-basis", &basis);
        }
        "grid-column" | "grid-row" => {
            let slash = tokens.iter().position(|t| *t == Token::Slash);
            let (start, end) = match slash {
                Some(slash) => (&tokens[..slash], tokens[slash + 1..].to_vec()),
                None => (tokens, if wide { tokens.to_vec() } else { ident("auto") }),
            };
            push(&format!("{name}-start"), start);
            push(&format!("{name}-end"), &end);
        }
        "grid-area" => {
            let parts: Vec<&[Token]> = tokens.split(|t| *t == Token::Slash).collect();
            let auto = ident("auto");
            let get = |index: usize| parts.get(index).copied().unwrap_or(&auto);
            push("grid-row-start", get(0));
            push("grid-column-start", get(1));
            push("grid-row-end", get(2));
            push("grid-column-end", get(3));
        }
        "grid-template" => {
            let slash = tokens.iter().position(|t| *t == Token::Slash);
            if let Some(slash) = slash {
                push("grid-template-rows", &tokens[..slash]);
                push("grid-template-columns", &tokens[slash + 1..]);
            } else if wide || matches!(tokens, [Token::Ident(k)] if k == "none") {
                push("grid-template-rows", tokens);
                push("grid-template-columns", tokens);
            }
        }
        "background" => {
            let mut background = ident("transparent");
            let mut image = ident("none");
            if wide {
                (background, image) = (tokens.to_vec(), tokens.to_vec());
            } else {
                let layers = split_commas(tokens);
                let mut images = Vec::new();
                for (index, layer) in layers.iter().enumerate() {
                    let mut layer_image = ident("none");
                    for token in *layer {
                        if matches!(token, Token::Function(f, _) if f.ends_with("-gradient") || f == "url")
                        {
                            layer_image = vec![token.clone()];
                        } else if index + 1 == layers.len()
                            && parse_color(token, &cx.units).is_some()
                        {
                            background = vec![token.clone()];
                        }
                    }
                    if index > 0 {
                        images.push(Token::Comma);
                    }
                    images.extend(layer_image);
                }
                image = images;
            }
            push("background-color", &background);
            push("background-image", &image);
        }
        "text-decoration" | "-webkit-text-decoration" => {
            let (mut lines, mut decoration_color, mut thickness) =
                (Vec::new(), ident("currentcolor"), ident("auto"));
            if wide {
                (lines, decoration_color, thickness) =
                    (tokens.to_vec(), tokens.to_vec(), tokens.to_vec());
            } else {
                for token in tokens {
                    match token.ident() {
                        Some("none" | "underline" | "line-through" | "overline") => {
                            lines.push(token.clone())
                        }
                        Some("solid" | "dotted" | "dashed" | "wavy" | "double" | "blink") => {}
                        Some("auto" | "from-font") => thickness = vec![token.clone()],
                        _ if parse_color(token, &cx.units).is_some() => {
                            decoration_color = vec![token.clone()]
                        }
                        _ if cx.units.length(token).is_some() => thickness = vec![token.clone()],
                        _ => return Some(Vec::new()),
                    }
                }
                if lines.is_empty() {
                    lines = ident("none");
                }
            }
            push("text-decoration-line", &lines);
            push("text-decoration-color", &decoration_color);
            push("text-decoration-thickness", &thickness);
        }
        "-webkit-text-decoration-color" => push("text-decoration-color", tokens),
        "list-style" => {
            for token in tokens {
                let single = std::slice::from_ref(token);
                match token.ident() {
                    Some("inside" | "outside") => push("list-style-position", single),
                    Some(_) => push("list-style-type", single),
                    None => {}
                }
            }
        }
        "white-space" => {
            let (collapse, wrap) = match one(tokens).and_then(Token::ident) {
                Some("normal") => ("collapse", "wrap"),
                Some("nowrap") => ("collapse", "nowrap"),
                Some("pre") => ("preserve", "nowrap"),
                Some("pre-wrap") => ("preserve", "wrap"),
                Some("pre-line") => ("preserve-breaks", "wrap"),
                Some("break-spaces") => ("break-spaces", "wrap"),
                Some(keyword @ ("inherit" | "initial" | "unset")) => (keyword, keyword),
                _ => return Some(Vec::new()),
            };
            push("white-space-collapse", &ident(collapse));
            push("text-wrap-mode", &ident(wrap));
        }
        "text-wrap" => {
            for token in tokens {
                let single = std::slice::from_ref(token);
                match token.ident() {
                    Some("wrap" | "nowrap") => push("text-wrap-mode", single),
                    Some("balance" | "pretty" | "stable" | "auto") => {
                        push("text-wrap-style", single);
                        if tokens.len() == 1 {
                            push("text-wrap-mode", &ident("wrap"));
                        }
                    }
                    Some(_) if wide => {
                        push("text-wrap-mode", single);
                        push("text-wrap-style", single);
                    }
                    _ => {}
                }
            }
        }
        "container" => {
            let slash = tokens.iter().position(|t| *t == Token::Slash);
            match slash {
                Some(slash) => {
                    push("container-name", &tokens[..slash]);
                    push("container-type", &tokens[slash + 1..]);
                }
                None => {
                    push("container-name", tokens);
                    push("container-type", &ident("normal"));
                }
            }
        }
        "animation" | "-webkit-animation" => {
            let first = split_commas(tokens).into_iter().next().unwrap_or_default();
            let (mut animation, mut count, mut fill) =
                (ident("none"), vec![Token::Number(1.0)], ident("none"));
            for token in first {
                match token.ident() {
                    Some("infinite") => count = vec![token.clone()],
                    Some("forwards" | "backwards" | "both") => fill = vec![token.clone()],
                    Some(
                        "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" | "normal"
                        | "reverse" | "alternate" | "alternate-reverse" | "running" | "paused"
                        | "step-start" | "step-end",
                    ) => {}
                    Some(_) => animation = vec![token.clone()],
                    None => {}
                }
            }
            push("animation-name", &animation);
            push("animation-iteration-count", &count);
            push("animation-fill-mode", &fill);
        }
        "font" => {
            let slash_free: Vec<&Token> = tokens.iter().collect();
            let mut index = 0;
            let (mut weight, mut style) = (ident("normal"), ident("normal"));
            while let Some(token) = slash_free.get(index) {
                let single = std::slice::from_ref(*token);
                match token.ident() {
                    Some("italic" | "oblique") => style = single.to_vec(),
                    Some("normal" | "small-caps") => {}
                    Some("bold" | "bolder" | "lighter") => weight = single.to_vec(),
                    Some("inherit" | "initial" | "unset") if tokens.len() == 1 => {
                        for longhand in [
                            "font-style",
                            "font-weight",
                            "font-size",
                            "line-height",
                            "font-family",
                        ] {
                            push(longhand, tokens);
                        }
                        return Some(out);
                    }
                    _ if matches!(token, Token::Number(_)) => weight = single.to_vec(),
                    _ => break,
                }
                index += 1;
            }
            let Some(size_token) = slash_free.get(index) else {
                return Some(Vec::new());
            };
            let mut line = ident("normal");
            index += 1;
            if slash_free.get(index) == Some(&&Token::Slash) {
                line = slash_free
                    .get(index + 1)
                    .map(|t| vec![(*t).clone()])
                    .unwrap_or(line);
                index += 2;
            }
            push("font-style", &style);
            push("font-weight", &weight);
            push("font-size", std::slice::from_ref(*size_token));
            push("line-height", &line);
            push("font-family", &tokens[index.min(tokens.len())..]);
        }
        "-webkit-appearance" => push("appearance", tokens),
        "-webkit-transform" => push("transform", tokens),
        "-webkit-transform-origin" => push("transform-origin", tokens),
        "-webkit-box-shadow" => push("box-shadow", tokens),
        "-webkit-box-sizing" => push("box-sizing", tokens),
        "word-wrap" => push("overflow-wrap", tokens),
        "-webkit-align-items" => push("align-items", tokens),
        "-webkit-justify-content" => push("justify-content", tokens),
        _ => {
            let renamed = physical(name)?;
            // The physical name may itself be a shorthand, such as `border-left`.
            return Some(match expand_shorthand(&renamed, tokens, cx) {
                Some(expanded) => expanded,
                None => vec![(renamed, tokens.to_vec())],
            });
        }
    }
    Some(out)
}
