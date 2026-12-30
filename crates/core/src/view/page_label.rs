use crate::device::CURRENT_DEVICE;
use crate::font::{Fonts, font_from_style, NORMAL_STYLE, SMALL_STYLE};
use crate::color::{BLACK, WHITE};
use crate::gesture::GestureEvent;
use crate::geom::{Rectangle};
use crate::document::BYTES_PER_PAGE;
use crate::framebuffer::{Framebuffer, UpdateMode};
use super::{View, Event, Hub, Bus, Id, ID_FEEDER, RenderQueue, RenderData, ViewId};
use crate::context::Context;

pub(crate) fn location_label(offset: usize) -> String {
    format!("{:.1}", offset as f64 / BYTES_PER_PAGE)
}

pub struct PageLabel {
    id: Id,
    rect: Rectangle,
    children: Vec<Box<dyn View>>,
    current_page: usize,
    pages_count: usize,
    synthetic: bool,
    show_percent: bool,
}

impl PageLabel {
    pub fn new(rect: Rectangle, current_page: usize, pages_count: usize, synthetic: bool)  -> PageLabel {
        PageLabel {
            id: ID_FEEDER.next(),
            rect,
            children: Vec::new(),
            current_page,
            pages_count,
            synthetic,
            show_percent: true,
        }
    }

    pub fn hide_percent(&mut self) { self.show_percent = false; }
    pub fn without_percent(mut self) -> Self { self.hide_percent(); self }

    pub fn update(&mut self, current_page: usize, pages_count: usize, rq: &mut RenderQueue) {
        let mut render = false;
        if self.current_page != current_page {
            self.current_page = current_page;
            render = true;
        }
        if self.pages_count != pages_count {
            self.pages_count = pages_count;
            render = true;
        }
        if render {
            rq.add(RenderData::new(self.id, self.rect, UpdateMode::Gui));
        }
    }

    pub fn text(&self, size: u8) -> String {
        if self.pages_count == 0 {
            return "No pages".to_string();
        }
        let (current, total) = if self.synthetic {
            (location_label(self.current_page), format!("{:.0}", self.pages_count as f64 / BYTES_PER_PAGE))
        } else {
            ((self.current_page + 1).to_string(), self.pages_count.to_string())
        };
        if !self.show_percent {
            return match (self.synthetic, size) {
                (true, 0) => format!("ℓ {current} / {total}"),
                (true, 1) => format!("ℓ {current}/{total}"),
                (false, 0) => format!("page {current} of {total}"),
                _ => format!("{current}/{total}"),
            };
        }
        let percent = 100.0 * self.current_page as f32 / self.pages_count as f32;
        let percent = if (percent < 1.0 || percent > 99.0) && percent != 0.0 && percent != 100.0 {
            format!("{:.1}", percent)
        } else {
            format!("{:.0}", percent.floor())
        };
        match (self.synthetic, size) {
            (true, 0) => format!("ℓ {current} / {total} ({percent}%)"),
            (true, 1) => format!("ℓ {current} / {total} {percent}%"),
            (true, 2 | 3) => format!("ℓ {current}/{total} {percent}%"),
            (true, _) => format!("ℓ {current}/{total}"),
            (false, 0) => format!("Page {current} of {total} ({percent}%)"),
            (false, 1) => format!("p {current} / {total} ({percent}%)"),
            (false, 2) => format!("{current}/{total} {percent}%"),
            (false, 3) => format!("p{current} {percent}%"),
            _ => format!("{percent}%"),
        }
    }
}


impl View for PageLabel {
    fn handle_event(&mut self, evt: &Event, _hub: &Hub, bus: &mut Bus, _rq: &mut RenderQueue, _context: &mut Context) -> bool {
        match *evt {
            Event::Gesture(GestureEvent::Tap(center)) if self.rect.includes(center) => {
                bus.push_back(Event::Toggle(ViewId::GoToPage));
                true
            },
            Event::Gesture(GestureEvent::HoldFingerShort(center, ..)) if self.rect.includes(center) => {
                bus.push_back(Event::ToggleNear(ViewId::PageMenu, self.rect));
                true
            },
            _ => false,
        }
    }

    fn render(&self, fb: &mut dyn Framebuffer, _rect: Rectangle, fonts: &mut Fonts) {
        let dpi = CURRENT_DEVICE.dpi;
        let font = font_from_style(fonts, &NORMAL_STYLE, dpi);
        let padding = font.em() as i32 / 3;
        let max_width = self.rect.width().saturating_sub(2 * padding as u32) as i32;
        let mut plan = font.plan(self.text(0), None, None);
        for size in 1..=4 {
            if plan.width <= max_width {
                break;
            }
            if self.synthetic && size == 3 {
                font.set_size(SMALL_STYLE.size, dpi);
            }
            plan = font.plan(self.text(size), None, None);
        }
        font.crop_right(&mut plan, max_width);
        let dx = padding + (max_width - plan.width) / 2;
        let dy = (self.rect.height() as i32 - font.x_heights.0 as i32) / 2;
        let pt = pt!(self.rect.min.x + dx, self.rect.max.y - dy);
        fb.draw_rectangle(&self.rect, WHITE);
        font.render(fb, BLACK, &plan, pt);
    }

    fn rect(&self) -> &Rectangle {
        &self.rect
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_labels_show_tenths_and_round_the_total() {
        let label = PageLabel::new(rect![0, 0, 400, 100], 43 * 2048 + 1024, 380 * 2048, true);
        assert_eq!(label.text(0), "ℓ 43.5 / 380 (11%)");
        assert_eq!(label.text(2), "ℓ 43.5/380 11%");
        assert_eq!(label.without_percent().text(0), "ℓ 43.5 / 380");
        let rounded = PageLabel::new(rect![0, 0, 400, 100], 0, 379 * 2048 + 1536, true);
        assert_eq!(rounded.text(0), "ℓ 0.0 / 380 (0%)");
        let fixed = PageLabel::new(rect![0, 0, 400, 100], 42, 380, false);
        assert_eq!(fixed.text(1), "p 43 / 380 (11%)");
        assert_eq!(location_label(380 * 2048 + 1024), "380.5");
    }
}
