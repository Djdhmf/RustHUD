//! Writes a long recording to disk on a thread of its own, so that a slow disk never holds up the
//! picture.

use super::{
    SECOND, clips,
    fragments::Fragments,
    quality::Quality,
    ring::{Packet, Picture, Track, VideoFormat},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};

/// Times in the index have 32 bits, which is enough for 13 hours. A new file starts before that.
const LONGEST: i64 = 12 * 3600 * SECOND;
/// Recording ends while there is still this much space, so that Windows and the game keep some.
const SPARE: u64 = 1 << 30;
/// What may wait for a slow disk in memory: a minute or two.
const MOST_WAITING: usize = 256 << 20;
/// How often to look at the free space and to make sure that everything is on the disk.
const LOOK_AFTER: Duration = Duration::from_secs(5);
/// How long the last pictures and sounds may take to arrive after stopping.
const LAST_ONES: Duration = Duration::from_millis(700);

pub struct Options {
    pub root: PathBuf,
    pub game: String,
    pub quality: Quality,
}

/// How far a recording is, for showing it.
#[derive(Debug, Default)]
pub struct Progress {
    length: AtomicI64,
    bytes: AtomicU64,
    waiting: AtomicUsize,
}

impl Progress {
    pub fn length(&self) -> i64 {
        self.length.load(Relaxed)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Relaxed)
    }
}

/// Why a recording ended by itself.
#[derive(Debug, thiserror::Error)]
pub enum Fault {
    #[error("the disk is nearly full")]
    NearlyFull,
    #[error("the disk is too slow")]
    TooSlow,
    #[error("the video encoder is not available")]
    NoEncoder,
    #[error("the file cannot be written: {0}")]
    File(#[from] io::Error),
}

/// A finished recording.
#[derive(Debug)]
pub struct Done {
    /// Usually one. The picture's size may change, and nothing gets longer than twelve hours.
    pub files: Vec<PathBuf>,
    pub length: i64,
    pub bytes: u64,
    pub fault: Option<Fault>,
}

enum Message {
    Format(VideoFormat),
    Picture(Picture),
    Sound(Track, Packet),
    /// Keep what was recorded before this moment.
    Stop(Option<i64>),
    Fail(Fault),
}

/// The recorder's end of a long recording. Dropping it finishes the file.
pub struct Feed {
    pub quality: Quality,
    sender: Sender<Message>,
    progress: Arc<Progress>,
    /// The format last sent, and whether a keyframe has followed it.
    format: Option<VideoFormat>,
    running: bool,
}

impl Feed {
    /// Starts the thread, which calls `done` at its end.
    pub fn start(
        options: Options,
        done: impl FnOnce(Done) + Send + 'static,
    ) -> (Self, JoinHandle<()>) {
        let (sender, receiver) = mpsc::channel();
        let progress = Arc::new(Progress::default());
        let quality = options.quality;
        let shown = progress.clone();
        let thread = thread::spawn(move || done(Writer::new(options, shown).run(&receiver)));
        (Self { quality, sender, progress, format: None, running: false }, thread)
    }

    pub fn progress(&self) -> Arc<Progress> {
        self.progress.clone()
    }

    /// Whether the next picture should be a keyframe, because nothing can start without one.
    pub fn wants_key(&self) -> bool {
        !self.running
    }

    /// Takes the next picture and says whether the recording goes on.
    pub fn picture(&mut self, format: Option<VideoFormat>, picture: Picture) -> bool {
        if let Some(format) = format.filter(|format| self.format.as_ref() != Some(format)) {
            self.running = false;
            self.format = Some(format.clone());
            if self.sender.send(Message::Format(format)).is_err() {
                return false;
            }
        }
        self.running |= picture.key && self.format.is_some();
        !self.running || self.send(picture.data.len(), Message::Picture(picture))
    }

    pub fn sound(&self, track: Track, packet: Packet) -> bool {
        self.send(packet.data.len(), Message::Sound(track, packet))
    }

    fn send(&self, len: usize, message: Message) -> bool {
        if self.progress.waiting.fetch_add(len, Relaxed) > MOST_WAITING {
            self.fail(Fault::TooSlow);
            return false;
        }
        self.sender.send(message).is_ok()
    }

    pub fn stop(&self, time: Option<i64>) {
        let _ = self.sender.send(Message::Stop(time));
    }

    pub fn fail(&self, fault: Fault) {
        let _ = self.sender.send(Message::Fail(fault));
    }
}

struct Writer {
    options: Options,
    progress: Arc<Progress>,
    format: Option<VideoFormat>,
    /// The file being written, under the name it has until it is finished.
    file: Option<(Fragments, PathBuf)>,
    /// Sound that arrived before the first picture.
    early: Vec<(Track, Packet)>,
    looked: Instant,
    done: Done,
}

impl Writer {
    fn new(options: Options, progress: Arc<Progress>) -> Self {
        let done = Done { files: vec![], length: 0, bytes: 0, fault: None };
        let looked = Instant::now();
        Self { options, progress, format: None, file: None, early: vec![], looked, done }
    }

