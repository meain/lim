//! One axis per scroll gesture, so that reading down a column never drifts the strip.

use std::time::{Duration, Instant};

use gpui_kit::{Axis, Pixels, Point, ScrollDelta, TouchPhase, point, px};

/// Ends a gesture on platforms and devices that report no phases.
const GAP: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct AxisLock {
    axis: Option<Axis>,
    touching: bool,
    last: Option<Instant>,
}

impl AxisLock {
    /// Whether fingers are on the trackpad.
    pub fn touching(&self) -> bool {
        self.touching
    }

    /// The part of `delta` that may scroll. A trackpad gesture keeps the axis it
    /// started on until the next one starts, which includes its momentum. A
    /// wheel has no gesture: Shift turns it sideways.
    pub fn filter(
        &mut self,
        delta: ScrollDelta,
        shift: bool,
        phase: TouchPhase,
        now: Instant,
    ) -> ScrollDelta {
        let pixels = match delta {
            ScrollDelta::Pixels(pixels) => pixels,
            ScrollDelta::Lines(l) if shift && l.x == 0. => {
                return ScrollDelta::Lines(point(l.y, 0.));
            }
            other => return other,
        };
        let idle = self.last.is_none_or(|last| now - last > GAP);
        if phase == TouchPhase::Started || (idle && !self.touching) {
            self.axis = None;
        }
        match phase {
            TouchPhase::Started => self.touching = true,
            TouchPhase::Ended | TouchPhase::Cancelled => self.touching = false,
            TouchPhase::Moved => {}
        }
        self.last = Some(now);
        ScrollDelta::Pixels(self.lock(pixels))
    }

    fn lock(&mut self, delta: Point<Pixels>) -> Point<Pixels> {
        if self.axis.is_none() && (delta.x != px(0.) || delta.y != px(0.)) {
            self.axis = Some(if delta.x.abs() > delta.y.abs() {
                Axis::Horizontal
            } else {
                Axis::Vertical
            });
        }
        match self.axis {
            Some(Axis::Horizontal) => point(delta.x, px(0.)),
            Some(Axis::Vertical) => point(px(0.), delta.y),
            None => delta,
        }
    }
}

/// Wheel events this close together are one notch.
const NOTCH: Duration = Duration::from_millis(120);

/// Turns a mouse wheel into whole columns.
#[derive(Default)]
pub struct Notches {
    last: Option<Instant>,
}

impl Notches {
    /// Where the strip goes from `offset` for a wheel turned by `delta`: one
    /// column on, however far it says it moved. `None` while the last step is
    /// still recent.
    pub fn step(
        &mut self,
        delta: f32,
        offset: f32,
        width: f32,
        max: f32,
        now: Instant,
    ) -> Option<f32> {
        if delta == 0. || self.last.is_some_and(|last| now - last < NOTCH) {
            return None;
        }
        self.last = Some(now);
        Some(snap(
            snap(offset, width, max) + delta.signum() * width,
            width,
            max,
        ))
    }
}

/// The narrowest a column gets when the strip overflows.
const MIN_COLUMN: f32 = 480.;

/// The width of every column of a strip that does not fit in `viewport`: a
/// whole number of them fills it, so that every resting place of the strip is
/// a column edge and none is ever cut. `None` while they all fit.
pub fn column_width(wanted: &[f32], viewport: f32) -> Option<f32> {
    (wanted.iter().sum::<f32>() > viewport)
        .then(|| viewport / (viewport / MIN_COLUMN).floor().max(1.))
}

/// The resting place nearest to `offset`, which is zero or negative, as is
/// `-max`, the furthest the strip goes.
pub fn snap(offset: f32, width: f32, max: f32) -> f32 {
    ((offset / width).round() * width).clamp(-max, 0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lock: &mut AxisLock, x: f32, y: f32, phase: TouchPhase, at: Instant) -> (f32, f32) {
        match lock.filter(ScrollDelta::Pixels(point(px(x), px(y))), false, phase, at) {
            ScrollDelta::Pixels(p) => (p.x.into(), p.y.into()),
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_gesture_keeps_its_axis_through_momentum() {
        use TouchPhase::{Ended, Moved, Started};
        let (mut lock, t) = (AxisLock::default(), Instant::now());
        let ms = |n| t + Duration::from_millis(n);
        assert_eq!(run(&mut lock, 0., 0., Started, ms(0)), (0., 0.));
        assert_eq!(run(&mut lock, 2., -9., Moved, ms(10)), (0., -9.));
        // Drifting hard sideways, or resting the fingers, does not unlock.
        assert_eq!(run(&mut lock, 30., -1., Moved, ms(20)), (0., -1.));
        assert_eq!(run(&mut lock, 30., -1., Moved, ms(900)), (0., -1.));
        assert_eq!(run(&mut lock, 0., 0., Ended, ms(910)), (0., 0.));
        assert_eq!(run(&mut lock, 8., -3., Moved, ms(920)), (0., -3.));
        // The next gesture picks again.
        assert_eq!(run(&mut lock, -7., 2., Started, ms(930)), (-7., 0.));
        assert_eq!(run(&mut lock, -1., 20., Moved, ms(940)), (-1., 0.));
    }

    #[test]
    fn without_phases_a_pause_ends_the_gesture() {
        let (mut lock, t) = (AxisLock::default(), Instant::now());
        let moved = TouchPhase::Moved;
        assert_eq!(run(&mut lock, 0., 5., moved, t), (0., 5.));
        assert_eq!(run(&mut lock, 9., 1., moved, t + GAP), (0., 1.));
        assert_eq!(run(&mut lock, 9., 1., moved, t + GAP * 3), (9., 0.));
    }

    #[test]
    fn shift_turns_a_wheel_sideways() {
        let mut lock = AxisLock::default();
        for (given, shift, want) in [
            (point(0., 3.), true, point(3., 0.)),
            (point(3., 0.), true, point(3., 0.)),
            (point(0., 3.), false, point(0., 3.)),
        ] {
            let got = lock.filter(
                ScrollDelta::Lines(given),
                shift,
                TouchPhase::Moved,
                Instant::now(),
            );
            assert!(matches!(got, ScrollDelta::Lines(l) if l == want));
        }
    }

    #[test]
    fn an_overflowing_strip_is_tiled_by_whole_columns() {
        assert_eq!(column_width(&[440., 560.], 1184.), None);
        assert_eq!(column_width(&[440., 560., 440.], 1184.), Some(592.));
        assert_eq!(column_width(&[440., 440.], 400.), Some(400.));
    }

    #[test]
    fn a_wheel_notch_moves_one_column() {
        let (mut notches, t) = (Notches::default(), Instant::now());
        let mut step = |delta, offset, ms| {
            let at = t + Duration::from_millis(ms);
            notches.step(delta, offset, 592., 1184., at)
        };
        assert_eq!(step(-0.1, 0., 0), Some(-592.));
        assert_eq!(step(-3., -592., 50), None);
        assert_eq!(step(-9., -592., 200), Some(-1184.));
        assert_eq!(step(-1., -1184., 400), Some(-1184.));
        assert_eq!(step(1., -1184., 600), Some(-592.));
    }

    #[test]
    fn the_strip_rests_on_a_column_edge() {
        assert_eq!(snap(-250., 592., 1184.), 0.);
        assert_eq!(snap(-400., 592., 1184.), -592.);
        assert_eq!(snap(-1300., 592., 1184.), -1184.);
    }
}
