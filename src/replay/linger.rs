//! Keeps finished encoders and sound clients for a while before releasing them.
//!
//! Both have work running on Windows' own threads. Even after they report being done, a last
//! callback can still be on its way, and Windows does not say when it is through. If the object is
//! gone by then, the whole program crashes. This happened about once in a few hundred recordings.

use std::{
    any::Any,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

const REST: Duration = Duration::from_secs(5);

/// COM objects that may be released on any thread, because they live outside any apartment.
struct Resting(Instant, #[expect(dead_code, reason = "only held")] Box<dyn Any>);

unsafe impl Send for Resting {}

static ALL: Mutex<Vec<Resting>> = Mutex::new(Vec::new());

/// Holds on to an object at least until it has rested.
pub fn keep(object: impl Any) {
    ALL.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Resting(Instant::now(), Box::new(object)));
}

/// Releases what has rested. Called when a recording starts, so at most one recording's worth of
/// objects is ever kept.
pub fn release_rested() {
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    let (rested, resting) = all.drain(..).partition(|object| object.0.elapsed() >= REST);
    *all = resting;
    drop(all);
    let rested: Vec<Resting> = rested;
    drop(rested);
}