    fn run(mut self, receiver: &Receiver<Message>) -> Done {
        let mut fault = self.record(receiver).err();
        if let Err(error) = self.close() {
            fault.get_or_insert(error);
        }
        self.done.fault = fault;
        self.done
    }

    fn record(&mut self, receiver: &Receiver<Message>) -> Result<(), Fault> {
        let mut stop: Option<(i64, Instant)> = None;
        let (mut seen, mut heard) = (false, false);
        loop {
            let wait = stop.map_or(Duration::MAX, |(_, until)| {
                until.saturating_duration_since(Instant::now())
            });
            let message = match receiver.recv_timeout(wait) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return Ok(()),
            };
            let last = stop.map_or(i64::MAX, |(time, _)| time);
            match message {
                Message::Format(format) => {
                    self.close()?;
                    self.format = Some(format);
                }
                Message::Picture(picture) => {
                    self.progress.waiting.fetch_sub(picture.data.len(), Relaxed);
                    if picture.time <= last {
                        self.picture(picture)?;
                    } else {
                        seen = true;
                    }
                }
                Message::Sound(track, packet) => {
                    self.progress.waiting.fetch_sub(packet.data.len(), Relaxed);
                    if packet.time > last {
                        // The combined track comes last of a moment's four.
                        heard |= track == Track::All;
                    } else if let Some((file, _)) = &mut self.file {
                        file.sound(track, packet);
                    } else {
                        self.early.push((track, packet));
                        // A second is plenty until the first picture comes.
                        if self.early.len() > 200 {
                            self.early.remove(0);
                        }
                    }
                }
                Message::Stop(time) => {
                    // Without a time the recording is paused, and nothing more is on its way.
                    let Some(time) = time else { return Ok(()) };
                    stop.get_or_insert((time, Instant::now() + LAST_ONES));
                }
                Message::Fail(fault) => return Err(fault),
            }
            if seen && heard {
                return Ok(());
            }
        }
    }

