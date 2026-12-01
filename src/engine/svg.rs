//! Inline SVG: shapes and paths drawn from the DOM subtree of an `svg` element.

use super::layout::{BoxFragment, LRect};
use super::paint::Painter;
use super::raster::{FillRule, Path, Transform};
use super::style::{Display, Paint};
use crate::dom::NodeId;
use crate::values::Rgba;

fn numbers(text: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        if matches!(bytes[index], b'+' | b'-') {
            index += 1;
        }
        let mut seen_dot = false;
        let mut digits = 0;
        while index < bytes.len()
            && (bytes[index].is_ascii_digit() || (bytes[index] == b'.' && !seen_dot))
        {
            seen_dot |= bytes[index] == b'.';
            digits += usize::from(bytes[index].is_ascii_digit());
            index += 1;
        }
        if digits == 0 {
            index = start + 1;
            continue;
        }
        if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
            let mut exponent = index + 1;
            if exponent < bytes.len() && matches!(bytes[exponent], b'+' | b'-') {
                exponent += 1;
            }
            if exponent < bytes.len() && bytes[exponent].is_ascii_digit() {
                while exponent < bytes.len() && bytes[exponent].is_ascii_digit() {
                    exponent += 1;
                }
                index = exponent;
            }
        }
        if let Ok(value) = text[start..index].parse::<f32>() {
            out.push(value);
        }
    }
    out
}

/// Parses an SVG `transform` attribute.
fn parse_transform(text: &str) -> Transform {
    let mut result = Transform::IDENTITY;
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let values = numbers(&rest[open + 1..open + close]);
        let get = |index: usize, default: f32| values.get(index).copied().unwrap_or(default);
        let step = match name {
            "translate" => Transform::translate(get(0, 0.0), get(1, 0.0)),
            "scale" => Transform::scale(get(0, 1.0), get(1, get(0, 1.0))),
            "rotate" => {
                let (cx, cy) = (get(1, 0.0), get(2, 0.0));
                Transform::translate(cx, cy)
                    .then_inner(&Transform::rotate(get(0, 0.0)))
                    .then_inner(&Transform::translate(-cx, -cy))
            }
            "matrix" if values.len() == 6 => Transform {
                m: [
                    values[0], values[1], values[2], values[3], values[4], values[5],
                ],
            },
            "skewx" | "skewX" => Transform {
                m: [1.0, 0.0, get(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0],
            },
            "skewy" | "skewY" => Transform {
                m: [1.0, get(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            },
            _ => Transform::IDENTITY,
        };
        result = result.then_inner(&step);
        rest = &rest[open + close + 1..];
    }
    result
}

/// Adds an elliptical arc from the current point, as cubic curves.
#[allow(
    clippy::too_many_arguments,
    reason = "the arc command has this many parameters"
)]
fn arc(
    path: &mut Path,
    from: (f32, f32),
    rx: f32,
    ry: f32,
    rotation: f32,
    large: bool,
    sweep: bool,
    to: (f32, f32),
) {
    let (mut rx, mut ry) = (f64::from(rx.abs()), f64::from(ry.abs()));
    let (x1, y1, x2, y2) = (
        f64::from(from.0),
        f64::from(from.1),
        f64::from(to.0),
        f64::from(to.1),
    );
    if rx == 0.0 || ry == 0.0 || (x1 == x2 && y1 == y2) {
        path.line_to(to.0, to.1);
        return;
    }
    let (sin, cos) = f64::from(rotation).to_radians().sin_cos();
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (xp, yp) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = xp * xp / (rx * rx) + yp * yp / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let numerator = rx * rx * ry * ry - rx * rx * yp * yp - ry * ry * xp * xp;
    let denominator = rx * rx * yp * yp + ry * ry * xp * xp;
    let mut factor = (numerator.max(0.0) / denominator).sqrt();
    if large == sweep {
        factor = -factor;
    }
    let (cxp, cyp) = (factor * rx * yp / ry, -factor * ry * xp / rx);
    let (cx, cy) = (
        cos * cxp - sin * cyp + (x1 + x2) / 2.0,
        sin * cxp + cos * cyp + (y1 + y2) / 2.0,
    );
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let value = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        value
    };
    let start = angle(1.0, 0.0, (xp - cxp) / rx, (yp - cyp) / ry);
    let mut delta = angle(
        (xp - cxp) / rx,
        (yp - cyp) / ry,
        (-xp - cxp) / rx,
        (-yp - cyp) / ry,
    );
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    let pieces = (delta.abs() / std::f64::consts::FRAC_PI_2 - 1e-9)
        .ceil()
        .max(1.0) as usize;
    let step = delta / pieces as f64;
    let handle = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |theta: f64| {
        let (s, c) = theta.sin_cos();
        (
            cx + rx * c * cos - ry * s * sin,
            cy + rx * c * sin + ry * s * cos,
        )
    };
    let derivative = |theta: f64| {
        let (s, c) = theta.sin_cos();
        (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
    };
    for piece in 0..pieces {
        let (t0, t1) = (
            start + step * piece as f64,
            start + step * (piece + 1) as f64,
        );
        let (p0, p1) = (point(t0), point(t1));
        let (d0, d1) = (derivative(t0), derivative(t1));
        path.cubic_to(
            (p0.0 + handle * d0.0) as f32,
            (p0.1 + handle * d0.1) as f32,
            (p1.0 - handle * d1.0) as f32,
            (p1.1 - handle * d1.1) as f32,
            p1.0 as f32,
            p1.1 as f32,
        );
    }
}

