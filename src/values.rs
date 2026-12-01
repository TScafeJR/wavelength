//! CSS values: a tokenizer for declaration values, `calc()` arithmetic and colours.

/// One component of a declaration value. Whitespace is dropped.
#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    /// An identifier, lowercased.
    Ident(String),
    /// A function with its arguments, the name lowercased.
    Function(String, Vec<Token>),
    /// A plain number.
    Number(f32),
    /// A number with a unit, the unit lowercased.
    Dimension(f32, String),
    /// A percentage.
    Percentage(f32),
    /// A quoted string, without its quotes.
    Str(String),
    /// A `#` followed by a name, as in hex colours.
    Hash(String),
    /// A comma.
    Comma,
    /// A slash.
    Slash,
    /// Any other single character.
    Delim(char),
}

impl Token {
    /// Whether this is the given identifier.
    pub fn is_ident(&self, name: &str) -> bool {
        matches!(self, Token::Ident(ident) if ident == name)
    }

    /// The identifier's text, if this is one.
    pub fn ident(&self) -> Option<&str> {
        match self {
            Token::Ident(ident) => Some(ident),
            _ => None,
        }
    }
}

/// Splits a declaration value into tokens.
pub fn tokenize(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut position = 0;
    tokenize_until(&chars, &mut position, None)
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

fn tokenize_until(chars: &[char], position: &mut usize, close: Option<char>) -> Vec<Token> {
    let mut tokens = Vec::new();
    while let Some(&c) = chars.get(*position) {
        if Some(c) == close {
            *position += 1;
            return tokens;
        }
        let next = chars.get(*position + 1).copied();
        let after = chars.get(*position + 2).copied();
        if c.is_whitespace() {
            *position += 1;
        } else if c == '"' || c == '\'' {
            *position += 1;
            let mut text = String::new();
            while let Some(&inner) = chars.get(*position) {
                *position += 1;
                if inner == c {
                    break;
                }
                if inner == '\\' {
                    // A backslash before a line break carries the string on to the next line.
                    match chars.get(*position) {
                        Some('\n') => *position += 1,
                        Some(_) => text.extend(escape(chars, position)),
                        None => {}
                    }
                } else {
                    text.push(inner);
                }
            }
            tokens.push(Token::Str(text));
        } else if c.is_ascii_digit()
            || (c == '.' && next.is_some_and(|n| n.is_ascii_digit()))
            || ((c == '-' || c == '+')
                && (next.is_some_and(|n| n.is_ascii_digit())
                    || (next == Some('.') && after.is_some_and(|n| n.is_ascii_digit()))))
        {
            tokens.push(number(chars, position));
        } else if is_name_start(c)
            || (c == '-' && next.is_some_and(|n| is_name_start(n) || n == '-'))
            || c == '\\'
        {
            let name = name(chars, position);
            if chars.get(*position) == Some(&'(') {
                *position += 1;
                let lower = name.to_ascii_lowercase();
                if lower == "url" {
                    tokens.push(Token::Function(lower, vec![url(chars, position)]));
                } else {
                    let arguments = tokenize_until(chars, position, Some(')'));
                    tokens.push(Token::Function(lower, arguments));
                }
            } else if name.starts_with("--") {
                tokens.push(Token::Ident(name));
            } else {
                tokens.push(Token::Ident(name.to_ascii_lowercase()));
            }
        } else if c == '#' {
            *position += 1;
            tokens.push(Token::Hash(name(chars, position)));
        } else if c == '(' {
            *position += 1;
            let arguments = tokenize_until(chars, position, Some(')'));
            tokens.push(Token::Function(String::new(), arguments));
        } else {
            *position += 1;
            tokens.push(match c {
                ',' => Token::Comma,
                '/' => Token::Slash,
                other => Token::Delim(other),
            });
        }
    }
    tokens
}

/// The character an escape stands for, from just after its backslash: up to six hex digits and
/// one space after them, or the next character as it is.
fn escape(chars: &[char], position: &mut usize) -> Option<char> {
    let first = *chars.get(*position)?;
    if !first.is_ascii_hexdigit() {
        *position += 1;
        return Some(first);
    }
    let mut code = 0u32;
    let mut digits = 0;
    while digits < 6
        && let Some(digit) = chars.get(*position).and_then(|c| c.to_digit(16))
    {
        code = code * 16 + digit;
        *position += 1;
        digits += 1;
    }
    if chars
        .get(*position)
        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n'))
    {
        *position += 1;
    }
    // Nothing, half of a pair or more than there are stands for the replacement character.
    Some(
        char::from_u32(code)
            .filter(|_| code != 0)
            .unwrap_or('\u{fffd}'),
    )
}

fn name(chars: &[char], position: &mut usize) -> String {
    let mut text = String::new();
    while let Some(&c) = chars.get(*position) {
        if c == '\\' {
            *position += 1;
            text.extend(escape(chars, position));
        } else if is_name(c) {
            text.push(c);
            *position += 1;
        } else {
            break;
        }
    }
    text
}

fn url(chars: &[char], position: &mut usize) -> Token {
    let mut text = String::new();
    while let Some(&c) = chars.get(*position) {
        *position += 1;
        if c == ')' {
            break;
        }
        text.push(c);
    }
    Token::Str(text.trim().trim_matches(['"', '\'']).to_owned())
}

fn number(chars: &[char], position: &mut usize) -> Token {
    let start = *position;
    if matches!(chars.get(*position), Some('+' | '-')) {
        *position += 1;
    }
    while chars.get(*position).is_some_and(|c| c.is_ascii_digit()) {
        *position += 1;
    }
    if chars.get(*position) == Some(&'.')
        && chars.get(*position + 1).is_some_and(|c| c.is_ascii_digit())
    {
        *position += 1;
        while chars.get(*position).is_some_and(|c| c.is_ascii_digit()) {
            *position += 1;
        }
    }
    if matches!(chars.get(*position), Some('e' | 'E')) {
        let sign = usize::from(matches!(chars.get(*position + 1), Some('+' | '-')));
        if chars
            .get(*position + 1 + sign)
            .is_some_and(|c| c.is_ascii_digit())
        {
            *position += 1 + sign;
            while chars.get(*position).is_some_and(|c| c.is_ascii_digit()) {
                *position += 1;
            }
        }
    }
    let text: String = chars[start..*position].iter().collect();
    let value = text.parse::<f32>().unwrap_or(0.0);
    if chars.get(*position) == Some(&'%') {
        *position += 1;
        return Token::Percentage(value);
    }
    if chars
        .get(*position)
        .is_some_and(|&c| is_name_start(c) || c == '-')
    {
        let unit = name(chars, position).to_ascii_lowercase();
        return Token::Dimension(value, unit);
    }
    Token::Number(value)
}

/// Splits a token list on top-level commas.
pub fn split_commas(tokens: &[Token]) -> Vec<&[Token]> {
    tokens.split(|token| *token == Token::Comma).collect()
}

/// What relative units resolve against.
#[derive(Debug, Clone, Copy)]
pub struct Units {
    /// The font size `em` refers to.
    pub em: f32,
    /// The root font size.
    pub rem: f32,
    /// The viewport width.
    pub vw: f32,
    /// The viewport height.
    pub vh: f32,
    /// The advance of `0` in the current font, for `ch`.
    pub ch: f32,
    /// The line height, for `lh`.
    pub lh: f32,
}

/// A length that is `px` plus `pct` percent of some reference size.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LengthPct {
    /// Fixed pixels.
    pub px: f32,
    /// Percent of the reference, where 100 is all of it.
    pub pct: f32,
}

