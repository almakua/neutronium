#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

// picks one axis per scroll gesture so diagonal trackpad drift scrolls only one way
#[derive(Default)]
pub struct AxisLock {
    in_gesture: bool,
    locked: Option<Axis>,
}

impl AxisLock {
    pub fn event(&mut self, started: bool, ended: bool, dx: f32, dy: f32) -> Axis {
        if started {
            self.in_gesture = true;
            self.locked = None;
        }
        let dominant = if dx.abs() > dy.abs() {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        let axis = if self.in_gesture {
            if self.locked.is_none() && (dx != 0. || dy != 0.) {
                self.locked = Some(dominant);
            }
            self.locked.unwrap_or(dominant)
        } else {
            dominant
        };
        if ended {
            self.in_gesture = false;
            self.locked = None;
        }
        axis
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_to_first_dominant_axis() {
        let mut lock = AxisLock::default();
        assert_eq!(lock.event(true, false, 0., 0.), Axis::Vertical);
        assert_eq!(lock.event(false, false, 5., 1.), Axis::Horizontal);
        assert_eq!(lock.event(false, false, 1., 9.), Axis::Horizontal);
        assert_eq!(lock.event(false, true, 0., 3.), Axis::Horizontal);
        assert_eq!(lock.event(true, false, 1., 4.), Axis::Vertical);
        assert_eq!(lock.event(false, false, 8., 1.), Axis::Vertical);
    }

    #[test]
    fn wheel_uses_each_event() {
        let mut lock = AxisLock::default();
        assert_eq!(lock.event(false, false, 4., 1.), Axis::Horizontal);
        assert_eq!(lock.event(false, false, 1., 4.), Axis::Vertical);
    }
}