/// Parses SVG path data.
pub fn parse_path(data: &str) -> Path {
    let mut path = Path::new();
    let mut current = (0.0f32, 0.0f32);
    let mut start = (0.0f32, 0.0f32);
    let mut last_control: Option<(f32, f32, char)> = None;
    let bytes = data.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let command = bytes[index] as char;
        if !command.is_ascii_alphabetic() {
            index += 1;
            continue;
        }
        let end = (index + 1..bytes.len())
            .find(|&next| bytes[next].is_ascii_alphabetic() && !matches!(bytes[next], b'e' | b'E'))
            .unwrap_or(bytes.len());
        let mut values = numbers(&data[index + 1..end]);
        index = end;
        let relative = command.is_ascii_lowercase();
        let upper = command.to_ascii_uppercase();
        if upper == 'A' {
            // Arc flags may be written without separators, as in `a1 1 0 011 2`.
            values = arc_numbers(&data[..end][data[..end].rfind(command).map_or(0, |at| at + 1)..]);
        }
        let per = match upper {
            'M' | 'L' | 'T' => 2,
            'H' | 'V' => 1,
            'C' => 6,
            'S' | 'Q' => 4,
            'A' => 7,
            _ => 0,
        };
        if upper == 'Z' {
            path.close();
            current = start;
            last_control = None;
            continue;
        }
        if per == 0 {
            continue;
        }
        for (chunk_index, chunk) in values.chunks_exact(per).enumerate() {
            let base = if relative { current } else { (0.0, 0.0) };
            match upper {
                'M' => {
                    current = (base.0 + chunk[0], base.1 + chunk[1]);
                    if chunk_index == 0 {
                        path.move_to(current.0, current.1);
                        start = current;
                    } else {
                        path.line_to(current.0, current.1);
                    }
                    last_control = None;
                }
                'L' => {
                    current = (base.0 + chunk[0], base.1 + chunk[1]);
                    path.line_to(current.0, current.1);
                    last_control = None;
                }
                'H' => {
                    current.0 = if relative {
                        current.0 + chunk[0]
                    } else {
                        chunk[0]
                    };
                    path.line_to(current.0, current.1);
                    last_control = None;
                }
                'V' => {
                    current.1 = if relative {
                        current.1 + chunk[0]
                    } else {
                        chunk[0]
                    };
                    path.line_to(current.0, current.1);
                    last_control = None;
                }
                'C' => {
                    let (c1, c2) = (
                        (base.0 + chunk[0], base.1 + chunk[1]),
                        (base.0 + chunk[2], base.1 + chunk[3]),
                    );
                    current = (base.0 + chunk[4], base.1 + chunk[5]);
                    path.cubic_to(c1.0, c1.1, c2.0, c2.1, current.0, current.1);
                    last_control = Some((c2.0, c2.1, 'C'));
                }
                'S' => {
                    let c1 = match last_control {
                        Some((x, y, 'C')) => (2.0 * current.0 - x, 2.0 * current.1 - y),
                        _ => current,
                    };
                    let c2 = (base.0 + chunk[0], base.1 + chunk[1]);
                    current = (base.0 + chunk[2], base.1 + chunk[3]);
                    path.cubic_to(c1.0, c1.1, c2.0, c2.1, current.0, current.1);
                    last_control = Some((c2.0, c2.1, 'C'));
                }
                'Q' => {
                    let control = (base.0 + chunk[0], base.1 + chunk[1]);
                    current = (base.0 + chunk[2], base.1 + chunk[3]);
                    path.quad_to(control.0, control.1, current.0, current.1);
                    last_control = Some((control.0, control.1, 'Q'));
                }
                'T' => {
                    let control = match last_control {
                        Some((x, y, 'Q')) => (2.0 * current.0 - x, 2.0 * current.1 - y),
                        _ => current,
                    };
                    current = (base.0 + chunk[0], base.1 + chunk[1]);
                    path.quad_to(control.0, control.1, current.0, current.1);
                    last_control = Some((control.0, control.1, 'Q'));
                }
                'A' => {
                    let to = (base.0 + chunk[5], base.1 + chunk[6]);
                    arc(
                        &mut path,
                        current,
                        chunk[0],
                        chunk[1],
                        chunk[2],
                        chunk[3] != 0.0,
                        chunk[4] != 0.0,
                        to,
                    );
                    current = to;
                    last_control = None;
                }
                _ => {}
            }
        }
    }
    path
}

