//! Replaced elements: SVG, images and form fields.

use std::collections::HashMap;
use std::rc::Rc;

use super::inline::segments;
use super::{BoxFragment, Content, Fragment, Layout, TextFragment};
use crate::dom::{Document, Element, NodeId};
use crate::engine::style::{ComputedStyle, LineHeight, TextAlign};
use crate::engine::text::ShapedText;
use crate::units::Lu;

/// The room the picture of a calendar or a clock takes in a field for a date or a time.
pub(crate) const DATE_ICON: f32 = 32.0;
/// What a file field's button says, with room around it.
pub(crate) const FILE_BUTTON: &str = "\u{2007}Choose File\u{2007}";

/// What a menu keeps free on the left and for its arrow.
const SELECT_LEFT: Lu = Lu(4 * 64);
const SELECT_ARROW: Lu = Lu(12 * 64);

/// A width that stands for "as wide as the container allows".
const FILL: Lu = Lu(64_000_000);

/// The size of the bitmap of a `canvas` element.
pub(crate) fn canvas_size(element: &Element) -> (u32, u32) {
    let number = |name: &str, default: u32| {
        let digits = element.attribute(name).unwrap_or_default().trim_start();
        let digits = digits.trim_start_matches('+');
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        digits[..end].parse().unwrap_or(default)
    };
    (number("width", 300), number("height", 150))
}

/// The options of a `select` element, with what is shown for them.
pub(crate) fn menu_options(doc: &Document, node: NodeId) -> Vec<(NodeId, String)> {
    let mut out = Vec::new();
    let mut waiting: Vec<NodeId> = doc.node(node).children.iter().rev().copied().collect();
    while let Some(id) = waiting.pop() {
        match doc.element(id).map(|element| element.name.as_str()) {
            Some("option") => {
                let label = doc.element(id).and_then(|e| e.attribute("label"));
                let text = match label.filter(|label| !label.is_empty()) {
                    Some(label) => label.to_owned(),
                    None => doc.text_content(id),
                };
                let words: Vec<&str> = text.split_whitespace().collect();
                out.push((id, words.join(" ")));
            }
            Some(_) => waiting.extend(doc.node(id).children.iter().rev()),
            None => {}
        }
    }
    out
}

/// Which option of a `select` element is chosen: the one picked, or else what its markup says.
pub(crate) fn chosen_option(
    doc: &Document,
    values: &HashMap<NodeId, String>,
    node: NodeId,
) -> Option<usize> {
    if let Some(index) = values.get(&node) {
        return index.parse().ok();
    }
    let options = menu_options(doc, node);
    let has = |id: NodeId, name: &str| {
        doc.element(id)
            .is_some_and(|element| element.attribute(name).is_some())
    };
    options
        .iter()
        .rposition(|(id, _)| has(*id, "selected"))
        .or_else(|| options.iter().position(|(id, _)| !has(*id, "disabled")))
}

/// Whether a checkbox or radio button is on.
pub(crate) fn is_checked(doc: &Document, values: &HashMap<NodeId, String>, node: NodeId) -> bool {
    match values.get(&node) {
        Some(state) => state == "1",
        None => doc
            .element(node)
            .is_some_and(|element| element.attribute("checked").is_some()),
    }
}

