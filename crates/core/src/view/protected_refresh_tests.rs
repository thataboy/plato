use super::protected_refresh;
use crate::color::Color;
use crate::framebuffer::{Framebuffer, UpdateMode};
use crate::frontlight::{Frontlight, LightLevels};
use crate::geom::Rectangle;
use std::cell::RefCell;
use std::rc::Rc;

struct TestLight(Rc<RefCell<Vec<f32>>>);

impl Frontlight for TestLight {
    fn levels(&self) -> LightLevels {
        LightLevels { intensity: *self.0.borrow().last().unwrap(), warmth: 30.0 }
    }
    fn set_intensity(&mut self, value: f32) { self.0.borrow_mut().push(value); }
    fn set_warmth(&mut self, _: f32) { panic!("refresh changed warmth"); }
}

#[derive(Clone, Copy)]
enum Outcome { Complete, SubmitError, WaitError, MissedDeadline }

struct TestPanel {
    light: Rc<RefCell<Vec<f32>>>,
    outcome: Outcome,
    prepared: bool,
}

impl Framebuffer for TestPanel {
    fn prepare_protected_refresh(&mut self) -> anyhow::Result<()> {
        assert_eq!(self.light.borrow().as_slice(), [55.0]);
        self.prepared = true;
        Ok(())
    }
    fn update(&mut self, _: &Rectangle, mode: UpdateMode) -> anyhow::Result<u32> {
        assert!(self.prepared);
        assert_eq!(mode, UpdateMode::Full);
        assert_eq!(self.light.borrow().last(), Some(&0.0));
        if matches!(self.outcome, Outcome::SubmitError) { anyhow::bail!("submission failed"); }
        Ok(42)
    }
    fn wait_for_protected_refresh(&self, marker: u32, on_deadline: &mut dyn FnMut()) -> anyhow::Result<i32> {
        assert_eq!(marker, 42);
        assert_eq!(self.light.borrow().last(), Some(&0.0));
        match self.outcome {
            Outcome::Complete => Ok(0),
            Outcome::WaitError => anyhow::bail!("wait failed"),
            Outcome::MissedDeadline => {
                on_deadline();
                assert_eq!(self.light.borrow().last(), Some(&55.0));
                anyhow::bail!("driver timed out")
            }
            Outcome::SubmitError => panic!("waited on a failed submission"),
        }
    }
    fn wait(&self, _: u32) -> anyhow::Result<i32> { unreachable!() }
    fn set_pixel(&mut self, _: u32, _: u32, _: Color) { unreachable!() }
    fn set_blended_pixel(&mut self, _: u32, _: u32, _: Color, _: f32) { unreachable!() }
    fn invert_region(&mut self, _: &Rectangle) { unreachable!() }
    fn shift_region(&mut self, _: &Rectangle, _: u8) { unreachable!() }
    fn save(&self, _: &str) -> anyhow::Result<()> { unreachable!() }
    fn set_rotation(&mut self, _: i8) -> anyhow::Result<(u32, u32)> { unreachable!() }
    fn set_monochrome(&mut self, _: bool) { unreachable!() }
    fn set_dithered(&mut self, _: bool) { unreachable!() }
    fn set_inverted(&mut self, _: bool) { unreachable!() }
    fn monochrome(&self) -> bool { unreachable!() }
    fn dithered(&self) -> bool { unreachable!() }
    fn inverted(&self) -> bool { unreachable!() }
    fn width(&self) -> u32 { unreachable!() }
    fn height(&self) -> u32 { unreachable!() }
}

#[test]
fn restore_brightness_once_on_completion_failure_or_deadline() {
    for outcome in [Outcome::Complete, Outcome::SubmitError, Outcome::WaitError, Outcome::MissedDeadline] {
        let history = Rc::new(RefCell::new(vec![55.0]));
        let mut light = TestLight(history.clone());
        let mut fb = TestPanel { light: history.clone(), outcome, prepared: false };
        protected_refresh(&mut fb, &mut light, &rect![0, 0, 100, 100]);
        assert_eq!(history.borrow().as_slice(), [55.0, 0.0, 55.0]);
    }
}
