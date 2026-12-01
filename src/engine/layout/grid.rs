//! Grid layout: explicit and implicit tracks, auto-placement and track sizing.

use std::rc::Rc;

use super::flex::ItemKind;
use super::{BoxFragment, Laid, Layout, Model, Pending, Sides, Space, resolve};
use crate::dom::NodeId;
use crate::engine::style::{Align, ComputedStyle, GridLine, Size, Track, TrackList, TrackSize};
use crate::units::Lu;

struct GridItem {
    kind: ItemKind,
    style: Rc<ComputedStyle>,
    model: Model,
    margin: Sides,
    /// First column and number of columns spanned.
    column: (usize, usize),
    /// First row and number of rows spanned.
    row: (usize, usize),
    laid: Option<Laid>,
}

/// What a track sizing pass is sizing into.
#[derive(Clone, Copy, PartialEq)]
enum Avail {
    Definite(Lu),
    MinContent,
    MaxContent,
}

/// The lines of one axis that placements can name.
struct Axis<'a> {
    /// How many explicit tracks there are.
    explicit: usize,
    list: &'a TrackList,
    /// The tracks named areas take up, as their first and how many.
    areas: Vec<(&'a str, usize, usize)>,
}

impl<'a> Axis<'a> {
    fn new(style: &'a ComputedStyle, list: &'a TrackList, explicit: usize, columns: bool) -> Self {
        let mut areas: Vec<(&str, usize, usize)> = Vec::new();
        for (row, cells) in style.grid_areas.iter().enumerate() {
            for (column, name) in cells.iter().enumerate() {
                let at = if columns { column } else { row };
                if name.starts_with('.') {
                    continue;
                }
                match areas.iter_mut().find(|(known, ..)| known == name) {
                    Some((_, start, count)) => {
                        let end = (*start + *count).max(at + 1);
                        *start = (*start).min(at);
                        *count = end - *start;
                    }
                    None => areas.push((name, at, 1)),
                }
            }
        }
        Self {
            explicit,
            list,
            areas,
        }
    }

    /// The line a placement means, counted from zero.
    fn line(&self, line: &GridLine, end: bool) -> Option<i32> {
        match line {
            GridLine::Auto | GridLine::Span(_) => None,
            GridLine::Line(number) if *number > 0 => Some(number - 1),
            GridLine::Line(number) => Some(self.explicit as i32 + 1 + number),
            GridLine::Named(name) => {
                let edge = |area: &(&str, usize, usize), end: bool| {
                    (area.1 + if end { area.2 } else { 0 }) as i32
                };
                let area = |name: &str| self.areas.iter().find(|(known, ..)| *known == name);
                if let Some(area) = area(name) {
                    return Some(edge(area, end));
                }
                let suffixed = format!("{name}-{}", if end { "end" } else { "start" });
                let named = |name: &str| self.list.names.iter().find(|(known, _)| known == name);
                if let Some((_, at)) = named(&suffixed).or_else(|| named(name)) {
                    return Some(*at as i32);
                }
                for (suffix, end) in [("-start", false), ("-end", true)] {
                    if let Some(found) = name.strip_suffix(suffix).and_then(area) {
                        return Some(edge(found, end));
                    }
                }
                None
            }
        }
    }

    /// The track a placement starts on, if it is fixed, and how many it spans.
    fn place(&self, start: &GridLine, end: &GridLine) -> (Option<usize>, usize) {
        let span = match (start, end) {
            (GridLine::Span(count), _) | (_, GridLine::Span(count)) => {
                (*count as usize).clamp(1, 1000)
            }
            _ => 1,
        };
        match (self.line(start, false), self.line(end, true)) {
            (Some(from), Some(to)) => {
                let (from, to) = (from.min(to).max(0), from.max(to).max(0));
                (Some(from as usize), ((to - from) as usize).max(1))
            }
            (Some(from), None) => (Some(from.max(0) as usize), span),
            (None, Some(to)) => (Some((to.max(0) as usize).saturating_sub(span)), span),
            (None, None) => (None, span),
        }
    }
}

