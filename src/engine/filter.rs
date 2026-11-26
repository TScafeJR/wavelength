//! `filter` and `backdrop-filter`: what is done to the pixels of a group once it is painted.

use super::raster::{Canvas, Premul};
use super::style::Cx;
use crate::values::{CssColor, Rgba, Token, parse_color};

/// One step of a filter.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterOp {
    /// Mixes the parts of each colour: four rows of four factors and a constant.
    Matrix([f32; 20]),
    /// Blurs, with a standard deviation in pixels.
    Blur(f32),
    /// Puts a shadow behind: its offsets, its standard deviation and its colour.
    Shadow(f32, f32, f32, CssColor),
}

/// Reads the value of a `filter` property.
pub fn parse(tokens: &[Token], cx: &Cx<'_>) -> Option<Vec<FilterOp>> {
    if let [token] = tokens
        && token.is_ident("none")
    {
        return Some(Vec::new());
    }
    tokens.iter().map(|token| step(token, cx)).collect()
}

fn step(token: &Token, cx: &Cx<'_>) -> Option<FilterOp> {
    let Token::Function(name, arguments) = token else {
        return None;
    };
    let first = arguments.first();
    let amount = match first {
        Some(token) => cx.units.fraction(token)?.max(0.0),
        None => 1.0,
    };
    let part = amount.min(1.0);
    let rows = |rows: [[f32; 3]; 3]| {
        let mut m = [0.0; 20];
        for (row, values) in rows.into_iter().enumerate() {
            m[row * 5..row * 5 + 3].copy_from_slice(&values);
        }
        m[18] = 1.0;
        FilterOp::Matrix(m)
    };
    let scaled = |factor: f32, constant: f32| {
        let mut m = [0.0; 20];
        for row in 0..3 {
            m[row * 6] = factor;
            m[row * 5 + 4] = constant;
        }
        m[18] = 1.0;
        FilterOp::Matrix(m)
    };
    let saturated = |s: f32| {
        rows([
            [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
        ])
    };
    Some(match name.as_str() {
        "brightness" => scaled(amount, 0.0),
        "contrast" => scaled(amount, 0.5 - 0.5 * amount),
        "invert" => scaled(1.0 - 2.0 * part, part),
        "saturate" => saturated(amount),
        "grayscale" => {
            let s = 1.0 - part;
            rows([
                [
                    0.2126 + 0.7874 * s,
                    0.7152 - 0.7152 * s,
                    0.0722 - 0.0722 * s,
                ],
                [
                    0.2126 - 0.2126 * s,
                    0.7152 + 0.2848 * s,
                    0.0722 - 0.0722 * s,
                ],
                [
                    0.2126 - 0.2126 * s,
                    0.7152 - 0.7152 * s,
                    0.0722 + 0.9278 * s,
                ],
            ])
        }
        "sepia" => {
            let s = 1.0 - part;
            rows([
                [0.393 + 0.607 * s, 0.769 - 0.769 * s, 0.189 - 0.189 * s],
                [0.349 - 0.349 * s, 0.686 + 0.314 * s, 0.168 - 0.168 * s],
                [0.272 - 0.272 * s, 0.534 - 0.534 * s, 0.131 + 0.869 * s],
            ])
        }
        "hue-rotate" => {
            let angle = match first {
                Some(token) => cx.units.angle(token)?,
                None => 0.0,
            };
            let (s, c) = angle.sin_cos();
            rows([
                [
                    0.213 + c * 0.787 - s * 0.213,
                    0.715 - c * 0.715 - s * 0.715,
                    0.072 - c * 0.072 + s * 0.928,
                ],
                [
                    0.213 - c * 0.213 + s * 0.143,
                    0.715 + c * 0.285 + s * 0.140,
                    0.072 - c * 0.072 - s * 0.283,
                ],
                [
                    0.213 - c * 0.213 - s * 0.787,
                    0.715 - c * 0.715 + s * 0.715,
                    0.072 + c * 0.928 + s * 0.072,
                ],
            ])
        }
        "opacity" => {
            let mut m = [0.0; 20];
            (m[0], m[6], m[12], m[18]) = (1.0, 1.0, 1.0, part);
            FilterOp::Matrix(m)
        }
        "blur" => FilterOp::Blur(match first {
            Some(token) => cx.units.length(token).filter(|blur| *blur >= 0.0)?,
            None => 0.0,
        }),
        "drop-shadow" => {
            let mut lengths = Vec::new();
            let mut color = CssColor::Current(1.0);
            for token in arguments {
                match cx.units.length(token) {
                    Some(length) => lengths.push(length),
                    None => color = parse_color(token, &cx.units)?,
                }
            }
            let blur = lengths.get(2).copied().unwrap_or(0.0).max(0.0);
            FilterOp::Shadow(*lengths.first()?, *lengths.get(1)?, blur, color)
        }
        _ => return None,
    })
}

/// How far around what is painted the steps reach.
pub fn reach(steps: &[FilterOp], scale: f32) -> i32 {
    let one = |step: &FilterOp| match step {
        FilterOp::Matrix(_) => 0.0,
        FilterOp::Blur(sigma) => sigma * 3.0,
        FilterOp::Shadow(x, y, sigma, _) => x.abs().max(y.abs()) + sigma * 3.0,
    };
    let reach: f32 = steps.iter().map(one).sum();
    (reach * scale).ceil().clamp(0.0, 4096.0) as i32
}

/// The pixels in part of a canvas, changed by the steps of a filter.
pub fn apply(
    canvas: &Canvas,
    rect: (i32, i32, i32, i32),
    steps: &[FilterOp],
    scale: f32,
    current: Rgba,
) -> Vec<Premul> {
    let (width, height) = ((rect.2 - rect.0) as usize, (rect.3 - rect.1) as usize);
    let mut pixels = Vec::with_capacity(width * height);
    for y in rect.1..rect.3 {
        for x in rect.0..rect.2 {
            pixels.push(canvas.pixel(x as usize, y as usize));
        }
    }
    for step in steps {
        match step {
            FilterOp::Matrix(m) => pixels.iter_mut().for_each(|pixel| *pixel = mix(*pixel, m)),
            FilterOp::Blur(sigma) => blur(&mut pixels, width, height, sigma * scale),
            FilterOp::Shadow(x, y, sigma, color) => {
                let color = color.resolve(current);
                let offset = ((x * scale).round() as i64, (y * scale).round() as i64);
                let mut shadow = vec![
                    Premul {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0
                    };
                    pixels.len()
                ];
                for row in 0..height as i64 {
                    for column in 0..width as i64 {
                        let (from_x, from_y) = (column - offset.0, row - offset.1);
                        let inside = (0..width as i64).contains(&from_x)
                            && (0..height as i64).contains(&from_y);
                        if inside {
                            let a = pixels[from_y as usize * width + from_x as usize].a * color.a;
                            shadow[row as usize * width + column as usize] = Premul {
                                r: color.r * a,
                                g: color.g * a,
                                b: color.b * a,
                                a,
                            };
                        }
                    }
                }
                blur(&mut shadow, width, height, sigma * scale);
                for (pixel, below) in pixels.iter_mut().zip(shadow) {
                    let keep = 1.0 - pixel.a;
                    *pixel = Premul {
                        r: pixel.r + below.r * keep,
                        g: pixel.g + below.g * keep,
                        b: pixel.b + below.b * keep,
                        a: pixel.a + below.a * keep,
                    };
                }
            }
        }
    }
    pixels
}

fn mix(pixel: Premul, m: &[f32; 20]) -> Premul {
    if pixel.a <= 0.0 {
        return pixel;
    }
    let from = [
        pixel.r / pixel.a,
        pixel.g / pixel.a,
        pixel.b / pixel.a,
        pixel.a,
    ];
    let row = |index: usize| {
        let row = &m[index * 5..index * 5 + 5];
        let sum: f32 = row
            .iter()
            .zip(from)
            .map(|(factor, part)| factor * part)
            .sum();
        (sum + row[4]).clamp(0.0, 1.0)
    };
    let a = row(3);
    Premul {
        r: row(0) * a,
        g: row(1) * a,
        b: row(2) * a,
        a,
    }
}

/// Blurs with three boxes, which come close to a Gaussian.
fn blur(pixels: &mut Vec<Premul>, width: usize, height: usize, sigma: f32) {
    if sigma <= 0.0 || width == 0 || height == 0 {
        return;
    }
    let size = ((sigma * 1.879_971_2 + 0.5).floor() as usize).max(1);
    for pass in 0..3 {
        // With an even size the boxes lean one way and then the other.
        let before = match (size % 2, pass) {
            (1, _) => size / 2,
            (_, 0) => size / 2,
            (_, 1) => size / 2 - 1,
            _ => size / 2,
        };
        let length = if size.is_multiple_of(2) && pass == 2 {
            size + 1
        } else {
            size
        };
        let mut out = pixels.clone();
        for y in 0..height {
            run(pixels, &mut out, y * width, 1, width, before, length);
        }
        *pixels = out.clone();
        for x in 0..width {
            run(pixels, &mut out, x, width, height, before, length);
        }
        *pixels = out;
    }
}

/// Averages along a line of pixels.
fn run(
    from: &[Premul],
    to: &mut [Premul],
    start: usize,
    step: usize,
    count: usize,
    before: usize,
    length: usize,
) {
    let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let share = 1.0 / length as f32;
    let after = length - 1 - before.min(length - 1);
    for index in 0..after.min(count) {
        let pixel = from[start + index * step];
        (r, g, b, a) = (r + pixel.r, g + pixel.g, b + pixel.b, a + pixel.a);
    }
    for index in 0..count {
        if index + after < count {
            let pixel = from[start + (index + after) * step];
            (r, g, b, a) = (r + pixel.r, g + pixel.g, b + pixel.b, a + pixel.a);
        }
        to[start + index * step] = Premul {
            r: (r * share).max(0.0),
            g: (g * share).max(0.0),
            b: (b * share).max(0.0),
            a: (a * share).clamp(0.0, 1.0),
        };
        if index >= before {
            let pixel = from[start + (index - before) * step];
            (r, g, b, a) = (r - pixel.r, g - pixel.g, b - pixel.b, a - pixel.a);
        }
    }
}
