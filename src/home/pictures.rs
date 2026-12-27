//! Loads the pictures of clips on a thread of its own: only those wanted right now, and only so
//! many are kept.

use crate::replay::clips::{self, Pixels};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

/// About 0.5 MB each.
const KEPT: usize = 80;
const SIZE: (u32, u32) = (480, 270);

#[derive(Default)]
struct Shared {
    /// The first one is loaded next.
    wanted: Vec<PathBuf>,
    loaded: Vec<(PathBuf, Option<Pixels>)>,
    closed: bool,
}

type Desk = Arc<(Mutex<Shared>, Condvar)>;

fn lock(desk: &Desk) -> MutexGuard<'_, Shared> {
    desk.0.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Pictures {
    desk: Desk,
    /// The pictures and when each was last wanted. `None` for files without one.
    have: HashMap<PathBuf, (Option<Arc<Pixels>>, u64)>,
    round: u64,
}

impl Pictures {
    /// `tell` is called on another thread whenever `collect` has something new.
    pub fn new(tell: impl Fn() + Send + 'static) -> Self {
        Self::with(tell, |path| clips::thumbnail(path, SIZE.0, SIZE.1))
    }

    fn with(
        tell: impl Fn() + Send + 'static,
        load: impl Fn(&Path) -> Option<Pixels> + Send + 'static,
    ) -> Self {
        let desk = Desk::default();
        let theirs = desk.clone();
        thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            loop {
                let mut shared = lock(&theirs);
                while shared.wanted.is_empty() && !shared.closed {
                    shared = theirs.1.wait(shared).unwrap_or_else(PoisonError::into_inner);
                }
                if shared.closed {
                    break;
                }
                let path = shared.wanted.remove(0);
                drop(shared);
                let pixels = load(&path);
                lock(&theirs).loaded.push((path, pixels));
                tell();
            }
            unsafe { CoUninitialize() };
        });
        Self { desk, have: HashMap::new(), round: 0 }
    }

    /// Says what is on screen, which replaces what was wanted before.
    pub fn want<'a>(&mut self, paths: impl Iterator<Item = &'a Path>) {
        self.round += 1;
        let mut missing = vec![];
        for path in paths {
            match self.have.get_mut(path) {
                Some((_, last)) => *last = self.round,
                None => missing.push(path.to_path_buf()),
            }
        }
        lock(&self.desk).wanted = missing;
        self.desk.1.notify_one();
    }

    /// Takes what was loaded. Returns whether there was anything.
    pub fn collect(&mut self) -> bool {
        let loaded = std::mem::take(&mut lock(&self.desk).loaded);
        let any = !loaded.is_empty();
        for (path, pixels) in loaded {
            self.have.insert(path, (pixels.map(Arc::new), self.round));
        }
        while self.have.len() > KEPT {
            let oldest = self.have.iter().min_by_key(|(_, (_, last))| *last);
            let Some(oldest) = oldest.map(|(path, _)| path.clone()) else { break };
            self.have.remove(&oldest);
        }
        any
    }

    pub fn get(&self, path: &Path) -> Option<Arc<Pixels>> {
        self.have.get(path)?.0.clone()
    }

    /// Tries files without a picture again, because Windows may not have been ready.
    pub fn retry(&mut self) {
        self.have.retain(|_, (picture, _)| picture.is_some());
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        lock(&self.desk).closed = true;
        self.desk.1.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn only_what_is_wanted_is_loaded_and_not_everything_is_kept() {
        let (sender, told) = mpsc::channel();
        let load = |path: &Path| {
            let found = path != Path::new("none");
            found.then(|| Pixels { width: 1, height: 1, bgra: vec![0; 4] })
        };
        let mut pictures = Pictures::with(move || sender.send(()).unwrap(), load);
        let names: Vec<PathBuf> = (0..KEPT + 20).map(|i| i.to_string().into()).collect();
        for part in names.chunks(10) {
            pictures.want(part.iter().map(PathBuf::as_path));
            for _ in part {
                told.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            assert!(pictures.collect());
            assert!(part.iter().all(|path| pictures.get(path).is_some()));
        }
        assert_eq!(pictures.have.len(), KEPT);
        assert!(pictures.get(&names[0]).is_none() && pictures.get(&names[KEPT]).is_some());

        // A file without a picture is not asked for again and again.
        for _ in 0..2 {
            pictures.want([Path::new("none")].into_iter());
            let asked = told.recv_timeout(Duration::from_millis(500)).is_ok();
            assert_eq!(pictures.collect(), asked);
            assert!(pictures.have.contains_key(Path::new("none")));
        }
        assert!(told.try_recv().is_err());
        pictures.retry();
        assert!(!pictures.have.contains_key(Path::new("none")));
    }
}
