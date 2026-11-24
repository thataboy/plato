//! Small synchronous feedback before work predicted to take roughly 150 ms.
use crate::context::Context;
use crate::color::{BLACK, WHITE};
use crate::framebuffer::{Framebuffer, UpdateMode};
use crate::geom::Rectangle;

// Device measurements: about 60 KB of source per second of pagination. This is
// deliberately approximate; CSS, images and typography can change the cost.
pub const SLOW_SOURCE_BYTES: usize = 9_000;
pub fn likely_slow(source_bytes: usize) -> bool { source_bytes >= SLOW_SOURCE_BYTES }

pub fn draw_timer(fb: &mut dyn Framebuffer) -> Rectangle {
    let center = pt!(fb.width() as i32 / 2, fb.height() as i32 / 2);
    let size = (fb.width().max(fb.height()) / 15).max(12) as i32;
    let half = size / 2;
    let padding = (size / 4).max(3);
    let extent = half + padding;
    let rect = rect![center - pt!(extent, extent), center + pt!(extent, extent)];
    // Monochrome timer (⏲), scaled independently of font/emoji availability.
    let offset = size / 12;
    let dial = center + pt!(0, offset);
    let radius = half - offset;
    let stroke = (size / 12).max(1);
    let hand = (stroke as f32 / 2.0).max(1.0);
    // Fill the dial itself, preserving the surrounding page.
    fb.draw_disk(dial, radius, BLACK);
    fb.draw_disk(dial, (radius - stroke).max(1), WHITE);
    fb.draw_segment(dial, dial + pt!(0, -radius * 3 / 5), hand, hand, BLACK);
    fb.draw_segment(dial, dial + pt!(radius * 2 / 5, radius / 5), hand, hand, BLACK);
    let knob_half_width = (size / 8).max(1);
    fb.draw_rectangle(&rect![center - pt!(knob_half_width, half),
        center + pt!(knob_half_width, -half + (size / 8).max(2))], BLACK);
    rect
}

pub fn show(context: &mut Context) {
    if let Err(error) = context.fb.wait_for_pending_updates() {
        eprintln!("Loading indicator wait: {error:#}");
    }
    let rect = draw_timer(context.fb.as_mut());
    match context.fb.update(&rect, UpdateMode::Gui) {
        Ok(token) => { context.fb.wait(token).ok(); },
        Err(error) => eprintln!("Loading indicator update: {error:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framebuffer::Pixmap;
    use crate::color::Color;

    #[test]
    fn timer_scales_with_the_longer_screen_dimension_in_both_orientations() {
        for (width, height) in [(1264, 1680), (1680, 1264)] {
            let mut fb = Pixmap::new(width, height, 1);
            fb.draw_rectangle(&rect![0, 0, width as i32, height as i32], WHITE);
            let rect = draw_timer(&mut fb);
            let center = pt!(width as i32 / 2, height as i32 / 2);
            assert_eq!(rect, rect![center - pt!(84, 84), center + pt!(84, 84)]);
            let dark: Vec<_> = fb.data().iter().enumerate().filter(|(_, value)| **value < 128)
                .map(|(index, _)| (index % width as usize, index / width as usize)).collect();
            assert_eq!(dark.iter().map(|p| p.1).min(), Some(center.y as usize - 56));
            assert_eq!(dark.iter().map(|p| p.1).max(), Some(center.y as usize + 55));
            assert!(dark.iter().all(|&(x, y)| (center.x - 56..center.x + 56).contains(&(x as i32))
                && (center.y - 56..center.y + 56).contains(&(y as i32))));
            if let Ok(path) = std::env::var("PLATO_LOADING_PREVIEW") { fb.save(&path).unwrap(); }
        }
        let mut fb = Pixmap::new(1264, 1680, 1);
        fb.draw_rectangle(&rect![0, 0, 1264, 1680], Color::Gray(170));
        draw_timer(&mut fb);
        // Dial interior is white; the surrounding page retains its pixels.
        assert_eq!(fb.data()[849 * 1264 + 612], 255);
        assert_eq!(fb.data()[780 * 1264 + 570], 170);
        assert!(!likely_slow(8_999));
        assert!(likely_slow(9_000));
    }
}
