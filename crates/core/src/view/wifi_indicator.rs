use crate::framebuffer::{Framebuffer, UpdateMode};
use crate::geom::Rectangle;
use crate::color::{BLACK, WHITE};
use crate::gesture::GestureEvent;
use crate::wifi::Radio;
use crate::font::Fonts;
use crate::context::Context;
use super::{View, ViewId, Event, Hub, Bus, Id, ID_FEEDER, RenderQueue, RenderData};
use super::icon::ICONS_PIXMAPS;

/// The radio's state in the top bar, like Nickel's: a grey fan crossed out when off, a grey fan
/// while searching, the signal level in black once connected.
pub struct WifiIndicator {
    id: Id,
    rect: Rectangle,
    children: Vec<Box<dyn View>>,
    radio: Radio,
}

fn icon_name(radio: Radio) -> &'static str {
    match radio {
        Radio::Off => "wifi-off",
        Radio::On => "wifi-searching",
        Radio::Connected(Some(..=1)) => "wifi-1",
        Radio::Connected(Some(2)) => "wifi-2",
        // The full fan: the top level, or an unknown one.
        Radio::Connected(_) => "wifi-connected",
    }
}

impl WifiIndicator {
    pub fn new(rect: Rectangle, radio: Radio) -> WifiIndicator {
        WifiIndicator {
            id: ID_FEEDER.next(),
            rect,
            children: Vec::new(),
            radio,
        }
    }

    pub fn update(&mut self, rq: &mut RenderQueue, context: &mut Context) {
        self.radio = context.wifi.radio();
        rq.add(RenderData::new(self.id, self.rect, UpdateMode::Gui));
    }
}

impl View for WifiIndicator {
    fn handle_event(&mut self, evt: &Event, _hub: &Hub, bus: &mut Bus, rq: &mut RenderQueue, context: &mut Context) -> bool {
        match *evt {
            Event::WifiChanged => {
                self.update(rq, context);
                true
            },
            Event::Gesture(GestureEvent::Tap(center)) if self.rect.includes(center) => {
                bus.push_back(Event::ToggleNear(ViewId::WifiMenu, self.rect));
                true
            },
            _ => false,
        }
    }

    fn render(&self, fb: &mut dyn Framebuffer, _rect: Rectangle, _fonts: &mut Fonts) {
        fb.draw_rectangle(&self.rect, WHITE);
        let pixmap = ICONS_PIXMAPS.get(icon_name(self.radio)).unwrap();
        let dx = (self.rect.width() as i32 - pixmap.width as i32) / 2;
        let dy = (self.rect.height() as i32 - pixmap.height as i32) / 2;
        fb.draw_blended_pixmap(pixmap, self.rect.min + pt!(dx, dy), BLACK);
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
    fn icon_follows_the_radio() {
        assert_eq!(icon_name(Radio::Off), "wifi-off");
        assert_eq!(icon_name(Radio::On), "wifi-searching");
        assert_eq!(icon_name(Radio::Connected(None)), "wifi-connected");
        assert_eq!(icon_name(Radio::Connected(Some(1))), "wifi-1");
        assert_eq!(icon_name(Radio::Connected(Some(2))), "wifi-2");
        assert_eq!(icon_name(Radio::Connected(Some(3))), "wifi-connected");
    }
}