impl Layout<'_> {
    fn explicit_tracks(&self, list: &TrackList, available: Option<Lu>, gap: Lu) -> Vec<Track> {
        let mut tracks = list.tracks.clone();
        if let Some((repeated, _)) = &list.auto_repeat {
            let fixed = |track: &Track| match (track.min, track.max) {
                (_, TrackSize::Length(length)) | (TrackSize::Length(length), _) => {
                    resolve(length, available.unwrap_or(Lu::ZERO))
                }
                _ => Lu::ZERO,
            };
            let once: Lu =
                repeated.iter().map(fixed).sum::<Lu>() + gap * (repeated.len() as i32 - 1).max(0);
            let others: Lu = list
                .tracks
                .iter()
                .chain(&list.trailing)
                .map(fixed)
                .sum::<Lu>()
                + gap * (list.tracks.len() + list.trailing.len()) as i32;
            let count = match available {
                Some(available) if (once + gap).0 > 0 => {
                    (((available - others + gap).0) / (once + gap).0).max(1)
                }
                _ => 1,
            };
            for _ in 0..count {
                tracks.extend(repeated.iter().copied());
            }
            tracks.extend(list.trailing.iter().copied());
        }
        tracks
    }

    fn grid_items(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        content_w: Lu,
        columns: &mut Vec<Track>,
        rows: &mut Vec<Track>,
    ) -> (Vec<GridItem>, Vec<NodeId>) {
        let (kinds, out_of_flow) = self.container_items(node);
        let explicit = |tracks: &mut Vec<Track>, areas: usize, auto: Track| {
            while tracks.len() < areas {
                tracks.push(auto);
            }
        };
        let widest = style.grid_areas.iter().map(Vec::len).max().unwrap_or(0);
        explicit(columns, widest, style.grid_auto_columns);
        explicit(rows, style.grid_areas.len(), style.grid_auto_rows);
        let column_axis = Axis::new(style, &style.grid_template_columns, columns.len(), true);
        let row_axis = Axis::new(style, &style.grid_template_rows, rows.len(), false);
        // Items flow along rows, or down columns with `grid-auto-flow: column`. Placement is the
        // same either way, with the two directions swapped: it fills the tracks across the flow,
        // whose number is set, and adds tracks along it as they are needed.
        let (by_column, dense) = style.grid_auto_flow;
        let (along_auto, across_auto) = match by_column {
            true => (style.grid_auto_columns, style.grid_auto_rows),
            false => (style.grid_auto_rows, style.grid_auto_columns),
        };
        let (along_tracks, across_tracks): (&mut Vec<Track>, &mut Vec<Track>) = match by_column {
            true => (columns, rows),
            false => (rows, columns),
        };
        if across_tracks.is_empty() {
            across_tracks.push(across_auto);
        }
        // Which cells are taken, by the track along the flow and then across it.
        let mut occupied: Vec<Vec<bool>> = Vec::new();
        let fits = |occupied: &Vec<Vec<bool>>,
                    along: usize,
                    across: usize,
                    alongs: usize,
                    acrosses: usize| {
            (along..along + alongs).all(|a| {
                (across..across + acrosses).all(|c| {
                    !occupied
                        .get(a)
                        .and_then(|line| line.get(c))
                        .copied()
                        .unwrap_or(false)
                })
            })
        };
        let mut cursor = (0usize, 0usize);
        let mut wanted = Vec::new();
        for (index, kind) in kinds.into_iter().enumerate() {
            let item_style = self.item_style(node, &kind);
            let column =
                column_axis.place(&item_style.grid_column_start, &item_style.grid_column_end);
            let row = row_axis.place(&item_style.grid_row_start, &item_style.grid_row_end);
            let (along, across) = if by_column {
                (column, row)
            } else {
                (row, column)
            };
            wanted.push((index, kind, item_style, along, across));
        }
        // Those with a place along the flow of their own go first; the others fill in around them.
        // Those placed in both directions go first, then those with a place along the flow, and
        // the others fill in around them.
        wanted.sort_by_key(|(index, _, _, along, across)| {
            let order = match (along.0, across.0) {
                (Some(_), Some(_)) => 0,
                (Some(_), None) => 1,
                _ => 2,
            };
            (order, *index)
        });
        let mut placed: Vec<(usize, GridItem)> = Vec::new();
        for (index, kind, item_style, along_place, across_place) in wanted {
            let (along_start, along_span) = along_place;
            let (across_start, across_span) = across_place;
            // Implicit tracks across the flow appear when a placement reaches past the explicit ones.
            let needed = across_start.unwrap_or(0) + across_span;
            while across_tracks.len() < needed {
                across_tracks.push(across_auto);
            }
            let count = across_tracks.len();
            let (along, across) = match (along_start, across_start) {
                (Some(along), Some(across)) => (along, across),
                (Some(along), None) => {
                    let across = (0..=count.saturating_sub(across_span))
                        .find(|&across| fits(&occupied, along, across, along_span, across_span))
                        .unwrap_or(0);
                    (along, across)
                }
                (None, Some(across)) => {
                    // Packed densely, every item looks from the start for the first room.
                    let mut along = match dense {
                        true => 0,
                        false if across < cursor.1 => cursor.0 + 1,
                        false => cursor.0,
                    };
                    while !fits(&occupied, along, across, along_span, across_span) {
                        along += 1;
                    }
                    cursor = (along, across + across_span);
                    (along, across)
                }
                (None, None) => {
                    let (mut along, mut across) = if dense { (0, 0) } else { cursor };
                    loop {
                        if across + across_span > count {
                            along += 1;
                            across = 0;
                        }
                        if fits(&occupied, along, across, along_span, across_span) {
                            break;
                        }
                        across += 1;
                    }
                    cursor = (along, across + across_span);
                    (along, across)
                }
            };
            while occupied.len() < along + along_span {
                occupied.push(vec![false; count]);
            }
            for line in &mut occupied[along..along + along_span] {
                if line.len() < count {
                    line.resize(count, false);
                }
                for cell in &mut line[across..across + across_span] {
                    *cell = true;
                }
            }
            let model = self.model(&item_style, content_w);
            let ((row, row_span), (column, column_span)) = match by_column {
                true => ((across, across_span), (along, along_span)),
                false => ((along, along_span), (across, across_span)),
            };
            let item = GridItem {
                kind,
                margin: model.margin_or_zero(),
                style: item_style,
                model,
                column: (column, column_span),
                row: (row, row_span),
                laid: None,
            };
            placed.push((index, item));
        }
        placed.sort_by_key(|(index, _)| *index);
        let items = placed.into_iter().map(|(_, item)| item).collect();
        while along_tracks.len() < occupied.len() {
            along_tracks.push(along_auto);
        }
        (items, out_of_flow)
    }

    /// Sizes tracks. `contribution` gives an item's (min-content, max-content, minimum) sizes along the axis.
    fn size_tracks(
        &self,
        tracks: &[Track],
        avail: Avail,
        gap: Lu,
        spans: &[(usize, usize)],
        contribution: &dyn Fn(usize) -> (Lu, Lu, Lu),
        stretch: bool,
    ) -> Vec<Lu> {
        let reference = match avail {
            Avail::Definite(size) => size,
            _ => Lu::ZERO,
        };
        let count = tracks.len();
        let mut base = vec![Lu::ZERO; count];
        let mut limit: Vec<Option<Lu>> = vec![None; count];
        let is_flex = |track: &Track| matches!(track.max, TrackSize::Fr(_));
        for (index, track) in tracks.iter().enumerate() {
            if let TrackSize::Length(length) = track.min {
                base[index] = resolve(length, reference);
            }
            limit[index] = match track.max {
                TrackSize::Length(length) => Some(resolve(length, reference).max(base[index])),
                _ => None,
            };
        }
        let fixed_max = |track: &Track| {
            matches!(
                (track.min, track.max),
                (TrackSize::Length(_), TrackSize::Length(_))
            )
        };

        // Items spanning one track first, then wider spans.
        let mut order: Vec<usize> = (0..spans.len()).collect();
        order.sort_by_key(|&item| spans[item].1);
        let mut grown: Vec<Lu> = base.clone();
        // Whether a track's growth limit has been set, by a length or by its items; until then
        // it may grow without end.
        let mut capped: Vec<bool> = limit.iter().map(Option::is_some).collect();
        for &item in &order {
            let (start, span) = spans[item];
            let range = start..(start + span).min(count);
            if range.is_empty() || tracks[range.clone()].iter().all(fixed_max) {
                continue;
            }
            let (min_content, max_content, minimum) = contribution(item);
            let gaps = gap * (span as i32 - 1);
            if span > 1 && tracks[range.clone()].iter().any(is_flex) {
                continue;
            }
            // Base sizes.
            let intrinsic: Vec<usize> = range
                .clone()
                .filter(|&index| !matches!(tracks[index].min, TrackSize::Length(_)))
                .collect();
            if !intrinsic.is_empty() {
                let wanted = match tracks[intrinsic[0]].min {
                    TrackSize::MaxContent => max_content,
                    TrackSize::MinContent => min_content,
                    _ => minimum,
                };
                let current: Lu = range.clone().map(|index| base[index]).sum::<Lu>() + gaps;
                let mut extra = wanted - current;
                // An item across several tracks shares what it needs among them equally, each up
                // to as far as its own items would have it grow, and only past that when all are.
                if span > 1 && extra.0 > 0 {
                    let cap = |index: usize| match limit[index] {
                        Some(length) => Some(length),
                        None => capped[index].then_some(grown[index]),
                    };
                    let mut open: Vec<usize> = intrinsic
                        .iter()
                        .copied()
                        .filter(|&index| cap(index).is_none_or(|cap| cap > base[index]))
                        .collect();
                    while extra.0 > 0 && !open.is_empty() {
                        let share = (extra / open.len() as i32).max(Lu(1));
                        let mut next = Vec::new();
                        for &index in &open {
                            let room = cap(index).map_or(extra, |cap| cap - base[index]);
                            let given = share.min(room).min(extra);
                            base[index] += given;
                            extra -= given;
                            if room > given {
                                next.push(index);
                            }
                        }
                        open = next;
                    }
                }
                if extra.0 > 0 {
                    let share = extra / intrinsic.len() as i32;
                    let mut remainder = extra - share * intrinsic.len() as i32;
                    for &index in &intrinsic {
                        base[index] += share + remainder;
                        remainder = Lu::ZERO;
                    }
                }
            }
            // Growth limits.
            let growable: Vec<usize> = range
                .clone()
                .filter(|&index| {
                    matches!(
                        tracks[index].max,
                        TrackSize::Auto | TrackSize::MaxContent | TrackSize::MinContent
                    )
                })
                .collect();
            if !growable.is_empty() {
                let wanted = match tracks[growable[0]].max {
                    TrackSize::MinContent => min_content,
                    _ => max_content,
                };
                let current: Lu = range
                    .clone()
                    .map(|index| grown[index].max(base[index]))
                    .sum::<Lu>()
                    + gaps;
                let extra = wanted - current;
                // Across several tracks, those whose items have already set how far they grow
                // keep to it, and the others take the extra; if there are none, all share it.
                let unset: Vec<usize> = growable
                    .iter()
                    .copied()
                    .filter(|&index| span > 1 && !capped[index])
                    .collect();
                let takers = if unset.is_empty() { &growable } else { &unset };
                let share = if extra.0 > 0 {
                    extra / takers.len() as i32
                } else {
                    Lu::ZERO
                };
                for &index in &growable {
                    grown[index] = grown[index].max(base[index]);
                    capped[index] = true;
                }
                for &index in takers {
                    grown[index] += share;
                }
            }
        }
        for index in 0..count {
            grown[index] = grown[index].max(base[index]);
            if let Some(limit) = limit[index] {
                grown[index] = limit.max(base[index]);
            }
        }

        let total_gap = gap * (count as i32 - 1).max(0);
        match avail {
            Avail::MinContent => {
                return base;
            }
            Avail::MaxContent => {
                let mut sizes = grown;
                // Flexible tracks hold their items' max-content sizes at a common ratio.
                let mut fraction = 0.0f32;
                for (item, &(start, span)) in spans.iter().enumerate() {
                    let range = start..(start + span).min(count);
                    let flex: f32 = tracks[range.clone()]
                        .iter()
                        .map(|track| match track.max {
                            TrackSize::Fr(fr) => fr,
                            _ => 0.0,
                        })
                        .sum();
                    if flex > 0.0 {
                        // The gaps between the tracks an item crosses are space it already has.
                        let gaps = gap * (range.len() as i32 - 1).max(0);
                        let fixed: Lu = gaps
                            + range
                                .filter(|&index| !is_flex(&tracks[index]))
                                .map(|index| sizes[index])
                                .sum::<Lu>();
                        fraction =
                            fraction.max((contribution(item).1 - fixed).to_f32() / flex.max(1.0));
                    }
                }
                for (index, track) in tracks.iter().enumerate() {
                    if let TrackSize::Fr(fr) = track.max {
                        sizes[index] = sizes[index].max(Lu::from_f32(fraction * fr));
                    }
                }
                return sizes;
            }
            Avail::Definite(_) => {}
        }

        // Maximise: hand free space to tracks that can still grow.
        let mut sizes = base.clone();
        let mut free = reference - total_gap - sizes.iter().copied().sum::<Lu>();
        if free.0 > 0 {
            let mut open: Vec<usize> = (0..count)
                .filter(|&index| !is_flex(&tracks[index]) && grown[index] > sizes[index])
                .collect();
            while free.0 > 0 && !open.is_empty() {
                let share = free / open.len() as i32;
                if share.0 == 0 {
                    break;
                }
                let mut next = Vec::new();
                for &index in &open {
                    let room = grown[index] - sizes[index];
                    let given = share.min(room);
                    sizes[index] += given;
                    free -= given;
                    if room > share {
                        next.push(index);
                    }
                }
                if next.len() == open.len() {
                    break;
                }
                open = next;
            }
        }

        // Flexible tracks share what is left.
        let flexible: Vec<usize> = (0..count)
            .filter(|&index| is_flex(&tracks[index]))
            .collect();
        if !flexible.is_empty() {
            let mut inflexible = vec![false; count];
            loop {
                let fixed: Lu = (0..count)
                    .filter(|&index| !is_flex(&tracks[index]) || inflexible[index])
                    .map(|index| sizes[index])
                    .sum();
                let factor: f32 = flexible
                    .iter()
                    .filter(|&&index| !inflexible[index])
                    .map(|&index| match tracks[index].max {
                        TrackSize::Fr(fr) => fr,
                        _ => 0.0,
                    })
                    .sum();
                let space = (reference - total_gap - fixed).clamp_min_zero();
                let fraction = space.to_f32() / factor.max(1.0);
                let mut changed = false;
                for &index in &flexible {
                    let TrackSize::Fr(fr) = tracks[index].max else {
                        continue;
                    };
                    if !inflexible[index] && fraction * fr < base[index].to_f32() {
                        inflexible[index] = true;
                        sizes[index] = base[index];
                        changed = true;
                    }
                }
                if changed {
                    continue;
                }
                // Sizes come from running totals, so rounding never accumulates.
                let mut running = 0.0f64;
                let mut previous = Lu::ZERO;
                for &index in &flexible {
                    let TrackSize::Fr(fr) = tracks[index].max else {
                        continue;
                    };
                    if inflexible[index] {
                        continue;
                    }
                    running += f64::from(fraction) * f64::from(fr);
                    let edge = Lu((running * 64.0 + 1e-6).floor() as i32);
                    sizes[index] = edge - previous;
                    previous = edge;
                }
                break;
            }
        } else if stretch {
            let free = reference - total_gap - sizes.iter().copied().sum::<Lu>();
            let auto: Vec<usize> = (0..count)
                .filter(|&index| tracks[index].max == TrackSize::Auto)
                .collect();
            if free.0 > 0 && !auto.is_empty() {
                let share = free / auto.len() as i32;
                for &index in &auto {
                    sizes[index] += share;
                }
            }
        }
        sizes
    }

    fn column_contribution(&self, node: NodeId, item: &GridItem) -> (Lu, Lu, Lu) {
        let (min, max) = self.item_min_max(node, &item.kind);
        let margin = item.margin.horizontal();
        let minimum = if item.style.overflow_x.clips() {
            item.model.pb_w()
        } else {
            match self.border_box_size(item.style.min_width, &item.style, None, item.model.pb_w()) {
                Some(explicit) => explicit,
                None => min,
            }
        };
        (min + margin, max + margin, minimum + margin)
    }

    pub(crate) fn grid_min_max(&self, node: NodeId, style: &ComputedStyle) -> (Lu, Lu) {
        let gap = resolve(style.column_gap, Lu::ZERO);
        let mut columns = self.explicit_tracks(&style.grid_template_columns, None, gap);
        let mut rows = Vec::new();
        let (items, _) = self.grid_items(node, style, Lu::ZERO, &mut columns, &mut rows);
        let spans: Vec<(usize, usize)> = items.iter().map(|item| item.column).collect();
        let contribution = |index: usize| self.column_contribution(node, &items[index]);
        let total = |avail: Avail| {
            let sizes = self.size_tracks(&columns, avail, gap, &spans, &contribution, false);
            sizes.iter().copied().sum::<Lu>() + gap * (columns.len() as i32 - 1).max(0)
        };
        (total(Avail::MinContent), total(Avail::MaxContent))
    }

    /// Lays out a grid container's items into `frag` and returns the content height.
    pub(crate) fn layout_grid(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content_w: Lu,
        content_h: Option<Lu>,
        min_content_h: Option<Lu>,
        model: &Model,
    ) -> Lu {
        let style = Rc::clone(&frag.style);
        let origin = (
            model.border.left + model.padding.left,
            model.border.top + model.padding.top,
        );
        let column_gap = resolve(style.column_gap, content_w);
        let row_gap = resolve(style.row_gap, content_h.unwrap_or(Lu::ZERO));
        let mut columns =
            self.explicit_tracks(&style.grid_template_columns, Some(content_w), column_gap);
        let mut rows = self.explicit_tracks(&style.grid_template_rows, content_h, row_gap);
        let (mut items, out_of_flow) =
            self.grid_items(node, &style, content_w, &mut columns, &mut rows);

        // Columns.
        let spans: Vec<(usize, usize)> = items.iter().map(|item| item.column).collect();
        let column_sizes = {
            let contribution = |index: usize| self.column_contribution(node, &items[index]);
            let stretch = matches!(style.justify_content, Align::Normal | Align::Stretch);
            self.size_tracks(
                &columns,
                Avail::Definite(content_w),
                column_gap,
                &spans,
                &contribution,
                stretch,
            )
        };
        let mut column_start = Vec::with_capacity(column_sizes.len());
        let mut x = Lu::ZERO;
        for size in &column_sizes {
            column_start.push(x);
            x += *size + column_gap;
        }
        let grid_w = (x - column_gap).clamp_min_zero();
        let justify_offset = match style.justify_content {
            Align::Center => (content_w - grid_w) / 2,
            Align::End => content_w - grid_w,
            _ => Lu::ZERO,
        };

        let justify_of = |item_style: &ComputedStyle| match item_style.justify_self {
            Align::Auto => match style.justify_items {
                Align::Normal | Align::Auto => Align::Stretch,
                other => other,
            },
            Align::Normal => Align::Stretch,
            other => other,
        };
        let align_of = |item_style: &ComputedStyle| match item_style.align_self {
            Align::Auto => match style.align_items {
                Align::Normal | Align::Auto => Align::Stretch,
                other => other,
            },
            Align::Normal => Align::Stretch,
            other => other,
        };
        let cell_w = |item: &GridItem| {
            let end = (item.column.0 + item.column.1).min(column_sizes.len());
            column_sizes[item.column.0.min(end)..end]
                .iter()
                .copied()
                .sum::<Lu>()
                + column_gap * (item.column.1 as i32 - 1).max(0)
        };
        let item_space = |item: &GridItem, force_h: Option<Lu>, pct_h: Option<Lu>| {
            let area = cell_w(item);
            let stretch = justify_of(&item.style) == Align::Stretch
                && item.style.width == Size::Auto
                && item.model.margin[1].is_some()
                && item.model.margin[3].is_some();
            Space {
                avail_w: area,
                pct_h,
                force_w: stretch.then(|| {
                    let width = (area - item.margin.horizontal()).clamp_min_zero();
                    match &item.kind {
                        ItemKind::Node(child) => {
                            self.clamp_w(*child, &item.style, &item.model, width, area)
                        }
                        ItemKind::Anonymous(..) => width,
                    }
                }),
                force_h,
                shrink: true,
            }
        };

        // Rows, from the heights the items take at their column widths.
        let mut heights = Vec::with_capacity(items.len());
        for item in &mut items {
            let laid =
                self.layout_item(node, &item.kind, &item.style, &item_space(item, None, None));
            heights.push(laid.frag.rect.h + laid.margin.vertical().max(item.margin.vertical()));
            item.laid = Some(laid);
        }
        let row_spans: Vec<(usize, usize)> = items.iter().map(|item| item.row).collect();
        let row_sizes = {
            let contribution = |index: usize| (heights[index], heights[index], heights[index]);
            let avail = match content_h.or(min_content_h.filter(|_| false)) {
                Some(height) => Avail::Definite(height),
                None => Avail::MaxContent,
            };
            let stretch = matches!(style.align_content, Align::Normal | Align::Stretch);
            let mut sizes =
                self.size_tracks(&rows, avail, row_gap, &row_spans, &contribution, stretch);
            // An indefinite height that is bounded below still lets auto rows stretch.
            if content_h.is_none()
                && let Some(min) = min_content_h
            {
                let total: Lu =
                    sizes.iter().copied().sum::<Lu>() + row_gap * (sizes.len() as i32 - 1).max(0);
                let auto: Vec<usize> = (0..rows.len())
                    .filter(|&index| rows[index].max == TrackSize::Auto)
                    .collect();
                if min > total && stretch && !auto.is_empty() {
                    let share = (min - total) / auto.len() as i32;
                    for index in auto {
                        sizes[index] += share;
                    }
                }
            }
            sizes
        };
        let mut row_start = Vec::with_capacity(row_sizes.len());
        let mut y = Lu::ZERO;
        for size in &row_sizes {
            row_start.push(y);
            y += *size + row_gap;
        }
        let grid_h = (y - row_gap).clamp_min_zero();
        let used_h = content_h.unwrap_or(grid_h.max(min_content_h.unwrap_or(Lu::ZERO)));
        let align_offset = match style.align_content {
            Align::Center => (used_h - grid_h) / 2,
            Align::End => used_h - grid_h,
            _ => Lu::ZERO,
        };

        for mut item in items {
            let area_w = cell_w(&item);
            let row_end = (item.row.0 + item.row.1).min(row_sizes.len());
            let area_h = row_sizes[item.row.0.min(row_end)..row_end]
                .iter()
                .copied()
                .sum::<Lu>()
                + row_gap * (item.row.1 as i32 - 1).max(0);
            let align = align_of(&item.style);
            let stretch_h = align == Align::Stretch
                && item.style.height == Size::Auto
                && item.model.margin[0].is_some()
                && item.model.margin[2].is_some();
            let target_h = stretch_h.then(|| {
                let height = (area_h - item.margin.vertical()).clamp_min_zero();
                self.clamp_h(&item.style, &item.model, height, Some(area_h))
            });
            let current = item.laid.as_ref().map(|laid| laid.frag.rect.h);
            if target_h.is_some() && target_h != current
                || item.style.height.length().is_some_and(|l| l.has_percent())
            {
                item.laid = Some(self.layout_item(
                    node,
                    &item.kind,
                    &item.style,
                    &item_space(&item, target_h, Some(area_h)),
                ));
            }
            let Some(laid) = item.laid else {
                continue;
            };
            let spare_w = area_w - laid.frag.rect.w - item.margin.horizontal();
            let dx = match (
                item.model.margin[3].is_none(),
                item.model.margin[1].is_none(),
            ) {
                (true, true) => spare_w.clamp_min_zero() / 2,
                (true, false) => spare_w.clamp_min_zero(),
                (false, true) => Lu::ZERO,
                (false, false) => match justify_of(&item.style) {
                    Align::Center => spare_w / 2,
                    Align::End => spare_w,
                    _ => Lu::ZERO,
                },
            };
            let spare_h = area_h - laid.frag.rect.h - item.margin.vertical();
            let dy = match (
                item.model.margin[0].is_none(),
                item.model.margin[2].is_none(),
            ) {
                (true, true) => spare_h.clamp_min_zero() / 2,
                (true, false) => spare_h.clamp_min_zero(),
                (false, true) => Lu::ZERO,
                (false, false) => match align {
                    Align::Center => spare_h / 2,
                    Align::End => spare_h,
                    _ => Lu::ZERO,
                },
            };
            let x = origin.0
                + justify_offset
                + column_start.get(item.column.0).copied().unwrap_or(Lu::ZERO)
                + item.margin.left
                + dx;
            let y = origin.1
                + align_offset
                + row_start.get(item.row.0).copied().unwrap_or(Lu::ZERO)
                + item.margin.top
                + dy;
            let baseline = laid.frag.first_baseline.unwrap_or(laid.frag.rect.h);
            frag.first_baseline.get_or_insert(y + baseline);
            self.adopt(frag, laid.frag, x, y);
        }
        for child in out_of_flow {
            frag.pending.push(Pending {
                node: child,
                static_x: origin.0,
                static_y: origin.1,
                center_x: None,
                center_y: None,
            });
        }
        frag.content_size = (grid_w, grid_h);
        grid_h
    }
}