impl LengthPct {
    /// Zero.
    pub const ZERO: Self = Self { px: 0.0, pct: 0.0 };

    /// A fixed length.
    pub const fn px(px: f32) -> Self {
        Self { px, pct: 0.0 }
    }

    /// Whether a percentage is involved.
    pub fn has_percent(self) -> bool {
        self.pct != 0.0
    }

    /// The length in pixels against a reference size.
    pub fn resolve(self, reference: f32) -> f32 {
        self.px + self.pct * reference / 100.0
    }
}

/// The result of evaluating a numeric value or math function.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Numeric {
    /// A unitless number.
    Number(f32),
    /// A length, possibly with a percentage part.
    Length(LengthPct),
    /// An angle in degrees.
    Angle(f32),
    /// A time in seconds.
    Time(f32),
}

impl Units {
    fn dimension(&self, value: f32, unit: &str) -> Option<Numeric> {
        let px = match unit {
            "px" => value,
            "pt" => value * 4.0 / 3.0,
            "pc" => value * 16.0,
            "in" => value * 96.0,
            "cm" => value * 96.0 / 2.54,
            "mm" => value * 96.0 / 25.4,
            "q" => value * 96.0 / 101.6,
            "em" => value * self.em,
            "rem" => value * self.rem,
            "ex" => value * self.em * 0.5,
            "ch" => value * self.ch,
            "lh" => value * self.lh,
            "vw" | "dvw" | "svw" | "lvw" | "vi" => value * self.vw / 100.0,
            "vh" | "dvh" | "svh" | "lvh" | "vb" => value * self.vh / 100.0,
            "vmin" => value * self.vw.min(self.vh) / 100.0,
            "vmax" => value * self.vw.max(self.vh) / 100.0,
            "deg" => return Some(Numeric::Angle(value)),
            "rad" => return Some(Numeric::Angle(value.to_degrees())),
            "grad" => return Some(Numeric::Angle(value * 0.9)),
            "turn" => return Some(Numeric::Angle(value * 360.0)),
            "s" => return Some(Numeric::Time(value)),
            "ms" => return Some(Numeric::Time(value / 1000.0)),
            _ => return None,
        };
        Some(Numeric::Length(LengthPct::px(px)))
    }

