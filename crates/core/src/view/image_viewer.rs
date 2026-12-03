use crate::color::WHITE;
use crate::context::Context;
use crate::device::{Device, CURRENT_DEVICE};
use crate::document::{Document, Location};
use crate::document::pdf::PdfOpener;
use crate::font::Fonts;
use crate::framebuffer::{Framebuffer, Pixmap, UpdateMode};
use crate::geom::Rectangle;
use crate::gesture::GestureEvent;
use crate::input::{ButtonCode, ButtonStatus, DeviceEvent};
use crate::view::{View, Event, Hub, Bus, Id, ID_FEEDER, RenderQueue, RenderData, ViewId};

/// Maps a vector of the screen as laid out at one display rotation to the same physical
/// vector on the screen as laid out at another, from the axis swaps and mirrors the
/// touch panel uses at each rotation.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Turn([[i32; 2]; 2]);

impl Turn {
    fn between(device: &Device, to: i8, from: i8) -> Turn {
        let screen = |r: i8| {
            let (mx, my) = device.should_mirror_axes(r);
            let (sx, sy) = (if mx { -1 } else { 1 }, if my { -1 } else { 1 });
            if device.should_swap_axes(r) {
                [[0, sx], [sy, 0]]
            } else {
                [[sx, 0], [0, sy]]
            }
        };
        // from ← panel ← to; a signed permutation's inverse is its transpose.
        let (a, b) = (screen(from), screen(to));
        let b_inv = [[b[0][0], b[1][0]], [b[0][1], b[1][1]]];
        let mut m = [[0; 2]; 2];
        for i in 0..2 {
            for j in 0..2 {
                m[i][j] = a[i][0] * b_inv[0][j] + a[i][1] * b_inv[1][j];
            }
        }
        Turn(m)
    }

    fn swaps(&self) -> bool {
        self.0[0][0] == 0
    }
}

/// `pixmap`, laid out for a screen at one rotation, as it must be drawn on a screen at
/// another for it to look the same to someone holding the device at the first.
fn turned(pixmap: &Pixmap, turn: Turn) -> Pixmap {
    let Turn(m) = turn;
    let (w, h) = (pixmap.width as i32, pixmap.height as i32);
    let (tw, th) = if turn.swaps() { (h, w) } else { (w, h) };
    let mut result = Pixmap::new(tw as u32, th as u32, pixmap.samples);
    let offset = |coeffs: [i32; 2], extent: i32| if coeffs[0] + coeffs[1] < 0 { extent - 1 } else { 0 };
    let (ox, oy) = (offset(m[0], tw), offset(m[1], th));
    let s = pixmap.samples;
    for y in 0..h {
        for x in 0..w {
            let tx = (m[0][0] * x + m[0][1] * y + ox) as usize;
            let ty = (m[1][0] * x + m[1][1] * y + oy) as usize;
            let src = s * (y * w + x) as usize;
            let dst = s * (ty * tw as usize + tx);
            result.data[dst..dst + s].copy_from_slice(&pixmap.data[src..src + s]);
        }
    }
    result
}

/// Whether `evt` closes the viewer: the last event of a tap, of a swipe or of a page
/// button press, so that nothing of it is left to reach the reader once the viewer is gone.
fn closes(evt: &Event) -> bool {
    matches!(evt, Event::Gesture(GestureEvent::Tap(..) | GestureEvent::Swipe { .. })
        | Event::Device(DeviceEvent::Button { code: ButtonCode::Backward | ButtonCode::Forward, status: ButtonStatus::Released, .. }))
}

/// An image of the book, as large as the screen allows, shown in the book's orientation and
/// turned as the gyroscope reports the device turning, within the rotation lock. The display
/// keeps its rotation while the image is shown, so the book is laid out again only once, on
/// closing, if the device was turned.
pub struct ImageViewer {
    id: Id,
    rect: Rectangle,
    children: Vec<Box<dyn View>>,
    path: String,
    data: Vec<u8>,
    // How the device is held, as the display rotation that would match it; the display
    // itself doesn't turn.
    rotation: i8,
    pixmap: Pixmap,
}

impl ImageViewer {
    /// None if the image can't be decoded.
    pub fn new(rect: Rectangle, path: String, data: Vec<u8>, rotation: i8, rq: &mut RenderQueue) -> Option<ImageViewer> {
        let pixmap = fit(&path, &data, rect, rotation, rotation)?;
        let id = ID_FEEDER.next();
        rq.add(RenderData::new(id, rect, UpdateMode::Full));
        Some(ImageViewer { id, rect, children: Vec::new(), path, data, rotation, pixmap })
    }

    /// How the device is held, as a display rotation.
    pub fn rotation(&self) -> i8 {
        self.rotation
    }
}