/// Reads arc arguments, where the two flags are single digits that need no separator.
fn arc_numbers(text: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let position = out.len() % 7;
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            break;
        }
        if position == 3 || position == 4 {
            let flag = rest.as_bytes()[0];
            if flag != b'0' && flag != b'1' {
                break;
            }
            out.push(f32::from(flag - b'0'));
            rest = &rest[1..];
            continue;
        }
        // Take the longest prefix that parses as one number.
        let bytes = rest.as_bytes();
        let mut end = 0;
        let mut seen_dot = false;
        let mut seen_exponent = false;
        while end < bytes.len() {
            let c = bytes[end];
            let ok = c.is_ascii_digit()
                || (matches!(c, b'+' | b'-')
                    && (end == 0 || matches!(bytes[end - 1], b'e' | b'E')))
                || (c == b'.' && !seen_dot && !seen_exponent)
                || (matches!(c, b'e' | b'E') && !seen_exponent && end > 0);
            if !ok {
                break;
            }
            seen_dot |= c == b'.';
            seen_exponent |= matches!(c, b'e' | b'E');
            end += 1;
        }
        match rest[..end].parse::<f32>() {
            Ok(value) => out.push(value),
            Err(_) => break,
        }
        rest = &rest[end..];
    }
    out
}

/// Draws the content of an `svg` element into its box.
pub(crate) fn paint_svg(painter: &mut Painter<'_>, frag: &BoxFragment) {
    let scene = painter.scene();
    let Some(element) = scene.doc.element(frag.node) else {
        return;
    };
    let content = LRect {
        x: frag.rect.x + frag.border.left + frag.padding.left,
        y: frag.rect.y + frag.border.top + frag.padding.top,
        w: frag.rect.w - frag.border.horizontal() - frag.padding.horizontal(),
        h: frag.rect.h - frag.border.vertical() - frag.padding.vertical(),
    };
    // Chrome draws an SVG root into its pixel-snapped box.
    let (x0, y0, x1, y1) = (
        content.x.round(),
        content.y.round(),
        content.right().round(),
        content.bottom().round(),
    );
    let (width, height) = ((x1 - x0) as f32, (y1 - y0) as f32);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let mut viewport = Transform::translate(x0 as f32, y0 as f32);
    if let Some(view_box) = element.attribute("viewbox") {
        let values = numbers(view_box);
        if let [min_x, min_y, box_w, box_h] = values[..]
            && box_w > 0.0
            && box_h > 0.0
        {
            let none = element
                .attribute("preserveaspectratio")
                .is_some_and(|value| value.trim() == "none");
            let (sx, sy) = if none {
                (width / box_w, height / box_h)
            } else {
                let scale = (width / box_w).min(height / box_h);
                (scale, scale)
            };
            let (offset_x, offset_y) = ((width - box_w * sx) / 2.0, (height - box_h * sy) / 2.0);
            viewport = viewport
                .then_inner(&Transform::translate(offset_x, offset_y))
                .then_inner(&Transform::scale(sx, sy))
                .then_inner(&Transform::translate(-min_x, -min_y));
        }
    }
    let outer = painter.transform();
    let to_device = outer.then_inner(&viewport);
    let children = scene.doc.node(frag.node).children.clone();
    for child in children {
        paint_node(painter, child, &to_device, 1.0);
    }
    painter.set_transform(outer);
}