    fn picture(&mut self, picture: Picture) -> Result<(), Fault> {
        let is_long = |file: &Fragments| file.length() >= LONGEST;
        if picture.key && self.file.as_ref().is_some_and(|(file, _)| is_long(file)) {
            self.close()?;
        }
        if self.file.is_none() {
            let Some(format) = self.format.clone().filter(|_| picture.key) else { return Ok(()) };
            self.look()?;
            let (file, path) = create(&self.options.root, &self.options.game, &clips::stamp())?;
            let mut file = match Fragments::new(file, format, picture.time) {
                Ok(file) => file,
                Err(error) => {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
            };
            for (track, packet) in self.early.drain(..) {
                file.sound(track, packet);
            }
            self.file = Some((file, path));
        }
        let Some((file, _)) = &mut self.file else { return Ok(()) };
        file.picture(picture)?;
        self.progress.length.store(self.done.length + file.length(), Relaxed);
        self.progress.bytes.store(self.done.bytes + file.size(), Relaxed);
        if self.looked.elapsed() > LOOK_AFTER {
            file.sync()?;
            self.look()?;
        }
        Ok(())
    }

    /// Stops in time when the disk fills up, whoever fills it.
    fn look(&mut self) -> Result<(), Fault> {
        self.looked = Instant::now();
        match free_space(&self.options.root) {
            Some(free) if free < SPARE => Err(Fault::NearlyFull),
            _ => Ok(()),
        }
    }

    /// Finishes the current file and gives it its final name.
    fn close(&mut self) -> Result<(), Fault> {
        let Some((file, path)) = self.file.take() else { return Ok(()) };
        let (length, bytes) = (file.length(), file.size());
        let finished = file.finish();
        let (length, bytes) = *finished.as_ref().unwrap_or(&(length, bytes));
        self.done.length += length;
        self.done.bytes += bytes;
        // An unfinished file still plays, so it is kept either way.
        self.done.files.push(settle(&path).unwrap_or(path));
        finished?;
        Ok(())
    }
}

/// Creates the file under a name that says it is unfinished.
fn create(root: &Path, game: &str, stamp: &str) -> io::Result<(fs::File, PathBuf)> {
    let folder = root.join(clips::folder_name(game));
    fs::create_dir_all(&folder)?;
    for number in 1..1000 {
        let path = folder.join(clips::numbered(stamp, number, clips::UNFINISHED));
        match fs::File::create_new(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            file => return Ok((file?, path)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Gives a finished file its final name without replacing another one.
fn settle(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let stamp = name.strip_suffix(clips::UNFINISHED)?;
    let free = (1..1000).map(|number| path.with_file_name(clips::numbered(stamp, number, ".mp4")));
    let path_to = free.into_iter().find(|path| !path.exists())?;
    fs::rename(path, &path_to).ok()?;
    Some(path_to)
}

fn free_space(path: &Path) -> Option<u64> {
    let mut free = 0;
    // The folder itself may not exist yet.
    let there = path.ancestors().find(|path| path.exists())?;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(there), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{BLOCK, frames_to_time, movie::Movie, ring::Codec};

    fn format(width: u32) -> VideoFormat {
        let headers = vec![vec![0x67, 100, 0, 51, 9], vec![0x68, 1, 2]];
        VideoFormat { codec: Codec::H264, width, height: 720, headers }
    }

    fn picture(i: i64) -> Picture {
        Picture { time: i * SECOND / 60, key: i % 60 == 0, data: vec![1; 50].into() }
    }

    fn start(root: &Path) -> (Feed, JoinHandle<()>, Receiver<Done>) {
        let (tell, told) = mpsc::channel();
        let options =
            Options { root: root.into(), game: "A: B".into(), quality: Quality::default() };
        let (feed, thread) = Feed::start(options, move |done| tell.send(done).unwrap());
        (feed, thread, told)
    }

    fn sound(feed: &Feed, packets: std::ops::Range<i64>) {
        for i in packets {
            let time = frames_to_time(i * BLOCK as i64);
            for track in [Track::Game, Track::All] {
                feed.sound(track, Packet { time, silent: false, data: vec![2; 9].into() });
            }
        }
    }

    #[test]
    fn it_starts_with_a_keyframe_and_ends_where_it_was_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut feed, _, told) = start(dir.path());
        assert!(feed.wants_key());
        for i in 30..=180 {
            assert!(feed.picture((i == 30 || i == 60).then(|| format(1280)), picture(i)));
            assert_eq!(feed.wants_key(), i < 60);
        }
        sound(&feed, 40..100);
        // The rest arrives after stopping: what belongs before that moment is still taken.
        feed.stop(Some(200 * SECOND / 60));
        (181..=201).for_each(|i| _ = feed.picture(None, picture(i)));
        sound(&feed, 100..170);
        let done = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(done.fault.is_none(), "{:?}", done.fault);
        // From picture 60 to 200, both included.
        assert!((done.length - 141 * SECOND / 60).abs() < 100, "{}", done.length);
        let [file] = &done.files[..] else { panic!("{:?}", done.files) };
        assert!(file.starts_with(dir.path().join("A B")));
        assert!(!file.to_string_lossy().contains("recording"));
        assert_eq!(done.bytes, fs::metadata(file).unwrap().len());
        let movie = Movie::open(file).unwrap();
        assert_eq!((movie.pictures.len(), movie.parts()), (141, vec![Track::Game]));
        assert!(movie.sound[0].1.last().unwrap().time > done.length - SECOND / 20);
    }

    #[test]
    fn a_new_size_starts_a_new_file_and_a_lost_recorder_finishes_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut feed, thread, told) = start(dir.path());
        for i in 0..240 {
            let format = (i % 60 == 0).then(|| format(if i < 120 { 1280 } else { 1920 }));
            assert!(feed.picture(format, picture(i)));
        }
        drop(feed);
        thread.join().unwrap();
        let done = told.recv().unwrap();
        assert!(done.fault.is_none());
        let widths: Vec<_> =
            done.files.iter().map(|file| Movie::open(file).unwrap().format.width).collect();
        assert_eq!(widths, [1280, 1920]);
        assert!((done.length - 4 * SECOND).abs() < 100);
    }

    #[test]
    fn paused_empty_and_impossible_recordings_end_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let (feed, _, told) = start(dir.path());
        feed.stop(None);
        let done = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(done.files.is_empty() && done.fault.is_none() && done.length == 0);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        fs::write(dir.path().join("file"), "").unwrap();
        let (mut feed, _, told) = start(&dir.path().join("file"));
        feed.picture(Some(format(1280)), picture(0));
        let done = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(done.files.is_empty() && matches!(done.fault, Some(Fault::File(_))));

        let (mut feed, _, told) = start(dir.path());
        (0..130).for_each(|i| _ = feed.picture((i == 0).then(|| format(1280)), picture(i)));
        feed.fail(Fault::TooSlow);
        let done = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(done.fault, Some(Fault::TooSlow)));
        assert_eq!(Movie::open(&done.files[0]).unwrap().pictures.len(), 130, "it is kept");
    }

    #[test]
    fn a_finished_file_never_replaces_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let (_, path) = create(dir.path(), "Game", "now").unwrap();
        assert_eq!(path, dir.path().join("Game").join("now.recording.mp4"));
        fs::write(dir.path().join("Game").join("now.mp4"), "a clip").unwrap();
        assert_eq!(clips::recent(dir.path(), 5).len(), 1, "unfinished ones are not shown");
        let settled = settle(&path).unwrap();
        assert_eq!(settled, dir.path().join("Game").join("now (2).mp4"));
        assert_eq!(fs::read(dir.path().join("Game").join("now.mp4")).unwrap(), b"a clip");
        assert!(free_space(dir.path()).unwrap() > 0);
        assert!(free_space(&dir.path().join("not").join("there")).is_some());
    }
}