/// The image scaled to fill as much of `rect` as it can when the device is held as it is
/// at display rotation `to`, drawn for a display at rotation `from`.
fn fit(path: &str, data: &[u8], rect: Rectangle, to: i8, from: i8) -> Option<Pixmap> {
    let turn = Turn::between(&CURRENT_DEVICE, to, from);
    let (width, height) = if turn.swaps() {
        (rect.height() as f32, rect.width() as f32)
    } else {
        (rect.width() as f32, rect.height() as f32)
    };
    let Some(mut doc) = PdfOpener::new()?.open_memory(path, data) else {
        eprintln!("Can't open image {}.", path);
        return None;
    };
    let (w, h) = doc.dims(0)?;
    let scale = (width / w).min(height / h);
    let (pixmap, _) = doc.pixmap(Location::Exact(0), scale, CURRENT_DEVICE.color_samples())?;
    Some(turned(&pixmap, turn))
}

impl View for ImageViewer {
    fn handle_event(&mut self, evt: &Event, hub: &Hub, _bus: &mut Bus, rq: &mut RenderQueue, context: &mut Context) -> bool {
        if let Event::Device(DeviceEvent::RotateScreen(n)) = *evt {
            if n != self.rotation {
                if let Some(pixmap) = fit(&self.path, &self.data, self.rect, n, context.display.rotation) {
                    self.rotation = n;
                    self.pixmap = pixmap;
                    rq.add(RenderData::new(self.id, self.rect, UpdateMode::Full));
                }
            }
            return true;
        }
        if closes(evt) {
            hub.send(Event::Close(ViewId::ImageViewer)).ok();
        }
        matches!(evt, Event::Gesture(..) | Event::Device(DeviceEvent::Finger { .. } | DeviceEvent::Button { .. }))
    }

    fn render(&self, fb: &mut dyn Framebuffer, _rect: Rectangle, _fonts: &mut Fonts) {
        fb.draw_rectangle(&self.rect, WHITE);
        let x0 = self.rect.min.x + (self.rect.width() as i32 - self.pixmap.width as i32) / 2;
        let y0 = self.rect.min.y + (self.rect.height() as i32 - self.pixmap.height as i32) / 2;
        fb.draw_pixmap(&self.pixmap, pt!(x0, y0));
        // Night mode inverts the whole screen; keep the image as it is, like the reader does.
        if fb.inverted() {
            fb.invert_region(&rect![x0, y0, x0 + self.pixmap.width as i32, y0 + self.pixmap.height as i32]);
        }
    }

    fn view_id(&self) -> Option<ViewId> {
        Some(ViewId::ImageViewer)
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

    const IDENTITY: Turn = Turn([[1, 0], [0, 1]]);

    #[test]
    fn turns_between_rotations_are_rotations_never_mirrors() {
        // Libra Colour, Libra H₂O, and a model mirroring the other way.
        for product in ["monza", "storm", "frost"] {
            let device = Device::new(product, "");
            for from in 0..4 {
                assert_eq!(Turn::between(&device, from, from), IDENTITY, "{} {}", product, from);
                for to in 0..4 {
                    let Turn(m) = Turn::between(&device, to, from);
                    assert_eq!(m[0][0] * m[1][1] - m[0][1] * m[1][0], 1, "{} {} → {}", product, from, to);
                    assert_eq!(Turn::between(&device, to, from).swaps(), (to - from) % 2 != 0, "{} {} → {}", product, from, to);
                    let Turn(back) = Turn::between(&device, from, to);
                    assert_eq!(back, [[m[0][0], m[1][0]], [m[0][1], m[1][1]]], "{} {} → {}", product, from, to);
                }
            }
        }
    }

    #[test]
    fn turning_a_pixmap_moves_its_pixels() {
        // 2×1 grey pixmap: [10, 20].
        let pixmap = Pixmap { width: 2, height: 1, samples: 1, data: vec![10, 20] };
        let quarter = Turn([[0, -1], [1, 0]]);
        let p = turned(&pixmap, quarter);
        assert_eq!((p.width, p.height), (1, 2));
        // (x, y) → (-y, x): (0, 0) stays at the top, (1, 0) goes below it.
        assert_eq!(p.data, vec![10, 20]);
        let p = turned(&pixmap, Turn([[0, 1], [-1, 0]]));
        assert_eq!(p.data, vec![20, 10]);
        let p = turned(&pixmap, Turn([[-1, 0], [0, -1]]));
        assert_eq!((p.width, p.height, p.data), (2, 1, vec![20, 10]));
        assert_eq!(turned(&pixmap, IDENTITY).data, vec![10, 20]);
    }

    #[test]
    fn closes_at_the_end_of_a_tap_a_swipe_or_a_page_button_press_only() {
        let button = |code, status| Event::Device(DeviceEvent::Button { time: 0.0, code, status });
        assert!(closes(&Event::Gesture(GestureEvent::Tap(pt!(1, 2)))));
        assert!(closes(&Event::Gesture(GestureEvent::Swipe { dir: crate::geom::Dir::South, start: pt!(0, 0), end: pt!(0, 9) })));
        assert!(closes(&button(ButtonCode::Forward, ButtonStatus::Released)));
        assert!(!closes(&button(ButtonCode::Forward, ButtonStatus::Pressed)));
        assert!(!closes(&Event::Gesture(GestureEvent::HoldFingerLong(pt!(1, 2), 0))));
    }
}
