//! Flexbox layout.

use std::rc::Rc;

use super::{BoxFragment, Content, LRect, Laid, Layout, Model, Pending, Sides, Space, Strut};
use crate::dom::NodeId;
use crate::engine::style::{Align, ComputedStyle, Size};
use crate::units::Lu;

/// A child of a flex or grid container: an element, or a run of text wrapped in an anonymous box.
#[derive(Debug, Clone)]
pub(crate) enum ItemKind {
    Node(NodeId),
    Anonymous(usize, Vec<NodeId>),
}

struct FlexItem {
    kind: ItemKind,
    style: Rc<ComputedStyle>,
    model: Model,
    margin: Sides,
    base: Lu,
    min: Lu,
    max: Option<Lu>,
    main: Lu,
    frozen: bool,
    laid: Option<Laid>,
    cross: Lu,
    /// Position along the main and cross axes, relative to the content box.
    main_pos: Lu,
    cross_pos: Lu,
}

impl Layout<'_> {
    /// The in-flow items of a flex or grid container and its out-of-flow children.
    pub(crate) fn container_items(&self, node: NodeId) -> (Vec<ItemKind>, Vec<NodeId>) {
        let mut items = Vec::new();
        let mut out_of_flow = Vec::new();
        let mut run: Vec<NodeId> = Vec::new();
        let flush = |run: &mut Vec<NodeId>, items: &mut Vec<ItemKind>| {
            let blank = run.iter().all(|&text| {
                self.doc
                    .text(text)
                    .is_none_or(|content| content.chars().all(char::is_whitespace))
            });
            if !blank {
                items.push(ItemKind::Anonymous(items.len(), std::mem::take(run)));
            }
            run.clear();
        };
        for child in self.children(node) {
            if self.is_text(child) {
                run.push(child);
                continue;
            }
            flush(&mut run, &mut items);
            if self.style(child).is_out_of_flow() {
                out_of_flow.push(child);
            } else {
                items.push(ItemKind::Node(child));
            }
        }
        flush(&mut run, &mut items);
        let order = |item: &ItemKind| match item {
            ItemKind::Node(node) => self.style(*node).order,
            ItemKind::Anonymous(..) => 0,
        };
        if items.iter().any(|item| order(item) != 0) {
            items.sort_by_key(order);
        }
        (items, out_of_flow)
    }

    pub(crate) fn item_style(&self, container: NodeId, item: &ItemKind) -> Rc<ComputedStyle> {
        match item {
            ItemKind::Node(node) => Rc::clone(self.style(*node)),
            ItemKind::Anonymous(..) => {
                let mut style = ComputedStyle::inherit(self.style(container));
                style.display = crate::engine::style::Display::Block;
                Rc::new(style)
            }
        }
    }

    pub(crate) fn item_min_max(&self, container: NodeId, item: &ItemKind) -> (Lu, Lu) {
        match item {
            ItemKind::Node(node) => self.min_max(*node),
            ItemKind::Anonymous(index, children) => {
                self.inline_min_max((container, usize::MAX - index), children)
            }
        }
    }

    /// Lays out a flex or grid item in the given space.
    pub(crate) fn layout_item(
        &self,
        container: NodeId,
        item: &ItemKind,
        style: &Rc<ComputedStyle>,
        space: &Space,
    ) -> Laid {
        match item {
            ItemKind::Node(node) => self.layout_box(*node, space),
            ItemKind::Anonymous(index, children) => {
                let key = (container, usize::MAX - index);
                let width = space.force_w.unwrap_or_else(|| {
                    let (min, max) = self.inline_min_max(key, children);
                    max.min(space.avail_w.max(min))
                });
                let mut frag = BoxFragment {
                    node: container,
                    style: Rc::clone(style),
                    rect: LRect {
                        x: Lu::ZERO,
                        y: Lu::ZERO,
                        w: width,
                        h: Lu::ZERO,
                    },
                    border: Sides::default(),
                    padding: Sides::default(),
                    content: Content::Anonymous,
                    children: Vec::new(),
                    first_baseline: None,
                    last_baseline: None,
                    pending: Vec::new(),
                    content_size: (Lu::ZERO, Lu::ZERO),
                };
                let result =
                    self.layout_inline(key, children, &mut frag, width, (Lu::ZERO, Lu::ZERO), None);
                frag.rect.h = space.force_h.unwrap_or(result.height);
                frag.first_baseline = result.first_baseline;
                frag.last_baseline = result.last_baseline;
                Laid {
                    frag,
                    margin: Sides::default(),
                    top_strut: Strut::default(),
                    bottom_strut: Strut::default(),
                    collapses_through: false,
                }
            }
        }
    }

    pub(crate) fn flex_min_max(&self, node: NodeId, style: &ComputedStyle) -> (Lu, Lu) {
        let (items, _) = self.container_items(node);
        let gap = super::resolve(style.column_gap, Lu::ZERO);
        let (mut min, mut max) = (Lu::ZERO, Lu::ZERO);
        let count = items.len() as i32;
        for item in &items {
            let item_style = self.item_style(node, item);
            let margin = self
                .model(&item_style, Lu::ZERO)
                .margin_or_zero()
                .horizontal();
            let (mut item_min, item_max) = self.item_min_max(node, item);
            // A scrollable item, or one with an explicit minimum, may shrink below its content,
            // though not below a width of its own.
            if (item_style.overflow_x.clips() || item_style.min_width != Size::Auto)
                && item_style.width == Size::Auto
            {
                let extra = self.model(&item_style, Lu::ZERO).pb_w();
                item_min = self
                    .border_box_size(item_style.min_width, &item_style, None, extra)
                    .unwrap_or(extra);
            }
            if style.flex_column {
                min = min.max(item_min + margin);
                max = max.max(item_max + margin);
            } else {
                max += item_max + margin;
                if style.flex_wrap {
                    min = min.max(item_min + margin);
                } else {
                    min += item_min + margin;
                }
            }
        }
        if !style.flex_column && count > 1 {
            max += gap * (count - 1);
            if !style.flex_wrap {
                min += gap * (count - 1);
            }
        }
        (min, max)
    }

    /// Lays out a flex container's items into `frag` and returns the content height.
    pub(crate) fn layout_flex(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content_w: Lu,
        content_h: Option<Lu>,
        min_content_h: Option<Lu>,
        model: &Model,
    ) -> Lu {
        let style = Rc::clone(&frag.style);
        let column = style.flex_column;
        let (kinds, out_of_flow) = self.container_items(node);
        let origin = (
            model.border.left + model.padding.left,
            model.border.top + model.padding.top,
        );
        let main_gap = if column {
            super::resolve(style.row_gap, content_h.unwrap_or(Lu::ZERO))
        } else {
            super::resolve(style.column_gap, content_w)
        };
        let cross_gap = if column {
            super::resolve(style.column_gap, content_w)
        } else {
            super::resolve(style.row_gap, content_h.unwrap_or(Lu::ZERO))
        };
        let main_definite = if column { content_h } else { Some(content_w) };
        let cross_definite = if column { Some(content_w) } else { content_h };

        let align_of = |item_style: &ComputedStyle| match item_style.align_self {
            Align::Auto => match style.align_items {
                Align::Normal | Align::Auto => Align::Stretch,
                other => other,
            },
            Align::Normal => Align::Stretch,
            other => other,
        };

        // Each item's flex base size and hypothetical main size.
        let mut items: Vec<FlexItem> = Vec::new();
        for kind in kinds {
            let item_style = self.item_style(node, &kind);
            let item_model = self.model(&item_style, content_w);
            let margin = item_model.margin_or_zero();
            let (extra_main, main_size, min_size, max_size) = if column {
                (
                    item_model.pb_h(),
                    item_style.height,
                    item_style.min_height,
                    item_style.max_height,
                )
            } else {
                (
                    item_model.pb_w(),
                    item_style.width,
                    item_style.min_width,
                    item_style.max_width,
                )
            };
            let basis = match item_style.flex_basis {
                Size::Auto => main_size,
                other => other,
            };
            let definite = self.border_box_size(basis, &item_style, main_definite, extra_main);
            let stretch_cross = column
                && align_of(&item_style) == Align::Stretch
                && item_style.width == Size::Auto
                && item_model.margin[1].is_some()
                && item_model.margin[3].is_some();
            let cross_space = |force_h: Option<Lu>| Space {
                avail_w: content_w,
                pct_h: content_h,
                force_w: stretch_cross.then(|| {
                    let width = (content_w - margin.horizontal()).clamp_min_zero();
                    match &kind {
                        ItemKind::Node(item) => {
                            self.clamp_w(*item, &item_style, &item_model, width, content_w)
                        }
                        ItemKind::Anonymous(..) => width,
                    }
                }),
                force_h,
                shrink: true,
            };
            let mut laid = None;
            let content_main = |laid: &mut Option<Laid>| -> Lu {
                if column {
                    // The content height, measured at the item's cross size.
                    let measured = self.layout_item(node, &kind, &item_style, &cross_space(None));
                    let height = measured.frag.rect.h;
                    *laid = Some(measured);
                    height
                } else {
                    // The base size ignores `max-width`; only the hypothetical size is clamped.
                    match &kind {
                        ItemKind::Node(item) => self.min_max_unclamped(*item).1,
                        ItemKind::Anonymous(..) => self.item_min_max(node, &kind).1,
                    }
                }
            };
            // An item in a row with an aspect ratio and a definite height, its own or stretched to
            // a container of definite height, is as wide as that height makes it.
            let from_ratio = || {
                let ratio = item_style.aspect_ratio.filter(|ratio| *ratio > 0.0)?;
                if column {
                    return None;
                }
                let extra_h = item_model.pb_h();
                let own = self.border_box_size(item_style.height, &item_style, content_h, extra_h);
                let stretched = (align_of(&item_style) == Align::Stretch
                    && item_style.height == Size::Auto
                    && item_model.margin[0].is_some()
                    && item_model.margin[2].is_some())
                .then_some(content_h)
                .flatten()
                .map(|height| (height - margin.vertical()).clamp_min_zero());
                let height = own.or(stretched)?;
                Some((height - extra_h).clamp_min_zero().scale(ratio) + extra_main)
            };
            let base = match definite.or_else(from_ratio) {
                Some(size) => size,
                None => content_main(&mut laid),
            };
            // `min-width: auto` keeps an item from shrinking below its content.
            let clips = if column {
                item_style.overflow_y.clips()
            } else {
                item_style.overflow_x.clips()
            };
            let min = match self.border_box_size(min_size, &item_style, main_definite, extra_main) {
                Some(min) => min,
                None if clips => extra_main,
                None => {
                    let content_min = if column {
                        match &laid {
                            Some(measured) => measured.frag.rect.h,
                            None => content_main(&mut laid),
                        }
                    } else {
                        self.item_min_max(node, &kind).0
                    };
                    let specified =
                        self.border_box_size(main_size, &item_style, main_definite, extra_main);
                    let max =
                        self.border_box_size(max_size, &item_style, main_definite, extra_main);
                    let mut auto_min = specified.map_or(content_min, |size| content_min.min(size));
                    if let Some(max) = max {
                        auto_min = auto_min.min(max);
                    }
                    auto_min
                }
            };
            let max = self.border_box_size(max_size, &item_style, main_definite, extra_main);
            let hypothetical = max
                .map_or(base, |max| base.min(max))
                .max(min)
                .max(extra_main);
            items.push(FlexItem {
                kind,
                style: item_style,
                model: item_model,
                margin,
                base,
                min,
                max,
                main: hypothetical,
                frozen: false,
                laid,
                cross: Lu::ZERO,
                main_pos: Lu::ZERO,
                cross_pos: Lu::ZERO,
            });
        }

        let main_margin = |item: &FlexItem| {
            if column {
                item.margin.vertical()
            } else {
                item.margin.horizontal()
            }
        };
        let cross_margin = |item: &FlexItem| {
            if column {
                item.margin.horizontal()
            } else {
                item.margin.vertical()
            }
        };

        // Break into lines.
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let limit = main_definite.unwrap_or(Lu::MAX);
        let mut start = 0;
        let mut used = Lu::ZERO;
        for (index, item) in items.iter().enumerate() {
            let outer = item.main + main_margin(item);
            let gap = if index > start { main_gap } else { Lu::ZERO };
            if style.flex_wrap && index > start && used + gap + outer > limit {
                lines.push((start, index));
                start = index;
                used = outer;
            } else {
                used += gap + outer;
            }
        }
        if start < items.len() || lines.is_empty() {
            lines.push((start, items.len()));
        }

        // Resolve flexible lengths on each line.
        let container_main = |line: (usize, usize), items: &[FlexItem]| -> Lu {
            match main_definite {
                Some(size) => size,
                None => {
                    let count = (line.1 - line.0) as i32;
                    let total: Lu = items[line.0..line.1]
                        .iter()
                        .map(|item| item.main + main_margin(item))
                        .sum();
                    let natural = total + main_gap * (count - 1).max(0);
                    if column {
                        natural.max(min_content_h.unwrap_or(Lu::ZERO))
                    } else {
                        natural
                    }
                }
            }
        };
        for &line in &lines {
            let available = container_main(line, &items);
            let count = (line.1 - line.0) as i32;
            let gaps = main_gap * (count - 1).max(0);
            let hypothetical_total: Lu = items[line.0..line.1]
                .iter()
                .map(|item| item.main + main_margin(item))
                .sum();
            let growing = hypothetical_total + gaps < available;
            for item in &mut items[line.0..line.1] {
                let factor = if growing {
                    item.style.flex_grow
                } else {
                    item.style.flex_shrink
                };
                let inflexible = factor == 0.0
                    || (growing && item.base > item.main)
                    || (!growing && item.base < item.main);
                item.frozen = inflexible;
                if !inflexible {
                    item.main = item.base;
                }
            }
            loop {
                let line_items = &mut items[line.0..line.1];
                if line_items.iter().all(|item| item.frozen) {
                    break;
                }
                let used: Lu = line_items
                    .iter()
                    .map(|item| if item.frozen { item.main } else { item.base } + main_margin(item))
                    .sum();
                let mut free = available - gaps - used;
                let factor_sum: f32 = line_items
                    .iter()
                    .filter(|item| !item.frozen)
                    .map(|item| {
                        if growing {
                            item.style.flex_grow
                        } else {
                            item.style.flex_shrink
                        }
                    })
                    .sum();
                if factor_sum < 1.0 {
                    let scaled = free.scale(factor_sum);
                    if scaled.abs() < free.abs() {
                        free = scaled;
                    }
                }
                let weighted: f32 = line_items
                    .iter()
                    .filter(|item| !item.frozen)
                    .map(|item| item.style.flex_shrink * item.base.to_f32())
                    .sum();
                let mut violation = Lu::ZERO;
                let mut clamped: Vec<(usize, i8)> = Vec::new();
                for (index, item) in line_items
                    .iter_mut()
                    .enumerate()
                    .filter(|(_, item)| !item.frozen)
                {
                    let mut target = item.base;
                    if free.0 != 0 {
                        if growing && factor_sum > 0.0 {
                            target += Lu::from_f32_round(
                                free.to_f32() * item.style.flex_grow / factor_sum,
                            );
                        } else if !growing && weighted > 0.0 {
                            target += Lu::from_f32_round(
                                free.to_f32() * item.style.flex_shrink * item.base.to_f32()
                                    / weighted,
                            );
                        }
                    }
                    let extra = if column {
                        item.model.pb_h()
                    } else {
                        item.model.pb_w()
                    };
                    let bounded = item
                        .max
                        .map_or(target, |max| target.min(max))
                        .max(item.min)
                        .max(extra);
                    violation += bounded - target;
                    clamped.push((index, bounded.cmp(&target) as i8));
                    item.main = bounded;
                }
                for (index, direction) in clamped {
                    let freeze = match violation.0.signum() {
                        0 => true,
                        1 => direction > 0,
                        _ => direction < 0,
                    };
                    if freeze {
                        line_items[index].frozen = true;
                    }
                }
            }
        }

        // Cross sizes.
        for item in &mut items {
            let space = if column {
                let stretch = align_of(&item.style) == Align::Stretch
                    && item.style.width == Size::Auto
                    && item.model.margin[1].is_some()
                    && item.model.margin[3].is_some();
                Space {
                    avail_w: content_w,
                    pct_h: content_h,
                    force_w: stretch.then(|| {
                        let width = (content_w - item.margin.horizontal()).clamp_min_zero();
                        match &item.kind {
                            ItemKind::Node(child) => {
                                self.clamp_w(*child, &item.style, &item.model, width, content_w)
                            }
                            ItemKind::Anonymous(..) => width,
                        }
                    }),
                    force_h: Some(item.main),
                    shrink: true,
                }
            } else {
                Space {
                    avail_w: content_w,
                    pct_h: content_h,
                    force_w: Some(item.main),
                    force_h: None,
                    shrink: false,
                }
            };
            let reuse = item
                .laid
                .as_ref()
                .is_some_and(|laid| laid.frag.rect.h == item.main && column);
            if !reuse {
                item.laid = Some(self.layout_item(node, &item.kind, &item.style, &space));
            }
            if let Some(laid) = &item.laid {
                item.cross = if column {
                    laid.frag.rect.w
                } else {
                    laid.frag.rect.h
                };
            }
        }

        // Line cross sizes, with baseline alignment in rows.
        let single_line = !style.flex_wrap;
        let mut line_cross: Vec<Lu> = Vec::new();
        let mut line_baseline: Vec<Lu> = Vec::new();
        for &line in &lines {
            let mut size = Lu::ZERO;
            let (mut above, mut below) = (Lu::ZERO, Lu::ZERO);
            for item in &items[line.0..line.1] {
                if !column && align_of(&item.style) == Align::Baseline {
                    let baseline = item
                        .laid
                        .as_ref()
                        .and_then(|laid| laid.frag.first_baseline)
                        .unwrap_or(item.cross);
                    above = above.max(item.margin.top + baseline);
                    below = below.max(item.cross - baseline + item.margin.bottom);
                } else {
                    size = size.max(item.cross + cross_margin(item));
                }
            }
            size = size.max(above + below);
            if single_line {
                if let Some(definite) = cross_definite {
                    size = definite;
                } else if !column {
                    size = size.max(min_content_h.unwrap_or(Lu::ZERO));
                }
            }
            line_cross.push(size);
            line_baseline.push(above);
        }
        // `align-content: stretch` shares spare cross space between the lines.
        if !single_line && let Some(definite) = cross_definite {
            let total: Lu =
                line_cross.iter().copied().sum::<Lu>() + cross_gap * (lines.len() as i32 - 1);
            let free = definite - total;
            if free.0 > 0 && matches!(style.align_content, Align::Normal | Align::Stretch) {
                let share = free / lines.len() as i32;
                for size in &mut line_cross {
                    *size += share;
                }
            }
        }

        // Stretch and place.
        let mut cross_cursor = Lu::ZERO;
        if !single_line && let Some(definite) = cross_definite {
            let total: Lu =
                line_cross.iter().copied().sum::<Lu>() + cross_gap * (lines.len() as i32 - 1);
            let free = definite - total;
            cross_cursor = match style.align_content {
                Align::Center => free / 2,
                Align::End => free,
                _ => Lu::ZERO,
            };
        }
        let mut content_main = Lu::ZERO;
        for (line_index, &line) in lines.iter().enumerate() {
            let cross_size = line_cross[line_index];
            let available = container_main(line, &items);
            let count = (line.1 - line.0) as i32;
            let used: Lu = items[line.0..line.1]
                .iter()
                .map(|item| item.main + main_margin(item))
                .sum::<Lu>()
                + main_gap * (count - 1).max(0);
            let free = available - used;
            let auto_margins: i32 = items[line.0..line.1]
                .iter()
                .map(|item| {
                    let (start, end) = if column { (0, 2) } else { (3, 1) };
                    i32::from(item.model.margin[start].is_none())
                        + i32::from(item.model.margin[end].is_none())
                })
                .sum();
            let (mut cursor, mut between) = (Lu::ZERO, Lu::ZERO);
            // Space-between offsets come from the running total, so their rounding never adds up.
            let mut space_between: Option<i32> = None;
            if auto_margins == 0 || free.0 <= 0 {
                match style.justify_content {
                    Align::Center => cursor = free / 2,
                    Align::End => cursor = free,
                    Align::SpaceBetween if count > 1 && free.0 > 0 => {
                        space_between = Some(count - 1)
                    }
                    Align::SpaceAround if free.0 > 0 => {
                        between = free / count;
                        cursor = between / 2;
                    }
                    Align::SpaceEvenly if free.0 > 0 => {
                        between = free / (count + 1);
                        cursor = between;
                    }
                    _ => {}
                }
            }
            let auto_share = if auto_margins > 0 && free.0 > 0 {
                free / auto_margins
            } else {
                Lu::ZERO
            };
            for (placed, item) in items[line.0..line.1].iter_mut().enumerate() {
                let (start, end) = if column { (0, 2) } else { (3, 1) };
                let (margin_start, margin_end) = if column {
                    (item.margin.top, item.margin.bottom)
                } else {
                    (item.margin.left, item.margin.right)
                };
                if item.model.margin[start].is_none() {
                    cursor += auto_share;
                }
                let spread = match space_between {
                    Some(gaps) => {
                        let scaled = i64::from(free.0) * placed as i64 * 2 / i64::from(gaps);
                        Lu(((scaled + 1) / 2) as i32)
                    }
                    None => Lu::ZERO,
                };
                item.main_pos = cursor + margin_start + spread;
                cursor += margin_start + item.main + margin_end + main_gap + between;
                if item.model.margin[end].is_none() {
                    cursor += auto_share;
                }

                // Cross axis.
                let align = align_of(&item.style);
                let (cross_start, cross_end) = if column {
                    (item.margin.left, item.margin.right)
                } else {
                    (item.margin.top, item.margin.bottom)
                };
                let (auto_start, auto_end) = if column {
                    (
                        item.model.margin[3].is_none(),
                        item.model.margin[1].is_none(),
                    )
                } else {
                    (
                        item.model.margin[0].is_none(),
                        item.model.margin[2].is_none(),
                    )
                };
                let cross_auto = if column {
                    item.style.width == Size::Auto
                } else {
                    item.style.height == Size::Auto
                };
                if !column && align == Align::Stretch && cross_auto && !auto_start && !auto_end {
                    let target = (cross_size - cross_start - cross_end).clamp_min_zero();
                    let target = self.clamp_h(&item.style, &item.model, target, content_h);
                    if target != item.cross {
                        let space = Space {
                            avail_w: content_w,
                            pct_h: content_h,
                            force_w: Some(item.main),
                            force_h: Some(target),
                            shrink: false,
                        };
                        item.laid = Some(self.layout_item(node, &item.kind, &item.style, &space));
                        item.cross = target;
                    }
                }
                let spare = cross_size - item.cross - cross_start - cross_end;
                item.cross_pos = cross_cursor
                    + cross_start
                    + match (auto_start, auto_end) {
                        (true, true) => spare.clamp_min_zero() / 2,
                        (true, false) => spare.clamp_min_zero(),
                        (false, true) => Lu::ZERO,
                        (false, false) => match align {
                            Align::Center => spare / 2,
                            Align::End => spare,
                            Align::Baseline if !column => {
                                let baseline = item
                                    .laid
                                    .as_ref()
                                    .and_then(|laid| laid.frag.first_baseline)
                                    .unwrap_or(item.cross);
                                line_baseline[line_index] - baseline - cross_start
                            }
                            _ => Lu::ZERO,
                        },
                    };
            }
            content_main = content_main.max(available);
            cross_cursor += cross_size + cross_gap;
        }
        let total_cross = (cross_cursor - cross_gap).clamp_min_zero();

        for item in items {
            let Some(laid) = item.laid else {
                continue;
            };
            let (x, y) = if column {
                (item.cross_pos, item.main_pos)
            } else {
                (item.main_pos, item.cross_pos)
            };
            // An item without text has its baseline at its bottom edge.
            let bottom = laid.frag.rect.h;
            let first = laid.frag.first_baseline.unwrap_or(bottom);
            frag.first_baseline.get_or_insert(origin.1 + y + first);
            let last = laid.frag.last_baseline.unwrap_or(bottom);
            frag.last_baseline.get_or_insert(origin.1 + y + last);
            self.adopt(frag, laid.frag, origin.0 + x, origin.1 + y);
        }

        let height = if column { content_main } else { total_cross };
        let used_h = content_h.unwrap_or(height.max(min_content_h.unwrap_or(Lu::ZERO)));
        for child in out_of_flow {
            // The static position treats the box as the container's only item.
            let center = |along_main: bool| {
                let align = if along_main {
                    style.justify_content
                } else {
                    style.align_items
                };
                align == Align::Center
            };
            let (main_center, cross_center) = (center(true), center(false));
            let (center_x, center_y) = if column {
                (cross_center, main_center)
            } else {
                (main_center, cross_center)
            };
            frag.pending.push(Pending {
                node: child,
                static_x: origin.0,
                static_y: origin.1,
                center_x: center_x.then_some(content_w),
                center_y: center_y.then_some(used_h),
            });
        }
        frag.content_size = (content_w, height);
        height
    }
}
