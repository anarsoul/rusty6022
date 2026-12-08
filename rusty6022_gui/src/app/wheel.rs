//! The wheel of the mouse over the screen: a step of a ladder of values
//! for each notch of it.

use eframe::egui::{self, MouseWheelUnit};

/// What the wheel turns, by where the pointer is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Turned {
    TimeBase,
    /// The time base of the zoom.
    Zoom,
    /// The span of the spectrum.
    Span,
    /// The scale of a channel, 1-based.
    Scale(usize),
}

/// As many points of a touchpad, which has no notches, as make a step.
const POINTS_A_NOTCH: f32 = 50.0;

/// What was turned of the wheel and has not made a step yet.
#[derive(Default)]
pub(super) struct Wheel {
    rest: f32,
}

impl Wheel {
    /// How far the wheel was turned since the window was drawn last, in
    /// notches, up the more: a mouse tells lines, a touchpad points.
    pub(super) fn moved(ctx: &egui::Context) -> f32 {
        ctx.input(|input| {
            input
                .events
                .iter()
                .map(|event| match event {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } => notches(*unit, turned(*delta, modifiers.shift)),
                    _ => 0.0,
                })
                .sum()
        })
    }

    /// The whole steps `moved` makes with what was left before.
    pub(super) fn turn(&mut self, moved: f32) -> i32 {
        // Turned back: what was left of the other way does not count.
        if moved * self.rest < 0.0 {
            self.rest = 0.0;
        }
        self.rest += moved;
        let steps = self.rest.trunc();
        self.rest -= steps;
        steps as i32
    }

    /// The pointer is not over anything the wheel turns.
    pub(super) fn away(&mut self) {
        self.rest = 0.0;
    }
}

/// How far the wheel was turned, of what the event tells. With Shift some
/// systems tell it as turned sideways; without, sideways is a swipe across
/// a touchpad, which turns nothing.
fn turned(delta: egui::Vec2, shift: bool) -> f32 {
    if delta.y == 0.0 && shift {
        delta.x
    } else {
        delta.y
    }
}

fn notches(unit: MouseWheelUnit, by: f32) -> f32 {
    match unit {
        MouseWheelUnit::Point => by / POINTS_A_NOTCH,
        MouseWheelUnit::Line => by,
        MouseWheelUnit::Page => by.signum(),
    }
}

/// The place `by` steps from `at` on a ladder of `len` values, as far as
/// it goes.
pub(super) fn stepped(len: usize, at: usize, by: i32) -> usize {
    (at as i64 + by as i64).clamp(0, len.saturating_sub(1) as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notches_of_a_mouse() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.turn(notches(MouseWheelUnit::Line, 1.0)), 1);
        assert_eq!(wheel.turn(notches(MouseWheelUnit::Line, -2.0)), -2);
        assert_eq!(wheel.turn(notches(MouseWheelUnit::Page, 3.0)), 1);
    }

    #[test]
    fn points_of_a_touchpad() {
        // Many small ones make a step, and what is left counts for the
        // next; not after turning back.
        let mut wheel = Wheel::default();
        let steps: i32 = (0..10)
            .map(|_| wheel.turn(notches(MouseWheelUnit::Point, 12.0)))
            .sum();
        assert_eq!(steps, 2);
        assert_eq!(wheel.turn(notches(MouseWheelUnit::Point, -40.0)), 0);
        assert_eq!(wheel.turn(notches(MouseWheelUnit::Point, -40.0)), -1);
        wheel.away();
        assert_eq!(wheel.turn(notches(MouseWheelUnit::Point, -40.0)), 0);
    }

    #[test]
    fn sideways_with_shift_only() {
        let sideways = egui::vec2(3.0, 0.0);
        assert_eq!(turned(sideways, false), 0.0);
        assert_eq!(turned(sideways, true), 3.0);
        assert_eq!(turned(egui::vec2(3.0, -1.0), true), -1.0);
        assert_eq!(turned(egui::vec2(0.0, 2.0), false), 2.0);
    }

    #[test]
    fn steps_stay_on_the_ladder() {
        assert_eq!(stepped(8, 3, 2), 5);
        assert_eq!(stepped(8, 3, -5), 0);
        assert_eq!(stepped(8, 6, 4), 7);
        assert_eq!(stepped(0, 0, 1), 0);
    }
}
