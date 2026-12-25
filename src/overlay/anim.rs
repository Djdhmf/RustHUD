use std::time::{Duration, Instant};

/// Moves between closed (0) and open (1) with a cubic ease-out, and can turn around midway.
pub struct Transition {
    duration: Duration,
    open: bool,
    from: f32,
    started: Option<Instant>,
}

impl Transition {
    pub fn new(duration: Duration) -> Self {
        Self { duration, open: false, from: 0.0, started: None }
    }

    pub fn set_duration(&mut self, duration: Duration) {
        self.duration = duration;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn retarget(&mut self, open: bool, now: Instant) {
        if open != self.open {
            self.from = self.value(now);
            self.open = open;
            self.started = Some(now);
        }
    }

    pub fn value(&self, now: Instant) -> f32 {
        let target = if self.open { 1.0 } else { 0.0 };
        if self.is_done(now) {
            return target;
        }
        let elapsed = self.started.map_or(Duration::ZERO, |s| now.saturating_duration_since(s));
        let left = 1.0 - elapsed.as_secs_f32() / self.duration.as_secs_f32();
        target + (self.from - target) * left.powi(3)
    }

    pub fn is_done(&self, now: Instant) -> bool {
        self.started.is_none_or(|started| now.saturating_duration_since(started) >= self.duration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn opening() -> (Transition, Instant) {
        let start = Instant::now();
        let mut t = Transition::new(140 * MS);
        t.retarget(true, start);
        (t, start)
    }

    #[test]
    fn reaches_target_at_140ms() {
        let (t, start) = opening();
        assert_eq!(t.value(start), 0.0);
        assert!(!t.is_done(start + 139 * MS));
        assert_eq!(t.value(start + 140 * MS), 1.0);
        assert!(t.is_done(start + 140 * MS));
    }

    #[test]
    fn eases_out() {
        let (t, start) = opening();
        assert!(t.value(start + 70 * MS) > 0.5);
    }

    #[test]
    fn reversal_is_continuous() {
        let (mut t, start) = opening();
        let turn = start + 60 * MS;
        let before = t.value(turn);
        assert!(before > 0.1);
        t.retarget(false, turn);
        assert!((t.value(turn) - before).abs() < 0.001);
        assert_eq!(t.value(turn + 140 * MS), 0.0);
    }

    #[test]
    fn repeating_the_same_target_does_not_restart() {
        let (mut t, start) = opening();
        t.retarget(true, start + 100 * MS);
        assert!(t.is_done(start + 140 * MS));
    }

    #[test]
    fn zero_duration_is_instant() {
        let now = Instant::now();
        let mut t = Transition::new(Duration::ZERO);
        t.retarget(true, now);
        assert_eq!(t.value(now), 1.0);
        assert!(t.is_done(now));
    }

    #[test]
    fn starts_closed_and_settled() {
        let t = Transition::new(140 * MS);
        assert_eq!(t.value(Instant::now()), 0.0);
        assert!(t.is_done(Instant::now()));
    }
}
