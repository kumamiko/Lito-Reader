//! A short, interruptible transition for discrete PDF wheel and zoom steps.
//! The host supplies a clock. There is no polling while the view is stationary.
use crate::{
    app::App,
    history::Zoom,
    view::{View, ZoomAnchor},
};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(110);
#[derive(Clone, Copy)]
enum Axis {
    Vertical,
    Horizontal,
    Zoom(ZoomAnchor),
}

#[derive(Clone, Copy)]
pub struct Motion {
    axis: Axis,
    from: f64,
    to: f64,
    start: Instant,
}

impl Motion {
    fn target(prev: Option<Self>, axis: Axis, from: f64, direction: f64) -> f64 {
        if let Some(old) = prev
            && std::mem::discriminant(&axis) == std::mem::discriminant(&old.axis)
            && (old.to - from) * direction > 0.
        {
            // Keep outstanding steps in the same direction. On reversal
            // start at the visible position so the old target cannot pull back.
            return old.to;
        }
        from
    }
    pub fn scroll(
        v: &View,
        prev: Option<Self>,
        delta: i32,
        horizontal: bool,
        now: Instant,
    ) -> Option<Self> {
        let (axis, from, min, max) = if horizontal {
            let max = f64::from(v.horizontal_limit());
            (
                Axis::Horizontal,
                f64::from(v.pan).clamp(-max, max),
                -max,
                max,
            )
        } else {
            (Axis::Vertical, v.y as f64, 0., v.max_y as f64)
        };
        let distance = f64::from(delta);
        let base = Self::target(prev, axis, from, distance);
        let to = (base + distance).clamp(min, max);
        (to != from).then_some(Self {
            axis,
            from,
            to,
            start: now,
        })
    }
    pub fn zoom(
        v: &View,
        prev: Option<Self>,
        factor: f64,
        point: Option<(i32, i32)>,
        now: Instant,
    ) -> Option<Self> {
        let axis = Axis::Zoom(v.zoom_anchor(point));
        let from = match v.zoom {
            Zoom::Percent(p) => p,
            _ => v.percent(),
        };
        let base = Self::target(prev, axis, from, factor - 1.);
        let to = ((base * factor).clamp(10., 800.) * 10.).round() / 10.;
        (to != from).then_some(Self {
            axis,
            from,
            to,
            start: now,
        })
    }
    // Sample slightly ahead on input so even the first message moves the page.
    // Use elapsed time rather than counting frames, including under load.
    pub fn step(&self, app: &mut App, now: Instant) -> bool {
        let Some(book) = app.book.as_ref() else {
            return false;
        };
        if book.epub.is_some() {
            return false;
        }
        let v = &book.view;
        let elapsed = now.saturating_duration_since(self.start) + Duration::from_millis(8);
        let fraction = (elapsed.as_secs_f64() / DURATION.as_secs_f64()).min(1.);
        let remaining = 1. - fraction;
        let value = self.to + (self.from - self.to) * remaining * remaining;
        let more = elapsed < DURATION;
        match self.axis {
            Axis::Vertical => {
                app.pan_to(value.round() as i64, v.pan);
            }
            Axis::Horizontal => {
                app.pan_to(v.y, value.round() as i32);
            }
            Axis::Zoom(anchor) => {
                let target = Zoom::Percent(value);
                if v.zoom != target {
                    app.change_for(more, |v| v.zoom_from(target, anchor));
                }
            }
        }
        more
    }
    pub fn finish(self, app: &mut App) {
        self.step(app, self.start + DURATION);
    }
}