fn paint_node(painter: &mut Painter<'_>, node: NodeId, parent: &Transform, opacity: f32) {
    let scene = painter.scene();
    let Some(element) = scene.doc.element(node) else {
        return;
    };
    let style = &scene.tree.styles[node.index()];
    if style.display == Display::None {
        return;
    }
    let transform = match element.attribute("transform") {
        Some(text) => parent.then_inner(&parse_transform(text)),
        None => *parent,
    };
    let opacity = opacity * style.opacity;
    let number = |name: &str| {
        element
            .attribute(name)
            .and_then(|value| value.trim().trim_end_matches("px").parse::<f32>().ok())
            .unwrap_or(0.0)
    };
    let path = match element.name.as_str() {
        "g" | "svg" | "a" => {
            let children = scene.doc.node(node).children.clone();
            for child in children {
                paint_node(painter, child, &transform, opacity);
            }
            return;
        }
        "path" => parse_path(element.attribute("d").unwrap_or_default()),
        "circle" => Path::ellipse(number("cx"), number("cy"), number("r"), number("r")),
        "ellipse" => Path::ellipse(number("cx"), number("cy"), number("rx"), number("ry")),
        "rect" => {
            let (rx, ry) = (number("rx"), number("ry"));
            let (rx, ry) = match (rx > 0.0, ry > 0.0) {
                (true, false) => (rx, rx),
                (false, true) => (ry, ry),
                _ => (rx, ry),
            };
            let (width, height) = (number("width"), number("height"));
            let (rx, ry) = (rx.min(width / 2.0), ry.min(height / 2.0));
            Path::rounded_rect(number("x"), number("y"), width, height, [(rx, ry); 4])
        }
        "line" => {
            let mut path = Path::new();
            path.move_to(number("x1"), number("y1"));
            path.line_to(number("x2"), number("y2"));
            path
        }
        "polyline" | "polygon" => {
            let values = numbers(element.attribute("points").unwrap_or_default());
            let mut path = Path::new();
            for (index, pair) in values.chunks_exact(2).enumerate() {
                if index == 0 {
                    path.move_to(pair[0], pair[1]);
                } else {
                    path.line_to(pair[0], pair[1]);
                }
            }
            if element.name == "polygon" {
                path.close();
            }
            path
        }
        _ => return,
    };
    if !style.visible || path.segments.is_empty() {
        return;
    }
    // Circles, ellipses and rectangles that stay axis-aligned are drawn analytically, as Chrome's shaders do.
    let [a, b, c, d, e, f] = transform.m;
    let analytic = (b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0)
        .then(|| match element.name.as_str() {
            "circle" | "ellipse" => {
                let (rx, ry) = if element.name == "circle" {
                    (number("r"), number("r"))
                } else {
                    (number("rx"), number("ry"))
                };
                let (cx, cy) = (number("cx") * a + e, number("cy") * d + f);
                Some((
                    (cx - rx * a, cy - ry * d, cx + rx * a, cy + ry * d),
                    [(rx * a, ry * d); 4],
                ))
            }
            "rect" => {
                let (x, y, width, height) =
                    (number("x"), number("y"), number("width"), number("height"));
                let (rx, ry) = (number("rx"), number("ry"));
                let (rx, ry) = match (rx > 0.0, ry > 0.0) {
                    (true, false) => (rx, rx),
                    (false, true) => (ry, ry),
                    _ => (rx, ry),
                };
                let (rx, ry) = (rx.min(width / 2.0) * a, ry.min(height / 2.0) * d);
                Some((
                    (
                        x * a + e,
                        y * d + f,
                        (x + width) * a + e,
                        (y + height) * d + f,
                    ),
                    [(rx, ry); 4],
                ))
            }
            _ => None,
        })
        .flatten();
    let device = path.transformed(&transform);
    painter.set_transform(Transform::IDENTITY);
    if let Paint::Color(color) = style.fill {
        let color = color
            .resolve(style.color)
            .with_opacity(style.fill_opacity * opacity);
        let rule = if style.fill_even_odd {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        };
        if color.a > 0.0 {
            // An open contour is filled as if it were closed.
            match analytic {
                Some((rect, radii)) => painter.fill_device_rounded(rect, radii, color),
                None => painter.fill_path(&device, rule, color, true),
            }
        }
    }
    if let Paint::Color(color) = style.stroke {
        let color: Rgba = color
            .resolve(style.color)
            .with_opacity(style.stroke_opacity * opacity);
        let width = style.stroke_width * transform.mean_scale();
        if color.a > 0.0 && width > 0.0 {
            let outline = device.stroke(
                width,
                style.stroke_linecap,
                style.stroke_linejoin,
                style.stroke_miterlimit,
            );
            painter.fill_path(&outline, FillRule::NonZero, color, true);
        }
    }
}