    /// Evaluates one token: a number, dimension, percentage or math function.
    pub fn numeric(&self, token: &Token) -> Option<Numeric> {
        match token {
            Token::Number(value) => Some(Numeric::Number(*value)),
            Token::Percentage(value) => Some(Numeric::Length(LengthPct {
                px: 0.0,
                pct: *value,
            })),
            Token::Dimension(value, unit) => self.dimension(*value, unit),
            Token::Function(name, arguments) => self.math(name, arguments),
            Token::Ident(name) if name == "infinity" => Some(Numeric::Number(f32::INFINITY)),
            Token::Ident(name) if name == "pi" => Some(Numeric::Number(std::f32::consts::PI)),
            _ => None,
        }
    }

    fn math(&self, name: &str, arguments: &[Token]) -> Option<Numeric> {
        match name {
            "calc" | "" | "-webkit-calc" => self.sum(arguments),
            // Environment variables are all zero here; a fallback, when given, wins.
            "env" => match arguments.iter().position(|token| *token == Token::Comma) {
                Some(comma) => self.sum(&arguments[comma + 1..]),
                None => Some(Numeric::Length(LengthPct::ZERO)),
            },
            "min" | "max" | "clamp" => {
                let values: Vec<Numeric> = split_commas(arguments)
                    .into_iter()
                    .map(|part| self.sum(part))
                    .collect::<Option<_>>()?;
                let scalar = |value: &Numeric| match value {
                    Numeric::Number(n) | Numeric::Angle(n) | Numeric::Time(n) => Some(*n),
                    Numeric::Length(length) if !length.has_percent() => Some(length.px),
                    Numeric::Length(_) => None,
                };
                let first = *values.first()?;
                let rebuild = |n: f32| match first {
                    Numeric::Number(_) => Numeric::Number(n),
                    Numeric::Angle(_) => Numeric::Angle(n),
                    Numeric::Time(_) => Numeric::Time(n),
                    Numeric::Length(_) => Numeric::Length(LengthPct::px(n)),
                };
                let scalars: Option<Vec<f32>> = values.iter().map(scalar).collect();
                let Some(scalars) = scalars else {
                    // Percentages cannot be compared before layout; the first argument stands in.
                    return Some(if name == "clamp" {
                        *values.get(1)?
                    } else {
                        first
                    });
                };
                Some(rebuild(match name {
                    "min" => scalars.iter().copied().fold(f32::INFINITY, f32::min),
                    "max" => scalars.iter().copied().fold(f32::NEG_INFINITY, f32::max),
                    _ => {
                        let [low, value, high] = scalars[..] else {
                            return None;
                        };
                        value.min(high).max(low)
                    }
                }))
            }
            _ => None,
        }
    }

    fn sum(&self, tokens: &[Token]) -> Option<Numeric> {
        let mut terms: Vec<(f32, &[Token])> = Vec::new();
        let (mut start, mut sign) = (0, 1.0);
        for (index, token) in tokens.iter().enumerate() {
            if let Token::Delim(operator @ ('+' | '-')) = token
                && index > start
            {
                terms.push((sign, &tokens[start..index]));
                sign = if *operator == '+' { 1.0 } else { -1.0 };
                start = index + 1;
            }
        }
        terms.push((sign, tokens.get(start..)?));
        let mut total: Option<Numeric> = None;
        for (sign, term) in terms {
            let value = self.product(term)?;
            total = Some(match (total, value) {
                (None, Numeric::Number(n)) => Numeric::Number(sign * n),
                (None, Numeric::Angle(n)) => Numeric::Angle(sign * n),
                (None, Numeric::Time(n)) => Numeric::Time(sign * n),
                (None, Numeric::Length(l)) => Numeric::Length(LengthPct {
                    px: sign * l.px,
                    pct: sign * l.pct,
                }),
                (Some(Numeric::Number(a)), Numeric::Number(b)) => Numeric::Number(a + sign * b),
                (Some(Numeric::Angle(a)), Numeric::Angle(b)) => Numeric::Angle(a + sign * b),
                (Some(Numeric::Time(a)), Numeric::Time(b)) => Numeric::Time(a + sign * b),
                (Some(Numeric::Length(a)), Numeric::Length(b)) => Numeric::Length(LengthPct {
                    px: a.px + sign * b.px,
                    pct: a.pct + sign * b.pct,
                }),
                // A registered `<length>` property with initial value `0` substitutes as a bare zero.
                (Some(Numeric::Length(a)), Numeric::Number(0.0)) => Numeric::Length(a),
                (Some(Numeric::Number(0.0)), Numeric::Length(b)) => Numeric::Length(LengthPct {
                    px: sign * b.px,
                    pct: sign * b.pct,
                }),
                _ => return None,
            });
        }
        total
    }

