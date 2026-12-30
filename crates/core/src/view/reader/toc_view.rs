use crate::color::{Color, BLACK, GRAY10, WHITE};
use crate::context::Context;
use crate::device::CURRENT_DEVICE;
use crate::document::{Document, Location, TocEntry};
use crate::font::{font_from_style, Fonts, NORMAL_STYLE};
use crate::framebuffer::{Framebuffer, UpdateMode};
use crate::geom::{CycleDir, Dir, Point, Rectangle};
use crate::gesture::GestureEvent;
use crate::input::{ButtonCode, ButtonStatus, DeviceEvent, FingerStatus};
use crate::unit::scale_by_dpi;
use crate::view::icon::ICONS_PIXMAPS;
use crate::view::page_label::location_label;
use crate::view::{Bus, Event, Hub, Id, RenderData, RenderQueue, View, ViewId, ID_FEEDER};
use fxhash::FxHashSet;
use std::cell::Cell;
use std::sync::{Mutex, Weak};

pub(super) enum Numbers {
    None,
    Pages,
    Locations(Weak<Mutex<Box<dyn Document>>>),
}

struct Row {
    title: String,
    location: Location,
    label: Option<String>,
    index: usize,
    depth: usize,
    parent: Option<usize>,
    has_children: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Close,
    Previous,
    Next,
    CollapseAll,
    ExpandAll,
    Toggle(usize),
    Link(usize),
}

fn flatten(entries: &[TocEntry], depth: usize, parent: Option<usize>, rows: &mut Vec<Row>) {
    for entry in entries {
        let index = rows.len();
        rows.push(Row {
            title: entry.title.clone(),
            location: entry.location.clone(),
            label: None,
            index: entry.index,
            depth,
            parent,
            has_children: !entry.children.is_empty(),
        });
        flatten(&entry.children, depth + 1, Some(index), rows);
    }
}

pub struct TocView {
    id: Id,
    rect: Rectangle,
    children: Vec<Box<dyn View>>,
    rows: Vec<Row>,
    visible: Vec<usize>,
    expanded: FxHashSet<usize>,
    page: usize,
    current_index: usize,
    numbers: Numbers,
    pressed: Option<Pressed>,
    held_buttons: FxHashSet<ButtonCode>,
    footer_controls: Cell<Option<(Rectangle, Rectangle)>>,
}

impl TocView {
    pub fn new(
        rect: Rectangle,
        entries: &[TocEntry],
        current_index: usize,
        numbers: Numbers,
    ) -> Self {
        let mut rows = Vec::new();
        flatten(entries, 0, None, &mut rows);
        let mut toc = Self {
            id: ID_FEEDER.next(),
            rect,
            children: Vec::new(),
            rows,
            visible: Vec::new(),
            expanded: FxHashSet::default(),
            page: 0,
            current_index,
            numbers,
            pressed: None,
            held_buttons: FxHashSet::default(),
            footer_controls: Cell::new(None),
        };
        if let Some(mut current) = toc.rows.iter().position(|row| row.index == current_index) {
            while let Some(parent) = toc.rows[current].parent {
                toc.expanded.insert(parent);
                current = parent;
            }
        }
        toc.rebuild();
        toc.focus_current();
        toc.prepare_labels();
        toc
    }