impl Layout<'_> {
    /// The natural width, height and width-to-height ratio of a replaced element.
    fn natural_size(&self, node: NodeId) -> (Option<f32>, Option<f32>, Option<f32>) {
        let Some(element) = self.doc.element(node) else {
            return (None, None, None);
        };
        let number = |name: &str| {
            element
                .attribute(name)
                .and_then(|value| value.trim().trim_end_matches("px").parse::<f32>().ok())
        };
        match element.name.as_str() {
            "svg" => {
                let (width, height) = (number("width"), number("height"));
                let view_box = element.attribute("viewbox").and_then(|value| {
                    let parts: Vec<f32> = value
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .filter_map(|part| part.parse().ok())
                        .collect();
                    (parts.len() == 4 && parts[3] > 0.0).then(|| parts[2] / parts[3])
                });
                let ratio = match (width, height) {
                    (Some(width), Some(height)) if height > 0.0 => Some(width / height),
                    _ => view_box,
                };
                (width, height, ratio)
            }
            "img" => match self.image_sizes.get(&node) {
                Some(&natural) => natural,
                // Until it arrives, its attributes say what shape it has.
                None => match (number("width"), number("height")) {
                    (Some(width), Some(height)) if height > 0.0 => {
                        (Some(width), Some(height), Some(width / height))
                    }
                    (width, height) => (width.or(Some(0.0)), height.or(Some(0.0)), None),
                },
            },
            "canvas" => {
                let (width, height) = canvas_size(element);
                let (width, height) = (width as f32, height as f32);
                (
                    Some(width),
                    Some(height),
                    (height > 0.0).then(|| width / height),
                )
            }
            "iframe" => (Some(300.0), Some(150.0), None),
            // Its frames' size, or its poster's, or the size every browser gives it until then.
            "video" => match self.image_sizes.get(&node) {
                Some(&natural) => natural,
                None => (Some(300.0), Some(150.0), Some(2.0)),
            },
            _ => (None, None, None),
        }
    }

    fn button_label(&self, node: NodeId) -> String {
        let element = self.doc.element(node);
        let attribute = |name: &str| element.and_then(|e| e.attribute(name));
        let kind = attribute("type").unwrap_or_default().to_ascii_lowercase();
        let default = match kind.as_str() {
            "submit" => "Submit",
            "reset" => "Reset",
            _ => "",
        };
        attribute("value").unwrap_or(default).to_owned()
    }

    /// The options of a menu, with what is shown for them.
    fn options(&self, node: NodeId) -> Vec<(NodeId, String)> {
        menu_options(self.doc, node)
    }

    /// Whether a menu shows several options at once.
    fn is_list(&self, node: NodeId) -> bool {
        self.rows(node).is_some()
    }

    fn rows(&self, node: NodeId) -> Option<i32> {
        let element = self.doc.element(node)?;
        let size = element
            .attribute("size")
            .and_then(|size| size.trim().parse::<i32>().ok())
            .filter(|size| *size > 0);
        match (size, element.attribute("multiple").is_some()) {
            (Some(1), false) | (None, false) => None,
            (size, _) => Some(size.unwrap_or(4).min(100)),
        }
    }

    fn layout_select(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content_w: Lu,
        content_h: Option<Lu>,
    ) -> Lu {
        let style = Rc::clone(&frag.style);
        let metrics = self.fonts.metrics(&style);
        let (ascent, descent) = (Lu::from_f32(metrics.ascent), Lu::from_f32(metrics.descent));
        let options = self.options(node);
        let line = ascent + descent;
        let plain = style.appearance_none;
        let row = line + if plain { Lu::ZERO } else { Lu::px(2) };
        let (shown, height): (Vec<String>, Lu) = match self.rows(node) {
            Some(rows) => (
                options
                    .into_iter()
                    .take(rows as usize)
                    .map(|(_, label)| label)
                    .collect(),
                content_h.unwrap_or(row * rows),
            ),
            None => {
                let chosen = chosen_option(self.doc, self.values, node);
                let label = chosen.and_then(|index| options.get(index));
                (
                    label.map(|(_, label)| label.clone()).into_iter().collect(),
                    content_h.unwrap_or(row),
                )
            }
        };
        let single = !self.is_list(node);
        if single && !plain {
            frag.content = Content::Control;
        }
        let left = frag.border.left
            + frag.padding.left
            + match (single, plain) {
                (true, false) => SELECT_LEFT,
                (false, _) => Lu::px(2),
                _ => Lu::ZERO,
            };
        let top = frag.border.top
            + frag.padding.top
            + if single {
                (height - line) / 2
            } else {
                (row - line) / 2
            };
        frag.first_baseline = Some(top + ascent);
        frag.last_baseline = frag.first_baseline;
        for (index, label) in shown.into_iter().enumerate() {
            let shaped = self.fonts.shape(&style, &label);
            let room = content_w
                - if single && !plain {
                    SELECT_ARROW
                } else {
                    Lu::ZERO
                };
            let count = shaped
                .glyphs
                .partition_point(|glyph| Lu::from_f32(glyph.x + glyph.advance) <= room + Lu::px(1));
            frag.children.push(Fragment::Text(TextFragment {
                node,
                style: Rc::clone(&style),
                x: left,
                baseline: top + ascent + row * index as i32,
                width: Lu::from_f32_ceil(shaped.width),
                ascent,
                descent,
                glyphs: (0, count),
                offset: 0,
                shaped,
            }));
        }
        height
    }

    fn control_line_height(&self, style: &ComputedStyle) -> Lu {
        let metrics = self.fonts.metrics(style);
        match style.line_height {
            LineHeight::Normal => Lu::from_f32(metrics.line_spacing),
            LineHeight::Number(factor) => Lu::from_f32(factor * style.font_size),
            LineHeight::Px(px) => Lu::from_f32(px),
        }
    }

    pub(crate) fn replaced_min_max(&self, node: NodeId, style: &ComputedStyle) -> (Lu, Lu) {
        let width = match self.tag(node) {
            "input" => {
                let kind = self
                    .doc
                    .element(node)
                    .and_then(|e| e.attribute("type"))
                    .unwrap_or("text");
                match kind.to_ascii_lowercase().as_str() {
                    "checkbox" | "radio" => Lu::px(13),
                    "color" => Lu::px(44),
                    "range" => Lu::px(129),
                    "hidden" => Lu::ZERO,
                    "image" => Lu::ZERO,
                    "submit" | "button" | "reset" => {
                        let label = self.button_label(node);
                        Lu::from_f32_ceil(self.fonts.shape(style, &label).width)
                    }
                    "file" => Lu::px(253),
                    kind @ ("date" | "time" | "datetime-local" | "month" | "week") => {
                        let shown = crate::engine::field::shown_date(kind, "");
                        let text = self.fonts.shape(style, &shown).width;
                        Lu::from_f32_ceil(text + DATE_ICON)
                    }
                    _ => {
                        let size = self
                            .doc
                            .element(node)
                            .and_then(|e| e.attribute("size"))
                            .and_then(|size| size.parse::<f32>().ok())
                            .unwrap_or(20.0);
                        // Chrome sizes a text field from the font's average character width.
                        let metrics = self.fonts.metrics(style);
                        let one = metrics.average_char_width;
                        let spare = (metrics.widest_char - one).max(0.0);
                        Lu::from_f32((one * size + spare).ceil()).max(Lu::ZERO)
                    }
                }
            }
            "progress" => Lu::from_f32(style.font_size * 10.0),
            "meter" => Lu::from_f32(style.font_size * 5.0),
            "select" => {
                let widest = self
                    .options(node)
                    .iter()
                    .map(|(_, label)| self.fonts.shape(style, label).width)
                    .fold(0.0, f32::max);
                let extra = match (self.is_list(node), style.appearance_none) {
                    (false, false) => SELECT_LEFT + SELECT_ARROW,
                    (true, _) => Lu::px(4),
                    _ => Lu::ZERO,
                };
                Lu::from_f32_ceil(widest) + extra
            }
            "textarea" => {
                let columns = self
                    .doc
                    .element(node)
                    .and_then(|e| e.attribute("cols"))
                    .and_then(|cols| cols.parse::<f32>().ok())
                    .unwrap_or(20.0);
                // There is room for a scroll bar.
                let text = self.fonts.metrics(style).average_char_width * columns;
                Lu::from_f32((text + 16.0).ceil())
            }
            _ => {
                let (width, height, ratio) = self.natural_size(node);
                let model = self.model(style, Lu::ZERO);
                let css_height = self
                    .border_box_size(style.height, style, None, model.pb_h())
                    .map(|height| (height - model.pb_h()).to_f32());
                match (width, css_height, ratio, height) {
                    (_, Some(css_height), Some(ratio), _) => Lu::from_f32(css_height * ratio),
                    (Some(width), _, _, _) => Lu::from_f32(width),
                    (None, _, Some(_), _) => return (Lu::ZERO, FILL),
                    _ => Lu::px(300),
                }
            }
        };
        (width, width)
    }

    /// Fills in a replaced element's content and returns its content height.
    pub(crate) fn layout_replaced(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content_w: Lu,
        content_h: Option<Lu>,
        ratio_h: Option<Lu>,
    ) -> Lu {
        let style = Rc::clone(&frag.style);
        match self.tag(node) {
            "svg" | "img" | "video" | "canvas" | "iframe" => {
                frag.content = if self.tag(node) == "svg" {
                    Content::Svg
                } else {
                    Content::Image
                };
                let (_, height, ratio) = self.natural_size(node);
                content_h
                    .or(ratio_h)
                    .unwrap_or_else(|| match (ratio, height) {
                        (Some(ratio), _) if ratio > 0.0 => content_w.scale(1.0 / ratio),
                        (None, Some(height)) => Lu::from_f32(height),
                        _ => Lu::px(150),
                    })
            }
            "select" => self.layout_select(node, frag, content_w, content_h),
            "progress" | "meter" => {
                frag.content = Content::Control;
                content_h.unwrap_or_else(|| Lu::from_f32(style.font_size))
            }
            "input" | "textarea" => {
                let multiline = self.tag(node) == "textarea";
                let line_height = self.control_line_height(&style);
                let rows = if multiline {
                    self.doc
                        .element(node)
                        .and_then(|e| e.attribute("rows"))
                        .and_then(|rows| rows.parse::<i32>().ok())
                        .unwrap_or(2)
                } else {
                    1
                };
                let height = content_h.unwrap_or(line_height * rows);
                let element = self.doc.element(node);
                let typed = self.values.get(&node).cloned().or_else(|| {
                    if multiline {
                        Some(self.doc.text_content(node)).filter(|text| !text.is_empty())
                    } else {
                        element
                            .and_then(|e| e.attribute("value"))
                            .map(str::to_owned)
                    }
                });
                let kind = element
                    .and_then(|e| e.attribute("type"))
                    .unwrap_or("text")
                    .to_ascii_lowercase();
                if matches!(kind.as_str(), "checkbox" | "radio" | "range" | "color") && !multiline {
                    if !style.appearance_none {
                        frag.content = Content::Control;
                    }
                    let height = match kind.as_str() {
                        "range" => 16,
                        "color" => 21,
                        _ => 13,
                    };
                    return content_h.unwrap_or(Lu::px(height));
                }
                if matches!(kind.as_str(), "hidden" | "image") && !multiline {
                    return content_h.unwrap_or(Lu::ZERO);
                }
                let typed = match kind.as_str() {
                    _ if multiline => typed,
                    "submit" | "button" | "reset" => Some(self.button_label(node)),
                    // What is secret is never shown.
                    "password" => typed.map(|text| "\u{2022}".repeat(text.chars().count())),
                    "file" => Some(format!(
                        "{FILE_BUTTON}  {}",
                        typed
                            .filter(|names| !names.is_empty())
                            .unwrap_or("No file chosen".to_owned())
                    )),
                    "date" | "time" | "datetime-local" | "month" | "week" => Some(
                        super::super::field::shown_date(&kind, typed.as_deref().unwrap_or("")),
                    ),
                    _ => typed,
                };
                let empty_metrics = self.fonts.metrics(&style);
                let empty_ascent = Lu::from_f32(empty_metrics.ascent);
                let empty_leading =
                    (line_height - empty_ascent - Lu::from_f32(empty_metrics.descent)) / 2;
                let top = if multiline {
                    Lu::ZERO
                } else {
                    (height - line_height) / 2
                };
                let baseline = frag.border.top
                    + frag.padding.top
                    + top
                    + empty_ascent
                    + Lu::px(empty_leading.floor());
                if !multiline {
                    frag.first_baseline = Some(baseline);
                    frag.last_baseline = Some(baseline);
                }
                let (text, text_style) = match typed.filter(|text| !text.is_empty()) {
                    Some(text) => (text, Rc::clone(&style)),
                    None => {
                        let placeholder = element
                            .and_then(|e| e.attribute("placeholder"))
                            .unwrap_or_default();
                        let placeholder_style = self.tree.placeholders.get(&node).unwrap_or(&style);
                        let placeholder =
                            super::inline::transformed(placeholder, placeholder_style);
                        let faded = placeholder_style.opacity;
                        let placeholder_style = match faded < 1.0 {
                            true => {
                                let mut style = ComputedStyle::clone(placeholder_style);
                                style.color.a *= faded;
                                Rc::new(style)
                            }
                            false => Rc::clone(placeholder_style),
                        };
                        (placeholder, placeholder_style)
                    }
                };
                if text.is_empty() {
                    return height;
                }
                let metrics = self.fonts.metrics(&text_style);
                let (ascent, descent) =
                    (Lu::from_f32(metrics.ascent), Lu::from_f32(metrics.descent));
                let half_leading = (line_height - ascent - descent) / 2;
                let above = ascent + Lu::px(half_leading.floor());
                let start_x = frag.border.left + frag.padding.left;
                let origin_y = frag.border.top + frag.padding.top;
                // A single-line field centres its text; a text area starts at the top.
                let first_top = if multiline {
                    Lu::ZERO
                } else {
                    (height - line_height) / 2
                };
                let mut row = 0;
                let mut offset = 0;
                let paragraphs: Vec<&str> = match multiline {
                    true => text.split('\n').collect(),
                    false => vec![&text],
                };
                for paragraph in paragraphs {
                    let shaped = self.fonts.shape(&text_style, paragraph);
                    let lines = match multiline {
                        true => field_lines(&shaped, content_w),
                        false => vec![(0, shaped.glyphs.len(), shaped.width)],
                    };
                    for (start, end, width) in lines {
                        let spare = (content_w - Lu::from_f32_ceil(width)).clamp_min_zero();
                        let align = match style.text_align {
                            TextAlign::Center | TextAlign::WebkitCenter => spare / 2,
                            TextAlign::Right => spare,
                            _ => Lu::ZERO,
                        };
                        frag.children.push(Fragment::Text(TextFragment {
                            node,
                            style: Rc::clone(&text_style),
                            x: start_x + align,
                            baseline: origin_y + first_top + line_height * row + above,
                            width: Lu::from_f32_ceil(width),
                            ascent,
                            descent,
                            shaped: Rc::clone(&shaped),
                            glyphs: (start, end),
                            offset,
                        }));
                        row += 1;
                    }
                    offset += paragraph.len() + 1;
                }
                height
            }
            _ => content_h.unwrap_or(Lu::ZERO),
        }
    }
}

/// The lines of a paragraph in a text area: a range of glyphs, and how wide it is.
///
/// Spaces at the end of a line hang over, and words that are too long are broken.
fn field_lines(shaped: &ShapedText, room: Lu) -> Vec<(usize, usize, f32)> {
    let mut lines = Vec::new();
    let (mut start, mut end, mut width, mut seen) = (0usize, 0usize, 0.0f32, 0.0f32);
    let fits = |width: f32| Lu::from_f32_ceil(width) <= room;
    for segment in segments(shaped, true, false, false) {
        if !segment.space && end > start && !fits(width + segment.width) {
            lines.push((start, end, seen));
            (start, width) = (segment.glyphs.0, 0.0);
        }
        if !segment.space && !fits(width + segment.width) {
            for index in segment.glyphs.0..segment.glyphs.1 {
                let advance = shaped.glyphs[index].advance;
                if index > start && !fits(width + advance) {
                    lines.push((start, index, width));
                    (start, width) = (index, 0.0);
                }
                width += advance;
            }
        } else {
            width += segment.width;
        }
        end = segment.glyphs.1;
        if !segment.space {
            seen = width;
        }
    }
    lines.push((start, end.max(start), seen.min(width)));
    lines
}