    fn product(&self, tokens: &[Token]) -> Option<Numeric> {
        let mut result: Option<Numeric> = None;
        let mut divide = false;
        for token in tokens {
            match token {
                Token::Delim('*') => divide = false,
                Token::Slash => divide = true,
                _ => {
                    let value = self.numeric(token)?;
                    result = Some(match result {
                        None => value,
                        Some(current) if divide => {
                            let Numeric::Number(divisor) = value else {
                                return None;
                            };
                            if divisor == 0.0 {
                                return None;
                            }
                            scale(current, 1.0 / divisor)
                        }
                        Some(Numeric::Number(factor)) => scale(value, factor),
                        Some(current) => {
                            let Numeric::Number(factor) = value else {
                                return None;
                            };
                            scale(current, factor)
                        }
                    });
                    divide = false;
                }
            }
        }
        result
    }

    /// A length with an optional percentage part. A bare zero counts as a length.
    pub fn length_pct(&self, token: &Token) -> Option<LengthPct> {
        match self.numeric(token)? {
            Numeric::Length(length) => Some(length),
            Numeric::Number(0.0) => Some(LengthPct::ZERO),
            _ => None,
        }
    }

    /// A length in pixels, with no percentage part.
    pub fn length(&self, token: &Token) -> Option<f32> {
        self.length_pct(token)
            .filter(|length| !length.has_percent())
            .map(|length| length.px)
    }

    /// A plain number.
    pub fn number(&self, token: &Token) -> Option<f32> {
        match self.numeric(token)? {
            Numeric::Number(n) => Some(n),
            _ => None,
        }
    }

    /// An angle in degrees. A bare zero counts as an angle.
    pub fn angle(&self, token: &Token) -> Option<f32> {
        match self.numeric(token)? {
            Numeric::Angle(degrees) => Some(degrees),
            Numeric::Number(0.0) => Some(0.0),
            _ => None,
        }
    }

    /// A number or percentage as a fraction, so `50%` is 0.5.
    pub fn fraction(&self, token: &Token) -> Option<f32> {
        match self.numeric(token)? {
            Numeric::Number(n) => Some(n),
            Numeric::Length(length) if length.px == 0.0 => Some(length.pct / 100.0),
            _ => None,
        }
    }
}

fn scale(value: Numeric, factor: f32) -> Numeric {
    match value {
        Numeric::Number(n) => Numeric::Number(n * factor),
        Numeric::Angle(n) => Numeric::Angle(n * factor),
        Numeric::Time(n) => Numeric::Time(n * factor),
        Numeric::Length(l) => Numeric::Length(LengthPct {
            px: if l.px == 0.0 { 0.0 } else { l.px * factor },
            pct: if l.pct == 0.0 { 0.0 } else { l.pct * factor },
        }),
    }
}

/// An sRGB colour with straight alpha, each channel from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    /// Red.
    pub r: f32,
    /// Green.
    pub g: f32,
    /// Blue.
    pub b: f32,
    /// Alpha.
    pub a: f32,
}

impl Rgba {
    /// Fully transparent black.
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    /// Opaque black.
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    /// Opaque white.
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);

    /// A colour from its channels.
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// A colour from 8-bit channels.
    pub fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self::new(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            f32::from(a) / 255.0,
        )
    }

    /// Whether painting this colour changes nothing.
    pub fn is_transparent(self) -> bool {
        self.a <= 0.0
    }

    /// The same colour with its alpha multiplied.
    pub fn with_opacity(self, opacity: f32) -> Self {
        Self {
            a: self.a * opacity,
            ..self
        }
    }

    /// The channels as 8-bit values.
    pub fn to_u8(self) -> [u8; 4] {
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        [
            channel(self.r),
            channel(self.g),
            channel(self.b),
            channel(self.a),
        ]
    }
}

/// A colour as specified, which may still refer to the element's `color`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CssColor {
    /// A resolved colour.
    Rgba(Rgba),
    /// `currentcolor`, with an alpha multiplier from `color-mix()` with transparent.
    Current(f32),
}

impl CssColor {
    /// The colour to paint with, given the element's `color`.
    pub fn resolve(self, current: Rgba) -> Rgba {
        match self {
            CssColor::Rgba(color) => color,
            CssColor::Current(opacity) => current.with_opacity(opacity),
        }
    }
}