    fn header_height(&self) -> i32 {
        scale_by_dpi(115.0, CURRENT_DEVICE.dpi) as i32
    }
    fn footer_height(&self) -> i32 {
        scale_by_dpi(110.0, CURRENT_DEVICE.dpi) as i32
    }
    fn row_height(&self) -> i32 {
        scale_by_dpi(105.0, CURRENT_DEVICE.dpi) as i32
    }
    fn toggle_width(&self) -> i32 {
        scale_by_dpi(110.0, CURRENT_DEVICE.dpi) as i32
    }
    fn row_indent(&self, row: &Row) -> i32 {
        scale_by_dpi(28.0, CURRENT_DEVICE.dpi) as i32 * row.depth.min(6) as i32
    }
    // Resolve only the current screen. In an EPUB, an uncached fragment
    // can require reading one XHTML file. Keep the original link for taps.
    fn prepare_labels(&mut self) {
        let doc = match &self.numbers {
            Numbers::None => return,
            Numbers::Pages => None,
            Numbers::Locations(weak) => {
                let Some(doc) = weak.upgrade() else { return };
                Some(doc)
            }
        };
        let mut doc = doc.as_ref().map(|d| d.lock().unwrap());
        let size = self.page_size();
        for &index in self.visible.iter().skip(self.page * size).take(size) {
            let row = &mut self.rows[index];
            if row.label.is_some() {
                continue;
            }
            row.label = if let Some(doc) = &mut doc {
                doc.toc_offset(&row.location).map(location_label)
            } else if let Location::Exact(page) = row.location {
                page.checked_add(1).map(|n| n.to_string())
            } else {
                None
            };
        }
    }
    fn footer_control_rects(
        &self,
        collapse_width: i32,
        expand_width: i32,
        page_width: i32,
    ) -> (Rectangle, Rectangle, Rectangle) {
        let top = self.rect.max.y - self.footer_height();
        let small_gap = scale_by_dpi(16.0, CURRENT_DEVICE.dpi) as i32;
        let wide_gap = expand_width;
        let total_width = collapse_width + small_gap + expand_width + wide_gap + page_width;
        let collapse_left = self.rect.center().x - total_width / 2;
        let expand_left = collapse_left + collapse_width + small_gap;
        let page_left = expand_left + expand_width + wide_gap;
        (
            rect![
                collapse_left,
                top,
                collapse_left + collapse_width,
                self.rect.max.y
            ],
            rect![
                expand_left,
                top,
                expand_left + expand_width,
                self.rect.max.y
            ],
            rect![page_left, top, page_left + page_width, self.rect.max.y],
        )
    }
    fn button_target(code: ButtonCode) -> Option<Pressed> {
        match code {
            ButtonCode::Backward => Some(Pressed::Previous),
            ButtonCode::Forward => Some(Pressed::Next),
            _ => None,
        }
    }
    fn page_size(&self) -> usize {
        ((self.rect.height() as i32 - self.header_height() - self.footer_height())
            / self.row_height().max(1))
        .max(1) as usize
    }
    fn pages_count(&self) -> usize {
        self.visible.len().max(1).div_ceil(self.page_size())
    }
    fn rebuild(&mut self) {
        let mut shown = Vec::with_capacity(self.rows.len());
        self.visible.clear();
        for (index, row) in self.rows.iter().enumerate() {
            let visible = row.parent.map_or(true, |parent| {
                shown[parent] && self.expanded.contains(&parent)
            });
            shown.push(visible);
            if visible {
                self.visible.push(index);
            }
        }
        self.page = self.page.min(self.pages_count() - 1);
    }
    fn refresh(&mut self, rq: &mut RenderQueue) {
        self.prepare_labels();
        rq.add(RenderData::new(self.id, self.rect, UpdateMode::Gui));
    }
    fn footer_action(&mut self, target: Pressed, held: bool) {
        match target {
            Pressed::Previous => self.page = if held { 0 } else { self.page.saturating_sub(1) },
            Pressed::CollapseAll => {
                self.expanded.clear();
                self.rebuild();
                self.focus_current();
            }
            Pressed::ExpandAll => {
                self.expanded = self
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, row)| row.has_children.then_some(i))
                    .collect();
                self.rebuild();
                self.focus_current();
            }
            Pressed::Next => {
                self.page = if held {
                    self.pages_count() - 1
                } else {
                    (self.page + 1).min(self.pages_count() - 1)
                }
            }
            _ => (),
        }
    }

    fn highlighted_row(&self) -> Option<usize> {
        let mut row = self
            .rows
            .iter()
            .position(|row| row.index == self.current_index)?;
        while !self.visible.contains(&row) {
            row = self.rows[row].parent?;
        }
        Some(row)
    }
    fn focus_current(&mut self) {
        if let Some(row) = self.highlighted_row() {
            if let Some(position) = self.visible.iter().position(|&visible| visible == row) {
                self.page = position / self.page_size();
            }
        }
    }

    fn target_at(&self, point: Point) -> Option<Pressed> {
        if !self.rect.includes(point) {
            return None;
        }
        let header = self.header_height();
        let footer = self.footer_height();
        if point.y < self.rect.min.y + header {
            return (point.x >= self.rect.max.x - header).then_some(Pressed::Close);
        }
        if point.y >= self.rect.max.y - footer {
            let side = footer;
            let relative = point.x - self.rect.min.x;
            if relative < side {
                return (self.page > 0).then_some(Pressed::Previous);
            }
            if relative >= self.rect.width() as i32 - side {
                return (self.page + 1 < self.pages_count()).then_some(Pressed::Next);
            }
            return self.footer_controls.get().and_then(|(collapse, expand)| {
                if collapse.includes(point) {
                    Some(Pressed::CollapseAll)
                } else if expand.includes(point) {
                    Some(Pressed::ExpandAll)
                } else {
                    None
                }
            });
        }
        let row_on_page = ((point.y - self.rect.min.y - header) / self.row_height()) as usize;
        let row_index = *self
            .visible
            .get(self.page * self.page_size() + row_on_page)?;
        let row = &self.rows[row_index];
        let toggle_end = self.rect.min.x + self.row_indent(row) + self.toggle_width();
        if row.has_children && point.x < toggle_end {
            Some(Pressed::Toggle(row_index))
        } else {
            Some(Pressed::Link(row_index))
        }
    }

    fn target_rect(&self, target: Pressed) -> Rectangle {
        let footer = self.footer_height();
        let top = self.rect.max.y - footer;
        match target {
            Pressed::Close => rect![
                self.rect.max.x - self.header_height(),
                self.rect.min.y,
                self.rect.max.x,
                self.rect.min.y + self.header_height()
            ],
            Pressed::Previous => rect![
                self.rect.min.x,
                top,
                self.rect.min.x + footer,
                self.rect.max.y
            ],
            Pressed::Next => rect![
                self.rect.max.x - footer,
                top,
                self.rect.max.x,
                self.rect.max.y
            ],
            Pressed::CollapseAll => self.footer_controls.get().unwrap().0,
            Pressed::ExpandAll => self.footer_controls.get().unwrap().1,
            Pressed::Toggle(row) | Pressed::Link(row) => {
                let position = self
                    .visible
                    .iter()
                    .position(|&entry| entry == row)
                    .unwrap_or(0);
                let row_top = self.rect.min.y
                    + self.header_height()
                    + (position % self.page_size()) as i32 * self.row_height();
                if matches!(target, Pressed::Toggle(_)) {
                    let indent = self.row_indent(&self.rows[row]);
                    rect![
                        self.rect.min.x + indent,
                        row_top,
                        self.rect.min.x + indent + self.toggle_width(),
                        row_top + self.row_height()
                    ]
                } else {
                    rect![
                        self.rect.min.x,
                        row_top,
                        self.rect.max.x,
                        row_top + self.row_height()
                    ]
                }
            }
        }
    }
}

