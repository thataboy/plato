use crate::context::Context;
use crate::device::{CURRENT_DEVICE, FrontlightKind};
use crate::framebuffer::UpdateMode;
use crate::geom::{Point, Rectangle};
use crate::gesture::GestureEvent;
use crate::unit::mm_to_px;
use crate::view::notification::Notification;
use crate::view::{Hub, RenderData, RenderQueue, View, ViewId};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

pub fn stroke_ends(gesture: &GestureEvent) -> Option<(Point, Point)> {
    match *gesture {
        GestureEvent::Swipe { start, end, .. }
        | GestureEvent::SlantedSwipe { start, end, .. }
        | GestureEvent::Arrow { start, end, .. }
        | GestureEvent::Corner { start, end, .. } => Some((start, end)),
        _ => None,
    }
}

/// Returns the edge and the upward vertical distance. The right edge is
/// ignored without warmth so that the gesture keeps its usual meaning.
pub fn edge_swipe(
    start: Point,
    end: Point,
    rect: Rectangle,
    band: i32,
    has_warmth: bool,
) -> Option<(Edge, i32)> {
    if !rect.includes(start) {
        return None;
    }
    let edge = if start.x < rect.min.x + band {
        Edge::Left
    } else if start.x >= rect.max.x - band && has_warmth {
        Edge::Right
    } else {
        return None;
    };
    let up = start.y - end.y;
    if up.abs() > (end.x - start.x).abs() {
        Some((edge, up))
    } else {
        None
    }
}

pub fn shelf_stroke(start: Point, end: Point, shelf: Rectangle, above: &[Rectangle]) -> bool {
    shelf.includes(start)
        && shelf.includes(end)
        && !above.iter().any(|r| r.includes(start) || r.includes(end))
}

pub fn step(distance: i32, height: i32, max: i32) -> i32 {
    let x = (distance as f32 / (0.8 * height as f32)).min(1.0);
    (((max as f32 / 2.0) * x * x).ceil() as i32).max(1)
}

pub fn next_intensity(current: f32, on: bool, up: i32, height: i32) -> Option<(f32, i32)> {
    let base = if on {
        current.round() as i32
    } else if up > 0 {
        0
    } else {
        return None;
    };
    let delta = step(up.abs(), height, 100);
    let next = if up > 0 { base + delta } else { base - delta };
    Some((next.clamp(1, 100) as f32, delta))
}

pub fn next_warmth(current: f32, up: i32, height: i32) -> (f32, i32) {
    let native = (current / 10.0).round() as i32;
    let delta = step(up.abs(), height, 10);
    let next = if up > 0 { native + delta } else { native - delta };
    ((next.clamp(0, 10) * 10) as f32, delta)
}

pub fn band_width() -> i32 {
    mm_to_px(12.0, CURRENT_DEVICE.dpi) as i32
}

pub fn has_warmth() -> bool {
    CURRENT_DEVICE.frontlight_kind() == FrontlightKind::Premixed
}

/// Returns true when this swipe switched the light on.
pub fn adjust_light(
    edge: Edge,
    up: i32,
    height: i32,
    children: &mut Vec<Box<dyn View>>,
    hub: &Hub,
    rq: &mut RenderQueue,
    context: &mut Context,
) -> bool {
    let was_on = context.settings.frontlight;
    let levels = context.frontlight.levels();
    let change = match edge {
        Edge::Left => next_intensity(levels.intensity, was_on, up, height)
            .map(|(next, step)| (levels.intensity, next, step)),
        Edge::Right if was_on => {
            let (next, step) = next_warmth(levels.warmth, up, height);
            Some((levels.warmth, next, step))
        }
        Edge::Right => None,
    };
    let mut switched_on = false;
    let text = match change {
        None => {
            eprintln!("light gesture: edge={:?} up={} ignored (light off)", edge, up);
            "Lumière éteinte".to_string()
        }
        Some((before, after, step)) => {
            eprintln!(
                "light gesture: edge={:?} up={} step={} {} -> {}",
                edge, up, step, before, after
            );
            match edge {
                Edge::Left => {
                    if was_on {
                        context.frontlight.set_intensity(after);
                    } else {
                        context.settings.frontlight_levels.intensity = after;
                        context.set_frontlight(true);
                        switched_on = true;
                    }
                    format!("Lumière : {}", after as i32)
                }
                Edge::Right => {
                    context.frontlight.set_warmth(after);
                    format!("Chaleur : {}", (after / 10.0).round() as i32)
                }
            }
        }
    };

    if let Some(index) = children.iter().position(|c| matches!(c.view_id(), Some(ViewId::LightNotif(_)))) {
        let old = children.remove(index);
        rq.add(RenderData::expose(*old.rect(), UpdateMode::Gui));
    }
    children.push(Box::new(Notification::new_light(text, hub, rq, context)));
    switched_on
}