/// Parses a colour value.
pub fn parse_color(token: &Token, units: &Units) -> Option<CssColor> {
    Some(CssColor::Rgba(match token {
        Token::Hash(hex) => parse_hex(hex)?,
        Token::Ident(name) => match name.as_str() {
            "transparent" => Rgba::TRANSPARENT,
            "currentcolor" => return Some(CssColor::Current(1.0)),
            _ => {
                let index = NAMED_COLORS
                    .binary_search_by(|(candidate, _)| candidate.cmp(&name.as_str()))
                    .ok()?;
                let [_, r, g, b] = NAMED_COLORS[index].1.to_be_bytes();
                Rgba::from_u8(r, g, b, 255)
            }
        },
        Token::Function(name, arguments) => return color_function(name, arguments, units),
        _ => return None,
    }))
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    let pair = |index: usize| digits[index] * 16 + digits[index + 1];
    match digits.len() {
        3 | 4 => Some(Rgba::from_u8(
            digits[0] * 17,
            digits[1] * 17,
            digits[2] * 17,
            digits.get(3).map_or(255, |a| a * 17),
        )),
        6 => Some(Rgba::from_u8(pair(0), pair(2), pair(4), 255)),
        8 => Some(Rgba::from_u8(pair(0), pair(2), pair(4), pair(6))),
        _ => None,
    }
}

fn color_function(name: &str, arguments: &[Token], units: &Units) -> Option<CssColor> {
    if name == "color-mix" {
        return color_mix(arguments, units);
    }
    // Both `rgb(1, 2, 3, .5)` and `rgb(1 2 3 / .5)` reduce to channels and an alpha.
    let parts: Vec<&Token> = arguments
        .iter()
        .filter(|token| !matches!(token, Token::Comma | Token::Slash))
        .collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let none_or = |token: &Token, parse: &dyn Fn(&Token) -> Option<f32>| {
        if token.is_ident("none") {
            Some(0.0)
        } else {
            parse(token)
        }
    };
    let alpha = match parts.get(3) {
        Some(token) => none_or(token, &|t| units.fraction(t))?.clamp(0.0, 1.0),
        None => 1.0,
    };
    // Chrome keeps the alpha of legacy colour syntaxes in eight bits.
    let legacy_alpha = (alpha * 255.0).round() / 255.0;
    let number_or_percent = |token: &Token, full: f32| match units.numeric(token)? {
        Numeric::Number(n) => Some(n),
        Numeric::Length(l) if l.px == 0.0 => Some(l.pct / 100.0 * full),
        _ => None,
    };
    let rgba = match name {
        "rgb" | "rgba" => {
            let channel = |token: &Token| {
                none_or(token, &|t| number_or_percent(t, 255.0))
                    .map(|value| (value.round().clamp(0.0, 255.0)) / 255.0)
            };
            Rgba::new(
                channel(parts[0])?,
                channel(parts[1])?,
                channel(parts[2])?,
                legacy_alpha,
            )
        }
        "hsl" | "hsla" => {
            let hue = none_or(parts[0], &|t| units.angle(t).or_else(|| units.number(t)))?;
            let saturation = none_or(parts[1], &|t| number_or_percent(t, 100.0))? / 100.0;
            let lightness = none_or(parts[2], &|t| number_or_percent(t, 100.0))? / 100.0;
            let (r, g, b) = hsl_to_rgb(hue, saturation.clamp(0.0, 1.0), lightness.clamp(0.0, 1.0));
            Rgba::new(r, g, b, legacy_alpha)
        }
        "oklab" => {
            let l = none_or(parts[0], &|t| number_or_percent(t, 1.0))?;
            let a = none_or(parts[1], &|t| number_or_percent(t, 0.4))?;
            let b = none_or(parts[2], &|t| number_or_percent(t, 0.4))?;
            oklab_to_rgba([l.clamp(0.0, 1.0), a, b], alpha)
        }
        "oklch" => {
            let l = none_or(parts[0], &|t| number_or_percent(t, 1.0))?;
            let c = none_or(parts[1], &|t| number_or_percent(t, 0.4))?.max(0.0);
            let h = none_or(parts[2], &|t| units.angle(t).or_else(|| units.number(t)))?;
            let (sin, cos) = h.to_radians().sin_cos();
            oklab_to_rgba([l.clamp(0.0, 1.0), c * cos, c * sin], alpha)
        }
        _ => return None,
    };
    Some(CssColor::Rgba(rgba))
}