impl View for TocView {
    fn handle_event(
        &mut self,
        evt: &Event,
        _hub: &Hub,
        bus: &mut Bus,
        rq: &mut RenderQueue,
        _context: &mut Context,
    ) -> bool {
        match evt {
            Event::Gesture(GestureEvent::HoldButtonShort(code)) => {
                if let Some(target) = Self::button_target(*code) {
                    self.held_buttons.insert(*code);
                    self.footer_action(target, true);
                    self.refresh(rq);
                    true
                } else {
                    false
                }
            }
            Event::Device(DeviceEvent::Button { code, status, .. }) => {
                if let Some(target) = Self::button_target(*code) {
                    if *status == ButtonStatus::Released && !self.held_buttons.remove(code) {
                        self.footer_action(target, false);
                        self.refresh(rq);
                    }
                    true
                } else {
                    false
                }
            }
            Event::Device(DeviceEvent::Finger {
                status, position, ..
            }) => match status {
                FingerStatus::Down if self.rect.includes(*position) => {
                    self.pressed = self.target_at(*position);
                    if let Some(target) = self.pressed {
                        rq.add(RenderData::new(
                            self.id,
                            self.target_rect(target),
                            UpdateMode::Fast,
                        ));
                    }
                    true
                }
                FingerStatus::Up if self.pressed.is_some() => {
                    let target = self.pressed.take().unwrap();
                    rq.add(RenderData::new(
                        self.id,
                        self.target_rect(target),
                        UpdateMode::Gui,
                    ));
                    true
                }
                _ => self.rect.includes(*position),
            },
            Event::Back => {
                bus.push_back(Event::Close(ViewId::TableOfContents));
                true
            }
            Event::Page(dir) | Event::Chapter(dir) => {
                self.page = match dir {
                    CycleDir::Previous => self.page.saturating_sub(1),
                    CycleDir::Next => (self.page + 1).min(self.pages_count() - 1),
                };
                self.refresh(rq);
                true
            }
            Event::Gesture(GestureEvent::Swipe { dir, start, .. })
                if self.rect.includes(*start) =>
            {
                match dir {
                    Dir::West => self.page = (self.page + 1).min(self.pages_count() - 1),
                    Dir::East => self.page = self.page.saturating_sub(1),
                    _ => (),
                }
                self.refresh(rq);
                true
            }
            Event::Gesture(GestureEvent::Tap(point))
            | Event::Gesture(GestureEvent::HoldFingerShort(point, ..))
            | Event::Gesture(GestureEvent::HoldFingerLong(point, ..))
                if self.rect.includes(*point) =>
            {
                match self.target_at(*point) {
                    Some(Pressed::Close) => bus.push_back(Event::Close(ViewId::TableOfContents)),
                    Some(
                        target @ (Pressed::Previous
                        | Pressed::Next
                        | Pressed::CollapseAll
                        | Pressed::ExpandAll),
                    ) => {
                        let held = !matches!(evt, Event::Gesture(GestureEvent::Tap(_)));
                        self.footer_action(target, held);
                        self.refresh(rq);
                    }
                    Some(Pressed::Toggle(row)) => {
                        if !self.expanded.insert(row) {
                            self.expanded.remove(&row);
                        }
                        self.rebuild();
                        self.refresh(rq);
                    }
                    Some(Pressed::Link(row)) => {
                        bus.push_back(Event::Close(ViewId::TableOfContents));
                        bus.push_back(Event::GoToLocation(self.rows[row].location.clone()));
                    }
                    None => (),
                }
                true
            }
            Event::Gesture(GestureEvent::Rotate { .. }) => false,
            Event::Gesture(_) => true,
            _ => false,
        }
    }

