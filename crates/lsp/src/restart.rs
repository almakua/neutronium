use std::time::Duration;

// crash restarts: delays double from 500ms, give up after `max` attempts
#[derive(Clone, Debug)]
pub struct Backoff {
    pub max: usize,
    attempts: usize,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            max: 3,
            attempts: 0,
        }
    }
}

impl Backoff {
    // the delay before the next restart, `None` once the attempts are used up
    pub fn next_delay(&mut self) -> Option<Duration> {
        if self.attempts >= self.max {
            return None;
        }
        let delay = Duration::from_millis(500 << self.attempts);
        self.attempts += 1;
        Some(delay)
    }

    // a server that ran fine for a while starts fresh next time
    pub fn reset(&mut self) {
        self.attempts = 0;
    }

    pub fn attempts(&self) -> usize {
        self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_restarts_then_stop() {
        let mut b = Backoff::default();
        assert_eq!(b.next_delay(), Some(Duration::from_millis(500)));
        assert_eq!(b.next_delay(), Some(Duration::from_millis(1000)));
        assert_eq!(b.next_delay(), Some(Duration::from_millis(2000)));
        assert_eq!(b.next_delay(), None);
        b.reset();
        assert_eq!(b.next_delay(), Some(Duration::from_millis(500)));
    }
}
