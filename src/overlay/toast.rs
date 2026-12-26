use std::{
    collections::VecDeque,
    path::PathBuf,
    time::{Duration, Instant},
};

pub const SHOWN_FOR: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Toast {
    pub title: String,
    pub detail: Option<String>,
    /// Good news instead of a problem.
    pub good: bool,
    /// The clip to open when it is clicked.
    pub opens: Option<PathBuf>,
}

/// Toasts with their start times, one after another.
#[derive(Default)]
pub struct ToastQueue {
    scheduled: VecDeque<(Toast, Instant)>,
}

impl ToastQueue {
    /// Shows the toast now, or after those already waiting. Repeats of a waiting toast are dropped.
    pub fn push(&mut self, toast: Toast, now: Instant) {
        self.scheduled.retain(|(_, start)| *start + SHOWN_FOR > now);
        if self.scheduled.iter().any(|(waiting, _)| *waiting == toast) {
            return;
        }
        let start = self.scheduled.back().map_or(now, |(_, last)| *last + SHOWN_FOR);
        self.scheduled.push_back((toast, start));
    }

    /// Takes the shown toast away and brings the waiting ones forward.
    pub fn dismiss(&mut self, now: Instant) -> Option<Toast> {
        let left = self.next_change(now)?;
        let at = self.scheduled.iter().position(|(_, start)| *start + SHOWN_FOR == now + left)?;
        let (toast, _) = self.scheduled.remove(at)?;
        for (_, start) in self.scheduled.iter_mut().skip(at) {
            *start -= left;
        }
        Some(toast)
    }

    /// Empties the queue and returns the newest toast that was still to be seen.
    pub fn withdraw(&mut self, now: Instant) -> Option<Toast> {
        let newest = self.scheduled.drain(..).next_back();
        newest.filter(|(_, start)| *start + SHOWN_FOR > now).map(|(toast, _)| toast)
    }

    pub fn current(&self, now: Instant) -> Option<&Toast> {
        self.active(now).map(|(toast, _)| toast)
    }

    /// Time until `current` next changes.
    pub fn next_change(&self, now: Instant) -> Option<Duration> {
        self.active(now).map(|(_, start)| *start + SHOWN_FOR - now)
    }

    fn active(&self, now: Instant) -> Option<&(Toast, Instant)> {
        self.scheduled.iter().find(|(_, start)| *start <= now && now < *start + SHOWN_FOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn toast(title: &str) -> Toast {
        Toast { title: title.into(), ..Default::default() }
    }

    #[test]
    fn dismissing_brings_the_waiting_ones_forward() {
        let (mut q, now) = (ToastQueue::default(), Instant::now());
        for title in ["a", "b", "c"] {
            q.push(toast(title), now);
        }
        assert_eq!(q.dismiss(now + 1000 * MS), Some(toast("a")));
        assert_eq!(q.current(now + 1000 * MS), Some(&toast("b")));
        assert_eq!(q.next_change(now + 1000 * MS), Some(4000 * MS));
        assert_eq!(q.current(now + 5000 * MS), Some(&toast("c")));
        assert_eq!(q.dismiss(now + 9000 * MS), None);
    }

    #[test]
    fn withdrawing_keeps_only_the_newest_unseen_one() {
        let (mut q, now) = (ToastQueue::default(), Instant::now());
        q.push(toast("a"), now);
        q.push(toast("b"), now);
        assert_eq!(q.withdraw(now + 1000 * MS), Some(toast("b")));
        assert_eq!(q.next_change(now + 1000 * MS), None);
        q.push(toast("c"), now);
        assert_eq!(q.withdraw(now + 4000 * MS), None);
    }

    #[test]
    fn shows_for_4_seconds() {
        let (mut q, now) = (ToastQueue::default(), Instant::now());
        q.push(toast("a"), now);
        assert_eq!(q.current(now), Some(&toast("a")));
        assert_eq!(q.next_change(now), Some(4000 * MS));
        assert_eq!(q.current(now + 3999 * MS), Some(&toast("a")));
        assert_eq!(q.current(now + 4000 * MS), None);
        assert_eq!(q.next_change(now + 4000 * MS), None);
    }

    #[test]
    fn queued_toast_follows_first() {
        let (mut q, now) = (ToastQueue::default(), Instant::now());
        q.push(toast("a"), now);
        q.push(toast("b"), now + 1000 * MS);
        assert_eq!(q.current(now + 3999 * MS), Some(&toast("a")));
        assert_eq!(q.current(now + 4000 * MS), Some(&toast("b")));
        assert_eq!(q.current(now + 7999 * MS), Some(&toast("b")));
        assert_eq!(q.current(now + 8000 * MS), None);
    }

    #[test]
    fn duplicate_of_current_is_dropped() {
        let (mut q, now) = (ToastQueue::default(), Instant::now());
        q.push(toast("a"), now);
        q.push(toast("a"), now + 1000 * MS);
        assert_eq!(q.current(now + 4000 * MS), None);
        q.push(toast("a"), now + 5000 * MS);
        assert_eq!(q.current(now + 5000 * MS), Some(&toast("a")));
    }
}