/// `color-mix(in <space>, <color> <p>?, <color> <p>?)` for the sRGB and Oklab spaces.
fn color_mix(arguments: &[Token], units: &Units) -> Option<CssColor> {
    let parts = split_commas(arguments);
    let [space, first, second] = parts[..] else {
        return None;
    };
    let space = space.get(1)?.ident()?;
    let side = |tokens: &[Token]| -> Option<(CssColor, Option<f32>)> {
        let mut color = None;
        let mut percent = None;
        for token in tokens {
            if let Token::Percentage(value) = token {
                percent = Some(*value / 100.0);
            } else {
                color = Some(parse_color(token, units)?);
            }
        }
        Some((color?, percent))
    };
    let ((color_a, percent_a), (color_b, percent_b)) = (side(first)?, side(second)?);
    let (weight_a, weight_b) = match (percent_a, percent_b) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, 1.0 - a),
        (None, Some(b)) => (1.0 - b, b),
        (None, None) => (0.5, 0.5),
    };
    let total = weight_a + weight_b;
    if total <= 0.0 {
        return None;
    }
    let alpha_scale = total.min(1.0);
    let (weight_a, weight_b) = (weight_a / total, weight_b / total);

    // Mixing with a fully transparent colour only scales alpha, whatever the space.
    let transparent = |color: &CssColor| matches!(color, CssColor::Rgba(c) if c.a == 0.0);
    match (color_a, color_b) {
        (CssColor::Current(opacity), other) if transparent(&other) => {
            return Some(CssColor::Current(opacity * weight_a * alpha_scale));
        }
        (other, CssColor::Current(opacity)) if transparent(&other) => {
            return Some(CssColor::Current(opacity * weight_b * alpha_scale));
        }
        _ => {}
    }
    let (CssColor::Rgba(a), CssColor::Rgba(b)) = (color_a, color_b) else {
        return None;
    };
    if b.a == 0.0 {
        return Some(CssColor::Rgba(a.with_opacity(weight_a * alpha_scale)));
    }
    if a.a == 0.0 {
        return Some(CssColor::Rgba(b.with_opacity(weight_b * alpha_scale)));
    }
    let alpha = a.a * weight_a + b.a * weight_b;
    let mix = |x: f32, y: f32| (x * a.a * weight_a + y * b.a * weight_b) / alpha.max(1e-6);
    let mixed = match space {
        "oklab" | "oklch" | "lab" | "lch" => {
            let (la, lb) = (rgba_to_oklab(a), rgba_to_oklab(b));
            oklab_to_rgba(
                [mix(la[0], lb[0]), mix(la[1], lb[1]), mix(la[2], lb[2])],
                alpha * alpha_scale,
            )
        }
        _ => Rgba::new(
            mix(a.r, b.r),
            mix(a.g, b.g),
            mix(a.b, b.b),
            alpha * alpha_scale,
        ),
    };
    Some(CssColor::Rgba(mixed))
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> (f32, f32, f32) {
    let hue = hue.rem_euclid(360.0) / 30.0;
    let amplitude = saturation * lightness.min(1.0 - lightness);
    let channel = |offset: f32| {
        let k = (offset + hue) % 12.0;
        let value = lightness - amplitude * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        ((value * 255.0).round() / 255.0).clamp(0.0, 1.0)
    };
    (channel(0.0), channel(8.0), channel(4.0))
}

fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn oklab_to_rgba(lab: [f32; 3], alpha: f32) -> Rgba {
    let [l, a, b] = lab.map(f64::from);
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3;
    let g = -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701 * s3;
    let channel = |value: f64| linear_to_srgb(value.clamp(0.0, 1.0) as f32).clamp(0.0, 1.0);
    Rgba::new(channel(r), channel(g), channel(b), alpha)
}

fn rgba_to_oklab(color: Rgba) -> [f32; 3] {
    let r = f64::from(srgb_to_linear(color.r));
    let g = f64::from(srgb_to_linear(color.g));
    let b = f64::from(srgb_to_linear(color.b));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        (0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s) as f32,
        (1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s) as f32,
        (0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s) as f32,
    ]
}

