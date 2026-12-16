use std::time::Instant;
pub struct Timer {
    pub active: Option<i64>,
    pub remaining: u64,
    pub running: bool,
    pub last: Instant,
}
impl Timer {
    pub fn advance(&mut self, now: Instant) -> bool {
        if !self.running {
            return false;
        }
        let elapsed = now.saturating_duration_since(self.last).as_secs();
        if elapsed == 0 {
            return false;
        }
        self.remaining = self.remaining.saturating_sub(elapsed);
        self.last += std::time::Duration::from_secs(elapsed);
        if self.remaining == 0 {
            self.running = false;
            true
        } else {
            false
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn elapsed_time_is_monotonic_and_pause_does_not_consume_time() {
        let start = Instant::now();
        let mut timer = Timer {
            active: Some(1),
            remaining: 25,
            running: true,
            last: start,
        };
        assert!(!timer.advance(start + Duration::from_secs(10)));
        assert_eq!(timer.remaining, 15);
        timer.running = false;
        assert!(!timer.advance(start + Duration::from_secs(40)));
        assert_eq!(timer.remaining, 15);
        timer.last = start + Duration::from_secs(40);
        timer.running = true;
        assert!(timer.advance(start + Duration::from_secs(60)));
        assert_eq!(timer.remaining, 0);
        assert!(!timer.running);
    }
}