pub fn only_notifications(children: &[Box<dyn View>]) -> bool {
    children
        .iter()
        .all(|c| matches!(c.view_id(), Some(ViewId::MessageNotif(_)) | Some(ViewId::LightNotif(_))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{DiagDir, Dir};

    const BAND: i32 = 141;

    fn r() -> Rectangle {
        rect![0, 0, 1264, 1680]
    }

    fn swipe(start: Point, end: Point) -> GestureEvent {
        GestureEvent::Swipe { dir: Dir::North, start, end }
    }

    #[test]
    fn edge_swipe_cases() {
        let w = true;
        assert_eq!(edge_swipe(pt!(20, 1000), pt!(30, 600), r(), BAND, w), Some((Edge::Left, 400)));
        assert_eq!(edge_swipe(pt!(1250, 600), pt!(1240, 1000), r(), BAND, w), Some((Edge::Right, -400)));
        assert_eq!(edge_swipe(pt!(20, 800), pt!(600, 820), r(), BAND, w), None);
        assert_eq!(edge_swipe(pt!(300, 1000), pt!(300, 600), r(), BAND, w), None);
        assert_eq!(edge_swipe(pt!(20, 600), pt!(300, 1000), r(), BAND, w), Some((Edge::Left, -400)));
        assert_eq!(edge_swipe(pt!(1250, 1000), pt!(1200, 600), r(), BAND, w), Some((Edge::Right, 400)));
    }

    #[test]
    fn edge_swipe_without_warmth() {
        assert_eq!(edge_swipe(pt!(1250, 600), pt!(1240, 1000), r(), BAND, false), None);
        assert_eq!(edge_swipe(pt!(20, 1000), pt!(30, 600), r(), BAND, false), Some((Edge::Left, 400)));
    }

    #[test]
    fn shelf_stroke_cases() {
        let shelf = rect![0, 200, 1264, 1500];
        assert!(shelf_stroke(pt!(20, 1000), pt!(30, 600), shelf, &[]));
        assert!(!shelf_stroke(pt!(20, 1000), pt!(30, 100), shelf, &[]));
        assert!(!shelf_stroke(pt!(20, 1550), pt!(30, 600), shelf, &[]));
        let keyboard = [rect![0, 1100, 1264, 1500]];
        assert!(!shelf_stroke(pt!(20, 1200), pt!(30, 600), shelf, &keyboard));
    }

    #[test]
    fn stroke_ends_cases() {
        let ends = Some((pt!(20, 1000), pt!(30, 600)));
        assert_eq!(stroke_ends(&swipe(pt!(20, 1000), pt!(30, 600))), ends);
        let slanted = GestureEvent::SlantedSwipe { dir: DiagDir::SouthEast, start: pt!(20, 1000), end: pt!(30, 600) };
        assert_eq!(stroke_ends(&slanted), ends);
        let arrow = GestureEvent::Arrow { dir: Dir::East, start: pt!(20, 1000), end: pt!(30, 600) };
        assert_eq!(stroke_ends(&arrow), ends);
        let corner = GestureEvent::Corner { dir: DiagDir::NorthWest, start: pt!(20, 1000), end: pt!(30, 600) };
        assert_eq!(stroke_ends(&corner), ends);
        assert_eq!(stroke_ends(&GestureEvent::Tap(pt!(20, 1000))), None);
        let multi = GestureEvent::MultiSwipe {
            dir: Dir::North,
            starts: [pt!(20, 1000), pt!(40, 1000)],
            ends: [pt!(30, 600), pt!(50, 600)],
        };
        assert_eq!(stroke_ends(&multi), None);
    }

    #[test]
    fn step_values() {
        let h = 1680;
        let got: Vec<i32> = [118, 354, 709, 1344, 2000].iter().map(|&d| step(d, h, 100)).collect();
        assert_eq!(got, vec![1, 4, 14, 50, 50]);
        let got: Vec<i32> = [118, 354, 709, 1344, 2000].iter().map(|&d| step(d, h, 10)).collect();
        assert_eq!(got, vec![1, 1, 2, 5, 5]);
        assert_eq!(step(1, h, 100), 1);
    }

    #[test]
    fn intensity_values() {
        let h = 1680;
        assert_eq!(next_intensity(42.0, true, 354, h), Some((46.0, 4)));
        assert_eq!(next_intensity(42.6, true, 118, h), Some((44.0, 1)));
        assert_eq!(next_intensity(3.0, true, -709, h), Some((1.0, 14)));
        assert_eq!(next_intensity(95.0, true, 709, h), Some((100.0, 14)));
        assert_eq!(next_intensity(0.0, false, 354, h), Some((4.0, 4)));
        assert_eq!(next_intensity(50.0, false, -354, h), None);
    }

    #[test]
    fn warmth_values() {
        let h = 1680;
        assert_eq!(next_warmth(30.0, 354, h), (40.0, 1));
        assert_eq!(next_warmth(34.0, -709, h), (10.0, 2));
        assert_eq!(next_warmth(90.0, 1344, h), (100.0, 5));
        assert_eq!(next_warmth(10.0, -1344, h), (0.0, 5));
    }
}