/// The CSS named colours, sorted for binary search.
const NAMED_COLORS: &[(&str, u32)] = &[
    ("aliceblue", 0xF0F8FF),
    ("antiquewhite", 0xFAEBD7),
    ("aqua", 0x00FFFF),
    ("aquamarine", 0x7FFFD4),
    ("azure", 0xF0FFFF),
    ("beige", 0xF5F5DC),
    ("bisque", 0xFFE4C4),
    ("black", 0x000000),
    ("blanchedalmond", 0xFFEBCD),
    ("blue", 0x0000FF),
    ("blueviolet", 0x8A2BE2),
    ("brown", 0xA52A2A),
    ("burlywood", 0xDEB887),
    ("cadetblue", 0x5F9EA0),
    ("chartreuse", 0x7FFF00),
    ("chocolate", 0xD2691E),
    ("coral", 0xFF7F50),
    ("cornflowerblue", 0x6495ED),
    ("cornsilk", 0xFFF8DC),
    ("crimson", 0xDC143C),
    ("cyan", 0x00FFFF),
    ("darkblue", 0x00008B),
    ("darkcyan", 0x008B8B),
    ("darkgoldenrod", 0xB8860B),
    ("darkgray", 0xA9A9A9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xA9A9A9),
    ("darkkhaki", 0xBDB76B),
    ("darkmagenta", 0x8B008B),
    ("darkolivegreen", 0x556B2F),
    ("darkorange", 0xFF8C00),
    ("darkorchid", 0x9932CC),
    ("darkred", 0x8B0000),
    ("darksalmon", 0xE9967A),
    ("darkseagreen", 0x8FBC8F),
    ("darkslateblue", 0x483D8B),
    ("darkslategray", 0x2F4F4F),
    ("darkslategrey", 0x2F4F4F),
    ("darkturquoise", 0x00CED1),
    ("darkviolet", 0x9400D3),
    ("deeppink", 0xFF1493),
    ("deepskyblue", 0x00BFFF),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1E90FF),
    ("firebrick", 0xB22222),
    ("floralwhite", 0xFFFAF0),
    ("forestgreen", 0x228B22),
    ("fuchsia", 0xFF00FF),
    ("gainsboro", 0xDCDCDC),
    ("ghostwhite", 0xF8F8FF),
    ("gold", 0xFFD700),
    ("goldenrod", 0xDAA520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xADFF2F),
    ("grey", 0x808080),
    ("honeydew", 0xF0FFF0),
    ("hotpink", 0xFF69B4),
    ("indianred", 0xCD5C5C),
    ("indigo", 0x4B0082),
    ("ivory", 0xFFFFF0),
    ("khaki", 0xF0E68C),
    ("lavender", 0xE6E6FA),
    ("lavenderblush", 0xFFF0F5),
    ("lawngreen", 0x7CFC00),
    ("lemonchiffon", 0xFFFACD),
    ("lightblue", 0xADD8E6),
    ("lightcoral", 0xF08080),
    ("lightcyan", 0xE0FFFF),
    ("lightgoldenrodyellow", 0xFAFAD2),
    ("lightgray", 0xD3D3D3),
    ("lightgreen", 0x90EE90),
    ("lightgrey", 0xD3D3D3),
    ("lightpink", 0xFFB6C1),
    ("lightsalmon", 0xFFA07A),
    ("lightseagreen", 0x20B2AA),
    ("lightskyblue", 0x87CEFA),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xB0C4DE),
    ("lightyellow", 0xFFFFE0),
    ("lime", 0x00FF00),
    ("limegreen", 0x32CD32),
    ("linen", 0xFAF0E6),
    ("magenta", 0xFF00FF),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66CDAA),
    ("mediumblue", 0x0000CD),
    ("mediumorchid", 0xBA55D3),
    ("mediumpurple", 0x9370DB),
    ("mediumseagreen", 0x3CB371),
    ("mediumslateblue", 0x7B68EE),
    ("mediumspringgreen", 0x00FA9A),
    ("mediumturquoise", 0x48D1CC),
    ("mediumvioletred", 0xC71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xF5FFFA),
    ("mistyrose", 0xFFE4E1),
    ("moccasin", 0xFFE4B5),
    ("navajowhite", 0xFFDEAD),
    ("navy", 0x000080),
    ("oldlace", 0xFDF5E6),
    ("olive", 0x808000),
    ("olivedrab", 0x6B8E23),
    ("orange", 0xFFA500),
    ("orangered", 0xFF4500),
    ("orchid", 0xDA70D6),
    ("palegoldenrod", 0xEEE8AA),
    ("palegreen", 0x98FB98),
    ("paleturquoise", 0xAFEEEE),
    ("palevioletred", 0xDB7093),
    ("papayawhip", 0xFFEFD5),
    ("peachpuff", 0xFFDAB9),
    ("peru", 0xCD853F),
    ("pink", 0xFFC0CB),
    ("plum", 0xDDA0DD),
    ("powderblue", 0xB0E0E6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xFF0000),
    ("rosybrown", 0xBC8F8F),
    ("royalblue", 0x4169E1),
    ("saddlebrown", 0x8B4513),
    ("salmon", 0xFA8072),
    ("sandybrown", 0xF4A460),
    ("seagreen", 0x2E8B57),
    ("seashell", 0xFFF5EE),
    ("sienna", 0xA0522D),
    ("silver", 0xC0C0C0),
    ("skyblue", 0x87CEEB),
    ("slateblue", 0x6A5ACD),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xFFFAFA),
    ("springgreen", 0x00FF7F),
    ("steelblue", 0x4682B4),
    ("tan", 0xD2B48C),
    ("teal", 0x008080),
    ("thistle", 0xD8BFD8),
    ("tomato", 0xFF6347),
    ("turquoise", 0x40E0D0),
    ("violet", 0xEE82EE),
    ("wheat", 0xF5DEB3),
    ("white", 0xFFFFFF),
    ("whitesmoke", 0xF5F5F5),
    ("yellow", 0xFFFF00),
    ("yellowgreen", 0x9ACD32),
];

