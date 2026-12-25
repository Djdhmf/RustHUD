//! Recording time. It stands still while paused, which cuts pauses out of picture and sound alike.

#[derive(Debug, Clone)]
pub struct Clock {
    start: i64,
    /// Finished pauses, oldest first.
    cuts: Vec<(i64, i64)>,
    paused: Option<i64>,
}

impl Clock {
    pub fn new(start: i64) -> Self {
        Self { start, cuts: vec![], paused: None }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    pub fn pause(&mut self, now: i64) {
        self.paused.get_or_insert(now);
    }

    pub fn resume(&mut self, now: i64) {
        if let Some(from) = self.paused.take() {
            self.cuts.push((from, now));
        }
    }

    /// Recording time for a system time, or `None` for a moment that is not recorded. Packets may
    /// arrive late, so this also answers for times before the latest pause.
    pub fn map(&self, time: i64) -> Option<i64> {
        if time < self.start || self.paused.is_some_and(|from| time >= from) {
            return None;
        }
        let mut cut = 0;
        for (from, to) in self.cuts.iter().take_while(|(from, _)| *from <= time) {
            if time < *to {
                return None;
            }
            cut += to - from;
        }
        Some(time - self.start - cut)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_are_cut_out() {
        let mut clock = Clock::new(100);
        assert_eq!((clock.map(99), clock.map(100), clock.map(150)), (None, Some(0), Some(50)));
        clock.pause(200);
        clock.pause(220);
        assert_eq!((clock.map(199), clock.map(200), clock.map(500)), (Some(99), None, None));
        clock.resume(300);
        clock.resume(320);
        assert_eq!((clock.map(299), clock.map(300), clock.map(310)), (None, Some(100), Some(110)));
        clock.pause(400);
        clock.resume(450);
        assert_eq!((clock.map(350), clock.map(425), clock.map(460)), (Some(150), None, Some(210)));
    }
}
