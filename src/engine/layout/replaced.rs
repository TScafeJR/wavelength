//! Replaced elements: SVG, images and form fields.

use std::rc::Rc;

use super::inline::segments;
use super::{BoxFragment, Content, Fragment, Layout, TextFragment};
use crate::dom::NodeId;
use crate::engine::style::{ComputedStyle, LineHeight};
use crate::units::Lu;

/// A width that stands for "as wide as the container allows".
const FILL: Lu = Lu(64_000_000);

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
                Some(&(width, height)) => {
                    let (width, height) = (
                        number("width").unwrap_or(width as f32),
                        number("height").unwrap_or(height as f32),
                    );
                    (
                        Some(width),
                        Some(height),
                        (height > 0.0).then(|| width / height),
                    )
                }
                None => (number("width"), number("height"), None),
            },
            _ => (None, None, None),
        }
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
                    "hidden" => Lu::ZERO,
                    "submit" | "button" | "reset" => {
                        let label = self
                            .doc
                            .element(node)
                            .and_then(|e| e.attribute("value"))
                            .unwrap_or("Submit");
                        Lu::from_f32_ceil(self.fonts.shape(style, label).width)
                    }
                    _ => {
                        let size = self
                            .doc
                            .element(node)
                            .and_then(|e| e.attribute("size"))
                            .and_then(|size| size.parse::<f32>().ok())
                            .unwrap_or(20.0);
                        // Chrome sizes a text field from the font's average character width.
                        Lu::from_f32(self.fonts.metrics(style).average_char_width * size)
                            .max(Lu::ZERO)
                    }
                }
            }
            "textarea" => {
                let columns = self
                    .doc
                    .element(node)
                    .and_then(|e| e.attribute("cols"))
                    .and_then(|cols| cols.parse::<f32>().ok())
                    .unwrap_or(20.0);
                Lu::from_f32(self.fonts.metrics(style).average_char_width * columns)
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
            "svg" | "img" => {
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
                if matches!(kind.as_str(), "checkbox" | "radio" | "hidden") && !multiline {
                    return content_h.unwrap_or(Lu::px(13));
                }
                let (text, text_style) = match typed.filter(|text| !text.is_empty()) {
                    Some(text) => (text, Rc::clone(&style)),
                    None => {
                        let placeholder = element
                            .and_then(|e| e.attribute("placeholder"))
                            .unwrap_or_default();
                        let placeholder_style = self.tree.placeholders.get(&node).unwrap_or(&style);
                        (placeholder.to_owned(), Rc::clone(placeholder_style))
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
                let origin_x = frag.border.left + frag.padding.left;
                let origin_y = frag.border.top + frag.padding.top;
                let shaped = Rc::new(self.fonts.shape(&text_style, &text));
                let mut lines: Vec<(usize, usize, f32)> = Vec::new();
                if multiline {
                    let (mut start, mut end, mut width, mut trimmed) =
                        (0usize, 0usize, 0.0f32, (0usize, 0.0f32));
                    for segment in segments(&shaped, true, false) {
                        if !segment.space
                            && end > start
                            && Lu::from_f32_ceil(width + segment.width) > content_w
                        {
                            lines.push((start, trimmed.0, trimmed.1));
                            (start, width) = (segment.glyphs.0, 0.0);
                        }
                        end = segment.glyphs.1;
                        width += segment.width;
                        if !segment.space {
                            trimmed = (end, width);
                        }
                    }
                    if trimmed.0 > start {
                        lines.push((start, trimmed.0, trimmed.1));
                    }
                } else {
                    lines.push((0, shaped.glyphs.len(), shaped.width));
                }
                // A single-line field centres its text; a text area starts at the top.
                let first_top = if multiline {
                    Lu::ZERO
                } else {
                    (height - line_height) / 2
                };
                for (index, (start, end, width)) in lines.into_iter().enumerate() {
                    let offset = shaped.glyphs.get(start).map_or(0.0, |glyph| glyph.x);
                    let _ = offset;
                    frag.children.push(Fragment::Text(TextFragment {
                        node,
                        style: Rc::clone(&text_style),
                        x: origin_x,
                        baseline: origin_y + first_top + line_height * index as i32 + above,
                        width: Lu::from_f32_ceil(width),
                        ascent,
                        descent,
                        shaped: Rc::clone(&shaped),
                        glyphs: (start, end),
                    }));
                }
                height
            }
            _ => content_h.unwrap_or(Lu::ZERO),
        }
    }
}