#[cfg(test)]
mod tests {
    use super::*;

    const UNITS: Units = Units {
        em: 20.0,
        rem: 16.0,
        vw: 1000.0,
        vh: 500.0,
        ch: 10.0,
        lh: 24.0,
    };

    fn first(text: &str) -> Token {
        tokenize(text).remove(0)
    }

    #[test]
    fn values_tokenize() {
        assert_eq!(
            tokenize("1px -2.5em 50% rgb(1, 2,3) / #fff \"a b\" Bold"),
            vec![
                Token::Dimension(1.0, "px".into()),
                Token::Dimension(-2.5, "em".into()),
                Token::Percentage(50.0),
                Token::Function(
                    "rgb".into(),
                    vec![
                        Token::Number(1.0),
                        Token::Comma,
                        Token::Number(2.0),
                        Token::Comma,
                        Token::Number(3.0)
                    ]
                ),
                Token::Slash,
                Token::Hash("fff".into()),
                Token::Str("a b".into()),
                Token::Ident("bold".into()),
            ]
        );
        assert_eq!(
            first("3.35544e+07px"),
            Token::Dimension(3.35544e7, "px".into())
        );
    }

    #[test]
    fn math_functions_evaluate() {
        let length = |text: &str| UNITS.length_pct(&first(text));
        assert_eq!(length("calc(1em + 4px)"), Some(LengthPct::px(24.0)));
        assert_eq!(
            length("calc(100% - 2rem)"),
            Some(LengthPct {
                px: -32.0,
                pct: 100.0
            })
        );
        assert_eq!(length("calc(-64px + 100vh)"), Some(LengthPct::px(436.0)));
        assert_eq!(length("calc(var(--x) * 2)"), None);
        assert_eq!(length("calc(4px * 2.5)"), Some(LengthPct::px(10.0)));
        assert_eq!(
            length("calc(1 / 4 * 100%)"),
            Some(LengthPct { px: 0.0, pct: 25.0 })
        );
        assert_eq!(length("min(10px, 2em)"), Some(LengthPct::px(10.0)));
        assert_eq!(length("clamp(1px, 5vw, 30px)"), Some(LengthPct::px(30.0)));
        assert_eq!(
            length("calc(infinity * 1px)"),
            Some(LengthPct::px(f32::INFINITY))
        );
        assert_eq!(length("0"), Some(LengthPct::ZERO));
        assert_eq!(length("5"), None);
    }

    #[test]
    fn colours_parse() {
        let color = |text: &str| match parse_color(&first(text), &UNITS) {
            Some(CssColor::Rgba(color)) => Some(color.to_u8()),
            _ => None,
        };
        assert_eq!(color("#0b0b0d"), Some([11, 11, 13, 255]));
        assert_eq!(color("#0008"), Some([0, 0, 0, 136]));
        assert_eq!(color("rgb(232 168 48 / .5)"), Some([232, 168, 48, 128]));
        assert_eq!(color("rgba(1, 2, 3, 50%)"), Some([1, 2, 3, 128]));
        assert_eq!(color("hsl(120, 100%, 25%)"), Some([0, 128, 0, 255]));
        assert_eq!(color("rebeccapurple"), Some([102, 51, 153, 255]));
        assert_eq!(color("oklch(1 0 0)"), Some([255, 255, 255, 255]));
        assert_eq!(
            color("oklab(0.773384 0.030342 0.143783)"),
            Some([232, 168, 48, 255])
        );
        assert_eq!(
            color("color-mix(in oklab, #e8a830 35%, transparent)"),
            Some([232, 168, 48, 89])
        );
        assert_eq!(
            parse_color(
                &first("color-mix(in oklab, currentcolor 50%, transparent)"),
                &UNITS
            ),
            Some(CssColor::Current(0.5))
        );
        assert_eq!(color("nonsense"), None);
    }

    #[test]
    fn escapes_stand_for_the_characters_they_name() {
        let strings = |css: &str| -> Vec<String> {
            tokenize(css)
                .into_iter()
                .filter_map(|token| match token {
                    Token::Str(text) | Token::Ident(text) => Some(text),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            strings(r#""\e30c" "\e06c x" "a\"b" "\0" "\110000" "\41 B""#),
            [
                "\u{e30c}",
                "\u{e06c}x",
                "a\"b",
                "\u{fffd}",
                "\u{fffd}",
                "AB"
            ]
        );
        assert_eq!(strings(r"\31 0px foo\.bar"), ["10px", "foo.bar"]);
    }
}