    fn render(&self, fb: &mut dyn Framebuffer, _rect: Rectangle, fonts: &mut Fonts) {
        let font = font_from_style(fonts, &NORMAL_STYLE, CURRENT_DEVICE.dpi);
        let pad = scale_by_dpi(24.0, CURRENT_DEVICE.dpi) as i32;
        let header = self.header_height();
        let footer = self.footer_height();
        let row_height = self.row_height();
        fb.draw_rectangle(&self.rect, WHITE);
        let xheight = font.x_heights.0 as i32;
        let baseline = |top: i32, height: i32| top + (height + xheight) / 2;
        let mut draw = |fb: &mut dyn Framebuffer,
                        label: &str,
                        x: i32,
                        top: i32,
                        height: i32,
                        width: i32,
                        color: Color| {
            let plan = font.plan(label, Some(width.max(1)), None);
            font.render(fb, color, &plan, pt!(x, baseline(top, height)));
        };
        draw(
            fb,
            "Table of Contents",
            self.rect.min.x + pad,
            self.rect.min.y,
            header,
            self.rect.width() as i32 - header - pad,
            BLACK,
        );
        drop(draw);
        let draw_icon = |fb: &mut dyn Framebuffer, name: &str, rect: Rectangle, pressed: bool| {
            if pressed {
                fb.draw_rectangle(&rect, BLACK);
            }
            let pixmap = ICONS_PIXMAPS.get(name).unwrap();
            let pt = pt!(
                rect.center().x - pixmap.width as i32 / 2,
                rect.center().y - pixmap.height as i32 / 2
            );
            fb.draw_blended_pixmap(pixmap, pt, if pressed { WHITE } else { BLACK });
        };
        draw_icon(
            fb,
            "close-small",
            rect![
                self.rect.max.x - header,
                self.rect.min.y,
                self.rect.max.x,
                self.rect.min.y + header
            ],
            self.pressed == Some(Pressed::Close),
        );
        fb.draw_rectangle(
            &rect![
                self.rect.min.x,
                self.rect.min.y + header - 1,
                self.rect.max.x,
                self.rect.min.y + header
            ],
            GRAY10,
        );
        let highlighted = self.highlighted_row();
        for (slot, &row_index) in self
            .visible
            .iter()
            .skip(self.page * self.page_size())
            .take(self.page_size())
            .enumerate()
        {
            let row = &self.rows[row_index];
            let top = self.rect.min.y + header + slot as i32 * row_height;
            if Some(row_index) == highlighted {
                fb.draw_rectangle(
                    &rect![self.rect.min.x, top, self.rect.max.x, top + row_height],
                    GRAY10,
                );
            }
            let pressed_link = self.pressed == Some(Pressed::Link(row_index));
            let pressed_toggle = self.pressed == Some(Pressed::Toggle(row_index));
            if pressed_link {
                fb.draw_rectangle(
                    &rect![self.rect.min.x, top, self.rect.max.x, top + row_height],
                    BLACK,
                );
            }
            let indent = self.row_indent(row);
            if row.has_children {
                if pressed_toggle {
                    fb.draw_rectangle(&self.target_rect(Pressed::Toggle(row_index)), BLACK);
                }
                let side = scale_by_dpi(36.0, CURRENT_DEVICE.dpi) as i32;
                let stroke = scale_by_dpi(5.0, CURRENT_DEVICE.dpi).max(2.0) as i32;
                let cx = self.rect.min.x + indent + self.toggle_width() / 2;
                let cy = top + row_height / 2;
                let ink = if pressed_toggle || pressed_link {
                    WHITE
                } else {
                    BLACK
                };
                fb.draw_rectangle(
                    &rect![
                        cx - side / 2,
                        cy - stroke / 2,
                        cx + (side + 1) / 2,
                        cy + (stroke + 1) / 2
                    ],
                    ink,
                );
                if !self.expanded.contains(&row_index) {
                    fb.draw_rectangle(
                        &rect![
                            cx - stroke / 2,
                            cy - side / 2,
                            cx + (stroke + 1) / 2,
                            cy + (side + 1) / 2
                        ],
                        ink,
                    );
                }
            }
            let title_x = self.rect.min.x
                + indent
                + self.toggle_width()
                + scale_by_dpi(18.0, CURRENT_DEVICE.dpi) as i32;
            let page_plan = row.label.as_ref().map(|label| font.plan(label, None, None));
            let page_space = page_plan.as_ref().map_or(0, |plan| {
                plan.width + scale_by_dpi(24.0, CURRENT_DEVICE.dpi) as i32
            });
            let title_plan = font.plan(
                &row.title,
                Some((self.rect.max.x - title_x - pad - page_space).max(1)),
                None,
            );
            font.render(
                fb,
                if pressed_link { WHITE } else { BLACK },
                &title_plan,
                pt!(title_x, baseline(top, row_height)),
            );
            if let Some(plan) = page_plan {
                font.render(
                    fb,
                    if pressed_link { WHITE } else { BLACK },
                    &plan,
                    pt!(
                        self.rect.max.x - pad - plan.width,
                        baseline(top, row_height)
                    ),
                );
            }
            fb.draw_rectangle(
                &rect![
                    self.rect.min.x,
                    top + row_height - 1,
                    self.rect.max.x,
                    top + row_height
                ],
                GRAY10,
            );
        }
        let top = self.rect.max.y - footer;
        if self.page > 0 {
            draw_icon(
                fb,
                "arrow-left",
                rect![
                    self.rect.min.x,
                    top,
                    self.rect.min.x + footer,
                    self.rect.max.y
                ],
                self.pressed == Some(Pressed::Previous),
            );
        }
        if self.page + 1 < self.pages_count() {
            draw_icon(
                fb,
                "arrow-right",
                rect![
                    self.rect.max.x - footer,
                    top,
                    self.rect.max.x,
                    self.rect.max.y
                ],
                self.pressed == Some(Pressed::Next),
            );
        }
        let labels = [
            "- All".to_string(),
            "All +".to_string(),
            format!("Page {} of {}", self.page + 1, self.pages_count()),
        ];
        let plans = labels
            .iter()
            .map(|label| font.plan(label, None, None))
            .collect::<Vec<_>>();
        let button_pad = scale_by_dpi(18.0, CURRENT_DEVICE.dpi) as i32;
        let (collapse, expand, page) = self.footer_control_rects(
            plans[0].width + 2 * button_pad,
            plans[1].width + 2 * button_pad,
            plans[2].width,
        );
        self.footer_controls.set(Some((collapse, expand)));
        for (slot, rect) in [collapse, expand, page].iter().enumerate() {
            let pressed = match slot {
                0 => self.pressed == Some(Pressed::CollapseAll),
                1 => self.pressed == Some(Pressed::ExpandAll),
                _ => false,
            };
            if pressed {
                fb.draw_rectangle(rect, BLACK);
            }
            let text_x = rect.min.x + (rect.width() as i32 - plans[slot].width) / 2;
            font.render(
                fb,
                if pressed { WHITE } else { BLACK },
                &plans[slot],
                pt!(text_x, baseline(top, footer)),
            );
        }
        let thickness =
            scale_by_dpi(crate::view::THICKNESS_MEDIUM, CURRENT_DEVICE.dpi).max(1.0) as i32;
        fb.draw_rectangle(
            &rect![
                self.rect.min.x,
                top - thickness / 2,
                self.rect.max.x,
                top + (thickness + 1) / 2
            ],
            BLACK,
        );
    }
    fn rect(&self) -> &Rectangle {
        &self.rect
    }
    fn render_rect(&self, rect: &Rectangle) -> Rectangle {
        *rect
    }
    fn rect_mut(&mut self) -> &mut Rectangle {
        &mut self.rect
    }
    fn children(&self) -> &Vec<Box<dyn View>> {
        &self.children
    }
    fn children_mut(&mut self) -> &mut Vec<Box<dyn View>> {
        &mut self.children
    }
    fn id(&self) -> Id {
        self.id
    }
    fn view_id(&self) -> Option<ViewId> {
        Some(ViewId::TableOfContents)
    }
    fn resize(
        &mut self,
        rect: Rectangle,
        _hub: &Hub,
        rq: &mut RenderQueue,
        _context: &mut Context,
    ) {
        self.rect = rect;
        self.footer_controls.set(None);
        self.page = self.page.min(self.pages_count() - 1);
        self.refresh(rq);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_and_location_labels_use_distinct_units_on_nested_rows() {
        let toc = vec![TocEntry {
            title: "Start".into(),
            location: Location::Exact(0),
            index: 0,
            children: vec![TocEntry {
                title: "Section".into(),
                location: Location::Exact(12),
                index: 1,
                children: vec![],
            }],
        }];
        let fixed = TocView::new(rect![0, 0, 600, 800], &toc, 1, Numbers::Pages);
        assert_eq!(fixed.rows[0].label.as_deref(), Some("1"));
        assert_eq!(fixed.rows[1].label.as_deref(), Some("13"));
        let mut toc = toc;
        toc[0].children[0].location = Location::Exact(3072);
        let doc: std::sync::Arc<Mutex<Box<dyn Document>>> =
            std::sync::Arc::new(Mutex::new(Box::new(
                crate::document::html::HtmlDocument::new_from_memory("<html/>"),
            )));
        let mut view = TocView::new(
            rect![0, 0, 600, 800],
            &toc,
            0,
            Numbers::Locations(std::sync::Arc::downgrade(&doc)),
        );
        assert_eq!(view.rows[0].label.as_deref(), Some("0.0"));
        assert!(view.rows[1].label.is_none());
        view.footer_action(Pressed::ExpandAll, false);
        view.refresh(&mut RenderQueue::new());
        assert_eq!(view.rows[1].label.as_deref(), Some("1.5"));
        assert!(matches!(view.rows[1].location, Location::Exact(3072)));
    }

    #[test]
    fn collapsed_tree_shows_top_level_and_expand_preserves_depth() {
        let toc = vec![
            TocEntry {
                title: "Chapter".into(),
                location: Location::Exact(1),
                index: 1,
                children: vec![TocEntry {
                    title: "Section".into(),
                    location: Location::Exact(2),
                    index: 2,
                    children: vec![TocEntry {
                        title: "Detail".into(),
                        location: Location::Exact(3),
                        index: 3,
                        children: vec![],
                    }],
                }],
            },
            TocEntry {
                title: "Next".into(),
                location: Location::Exact(4),
                index: 4,
                children: vec![],
            },
        ];
        let mut view = TocView::new(rect![0, 0, 600, 800], &toc, 1, Numbers::None);
        assert_eq!(view.visible, vec![0, 3]);
        assert_eq!(view.highlighted_row(), Some(0));
        view.expanded.insert(0);
        view.rebuild();
        assert_eq!(view.visible, vec![0, 1, 3]);
        view.expanded.insert(1);
        view.rebuild();
        assert_eq!(view.visible, vec![0, 1, 2, 3]);
        assert_eq!(view.highlighted_row(), Some(0));
        view.expanded.clear();
        view.rebuild();
        assert_eq!(view.visible, vec![0, 3]);
    }

    #[test]
    fn footer_pages_and_long_press_reach_both_ends() {
        let toc = (0..50)
            .map(|index| TocEntry {
                title: format!("Chapter {index}"),
                location: Location::Exact(index),
                index,
                children: vec![],
            })
            .collect::<Vec<_>>();
        let mut view = TocView::new(rect![0, 0, 600, 800], &toc, 0, Numbers::None);
        assert!(view.pages_count() > 2);
        assert_eq!(
            TocView::button_target(ButtonCode::Backward),
            Some(Pressed::Previous)
        );
        assert_eq!(
            TocView::button_target(ButtonCode::Forward),
            Some(Pressed::Next)
        );
        assert_eq!(TocView::button_target(ButtonCode::Home), None);
        let footer_y = view.rect.max.y - view.footer_height() / 2;
        assert_eq!(view.target_at(pt!(1, footer_y)), None);
        assert_eq!(view.target_at(pt!(599, footer_y)), Some(Pressed::Next));
        view.footer_action(Pressed::Next, false);
        assert_eq!(view.page, 1);
        view.footer_action(Pressed::Next, true);
        assert_eq!(view.page, view.pages_count() - 1);
        assert_eq!(view.target_at(pt!(1, footer_y)), Some(Pressed::Previous));
        assert_eq!(view.target_at(pt!(599, footer_y)), None);
        view.footer_action(Pressed::Previous, true);
        assert_eq!(view.page, 0);
    }

    #[test]
    fn footer_buttons_only_respond_inside_compact_rectangles() {
        let toc = vec![TocEntry {
            title: "Chapter".into(),
            location: Location::Exact(1),
            index: 1,
            children: vec![],
        }];
        let view = TocView::new(rect![0, 0, 1200, 800], &toc, 1, Numbers::None);
        let (collapse, expand, page) = view.footer_control_rects(110, 100, 170);
        assert_eq!(
            expand.min.x - collapse.max.x,
            scale_by_dpi(16.0, CURRENT_DEVICE.dpi) as i32
        );
        assert_eq!(page.min.x - expand.max.x, expand.width() as i32);
        view.footer_controls.set(Some((collapse, expand)));
        let y = view.rect.max.y - view.footer_height() / 2;
        assert_eq!(
            view.target_at(pt!(collapse.center().x, y)),
            Some(Pressed::CollapseAll)
        );
        assert_eq!(view.target_at(pt!(page.center().x, y)), None);
        assert_eq!(
            view.target_at(pt!(expand.center().x, y)),
            Some(Pressed::ExpandAll)
        );
        assert_eq!(view.target_at(pt!(collapse.min.x - 1, y)), None);
        assert_eq!(view.target_at(pt!(expand.max.x, y)), None);
        assert_eq!(view.target_at(pt!(page.min.x - 1, y)), None);
    }

    #[test]
    fn opens_deep_current_entry_and_repositions_after_bulk_changes() {
        let mut toc = (0..30)
            .map(|index| TocEntry {
                title: format!("Chapter {index}"),
                location: Location::Exact(index),
                index: index + 1,
                children: vec![],
            })
            .collect::<Vec<_>>();
        toc[25].children.push(TocEntry {
            title: "Section".into(),
            location: Location::Exact(50),
            index: 31,
            children: vec![TocEntry {
                title: "Detail".into(),
                location: Location::Exact(51),
                index: 32,
                children: vec![],
            }],
        });
        let mut view = TocView::new(rect![0, 0, 600, 800], &toc, 32, Numbers::None);
        let current = view.highlighted_row().unwrap();
        assert_eq!(view.rows[current].title, "Detail");
        assert_eq!(
            view.page,
            view.visible.iter().position(|&row| row == current).unwrap() / view.page_size()
        );

        view.footer_action(Pressed::CollapseAll, false);
        let chapter = view.highlighted_row().unwrap();
        assert_eq!(view.rows[chapter].title, "Chapter 25");
        assert_eq!(
            view.page,
            view.visible.iter().position(|&row| row == chapter).unwrap() / view.page_size()
        );

        view.footer_action(Pressed::ExpandAll, false);
        assert_eq!(view.highlighted_row(), Some(current));
        assert_eq!(
            view.page,
            view.visible.iter().position(|&row| row == current).unwrap() / view.page_size()
        );
    }
}
