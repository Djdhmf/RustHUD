//! A video file that grows while it is recorded. Every fragment can be played as soon as it is
//! written, so a crash or a power cut costs a second, not the match. Closing it adds one ordinary
//! index and turns everything before it into plain data, without copying anything.

use super::{
    BLOCK, SECOND,
    mp4::{Bytes, Chunk, Contents, Entry, PICTURE_SCALE, Plan, scale},
    ring::{Packet, Picture, Track, VideoFormat},
    time_to_frames,
};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
};

/// Where the 16 bytes are that change when the file is closed: right after the file type.
const TURN: u64 = HEAD.len() as u64;
pub const HEAD: &[u8; 32] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2iso5mp41";

pub struct Fragments {
    file: File,
    contents: Contents,
    chunks: Vec<Chunk>,
    /// The file's length so far.
    size: u64,
    number: u32,
    pictures: Vec<Picture>,
    sound: [Vec<Packet>; 4],
    /// Which tracks ever made a sound.
    heard: [bool; 4],
}

impl Fragments {
    /// Starts at the time of the first picture, which has to be a keyframe.
    pub fn new(mut file: File, format: VideoFormat, start: i64) -> io::Result<Self> {
        let sound = Track::ALL.map(|track| (track, vec![])).into();
        let contents = Contents { format, start, end: start, pictures: vec![], sound };
        let mut head = Bytes::default();
        head.raw(HEAD);
        head.boxed(b"free", |b| b.zeros(8));
        head.raw(&Plan { order: vec![], data_len: 0 }.index(&contents, 0));
        file.write_all(&head.0)?;
        Ok(Self {
            file,
            contents,
            chunks: vec![],
            size: head.0.len() as u64,
            number: 0,
            pictures: vec![],
            sound: Default::default(),
            heard: [false; 4],
        })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// How long the written part is.
    pub fn length(&self) -> i64 {
        self.contents.end - self.contents.start
    }

    /// Takes a picture. A keyframe first writes everything before it.
    pub fn picture(&mut self, picture: Picture) -> io::Result<()> {
        if picture.key && !self.pictures.is_empty() {
            self.write(picture.time)?;
        }
        self.pictures.push(picture);
        Ok(())
    }

    pub fn sound(&mut self, track: Track, packet: Packet) {
        if packet.time >= self.contents.start {
            self.heard[track as usize] |= !packet.silent;
            self.sound[track as usize].push(packet);
        }
    }

    /// Appends one fragment that lasts until `end`.
    fn write(&mut self, end: i64) -> io::Result<()> {
        let times = self.pictures.iter().map(|picture| picture.time).chain([end]);
        let starts: Vec<i64> =
            times.map(|time| scale(time - self.contents.start, PICTURE_SCALE)).collect();
        let header = |first: u32| {
            let mut offset = first;
            let mut b = Bytes::default();
            b.boxed(b"moof", |b| {
                b.full(b"mfhd", 0, 0, |b| b.u32(self.number + 1));
                b.boxed(b"traf", |b| {
                    // Offsets count from the start of this fragment.
                    b.full(b"tfhd", 0, 0x02_0000, |b| b.u32(1));
                    b.full(b"tfdt", 1, 0, |b| b.u64(starts[0] as u64));
                    b.full(b"trun", 0, 0x701, |b| {
                        b.u32(self.pictures.len() as u32);
                        b.u32(offset);
                        for (i, picture) in self.pictures.iter().enumerate() {
                            b.u32((starts[i + 1] - starts[i]) as u32);
                            b.u32(picture.data.len() as u32);
                            b.u32(if picture.key { 0x0200_0000 } else { 0x0101_0000 });
                            offset += picture.data.len() as u32;
                        }
                    });
                });
                for (number, packets) in self.sound.iter().enumerate() {
                    let Some(sound) = packets.first() else { continue };
                    b.boxed(b"traf", |b| {
                        b.full(b"tfhd", 0, 0x02_0008, |b| {
                            b.u32(number as u32 + 2);
                            b.u32(BLOCK as u32);
                        });
                        let start = time_to_frames(sound.time - self.contents.start);
                        b.full(b"tfdt", 1, 0, |b| b.u64(start as u64));
                        b.full(b"trun", 0, 0x201, |b| {
                            b.u32(packets.len() as u32);
                            b.u32(offset);
                            for packet in packets {
                                b.u32(packet.data.len() as u32);
                                offset += packet.data.len() as u32;
                            }
                        });
                    });
                }
            });
            (b.0, offset - first)
        };
        // Offsets take the same space whatever their value.
        let len = header(0).0.len() as u32 + 8;
        let (mut out, data) = header(len);
        out.extend((data + 8).to_be_bytes());
        out.extend(b"mdat");
        let pictures = self.pictures.iter().map(|picture| &picture.data);
        let packets = self.sound.iter().flatten().map(|packet| &packet.data);
        pictures.chain(packets).for_each(|data| out.extend(&data[..]));
        if let Err(error) = self.file.write_all(&out) {
            // What was written before stays good. A full disk needs the space for the index.
            let _ = self.file.set_len(self.size);
            let _ = self.file.seek(SeekFrom::Start(self.size));
            return Err(error);
        }

        // Written, so now it belongs into the index.
        let mut offset = self.size + len as u64;
        self.size += out.len() as u64;
        self.number += 1;
        self.contents.end = end;
        let mut add = |track: usize, all: &mut Vec<Entry>, new: Vec<Entry>| {
            if !new.is_empty() {
                self.chunks.push(Chunk { track, first: all.len(), count: new.len(), offset });
                offset += new.iter().map(|entry| entry.len as u64).sum::<u64>();
                all.extend(new);
            }
        };
        let picture = |p: Picture| Entry { time: p.time, len: p.data.len() as u32, key: p.key };
        add(0, &mut self.contents.pictures, self.pictures.drain(..).map(picture).collect());
        for (i, packets) in self.sound.iter_mut().enumerate() {
            let packet = |p: Packet| Entry { time: p.time, len: p.data.len() as u32, key: true };
            let new = packets.drain(..).map(packet).collect();
            add(i + 1, &mut self.contents.sound[i].1, new);
        }
        Ok(())
    }

    /// Writes the rest and makes it an ordinary file, without tracks that never made a sound.
    /// When this fails, the file still plays as fragments.
    pub fn finish(mut self) -> io::Result<(i64, u64)> {
        let mut result = Ok(());
        if let Some(last) = self.pictures.last().map(|picture| picture.time) {
            // The last picture is shown for as long as the one before it.
            let before = self.pictures.iter().rev().nth(1).map(|picture| picture.time);
            let end = last + before.map_or(SECOND / 60, |before| last - before);
            self.sound.iter_mut().for_each(|packets| packets.retain(|packet| packet.time < end));
            result = self.write(end);
        }
        let Self { mut file, mut contents, chunks, size, heard, .. } = self;
        let mut places = [Some(0), None, None, None, None];
        let mut kept = 0;
        for (i, heard) in heard.into_iter().enumerate() {
            if heard && !contents.sound[i].1.is_empty() {
                kept += 1;
                places[i + 1] = Some(kept);
            }
        }
        let mut number = 0;
        contents.sound.retain(|_| {
            number += 1;
            places[number].is_some()
        });
        let order = chunks.into_iter();
        let order = order.filter_map(|chunk| Some(Chunk { track: places[chunk.track]?, ..chunk }));
        let index = Plan { order: order.collect(), data_len: 0 }.index(&contents, 0);
        file.write_all(&index)?;
        // The index has to be safe on the disk before the old one goes away.
        file.sync_data()?;
        let mut turn = Vec::from(1u32.to_be_bytes());
        turn.extend(b"mdat");
        turn.extend((size - TURN).to_be_bytes());
        file.seek(SeekFrom::Start(TURN))?;
        file.write_all(&turn)?;
        file.sync_data()?;
        result.map(|()| (contents.end - contents.start, size + index.len() as u64))
    }

    /// Hands what was written to the disk, so that a power cut cannot take it.
    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{frames_to_time, movie::Movie, ring::Codec};
    use std::{fs, path::Path, process::Command};

    fn tool(name: &str, args: &[&str]) -> Option<String> {
        let output = Command::new(name).args(args).output().ok()?;
        let errors = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success() && errors.is_empty(), "{name}: {errors}");
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn format() -> VideoFormat {
        let headers = vec![vec![0x67, 100, 0, 51, 9], vec![0x68, 1, 2]];
        VideoFormat { codec: Codec::H264, width: 1280, height: 720, headers }
    }

    const START: i64 = 7 * SECOND;

    /// Three and a half seconds at 60 pictures a second. Only the microphone stays silent.
    fn record(path: &Path) -> Fragments {
        let file = File::create_new(path).unwrap();
        let mut film = Fragments::new(file, format(), START).unwrap();
        let mut packet = 0;
        for i in 0..210 {
            let time = START + i * SECOND / 60;
            let data = vec![i as u8; 30 + i as usize].into();
            film.picture(Picture { time, key: i % 60 == 0, data }).unwrap();
            while frames_to_time(packet * BLOCK as i64) < time {
                for track in Track::ALL {
                    let time = frames_to_time(packet * BLOCK as i64);
                    let data = vec![packet as u8; 10 + track as usize].into();
                    film.sound(track, Packet { time, silent: track == Track::Mic, data });
                }
                packet += 1;
            }
        }
        film
    }

    #[test]
    fn a_finished_film_is_an_ordinary_file_with_everything_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        let (length, size) = record(&path).finish().unwrap();
        assert_eq!(size, fs::metadata(&path).unwrap().len());
        assert!((length - 35 * SECOND / 10).abs() < 100, "{length}");

        let movie = Movie::open(&path).unwrap();
        assert_eq!(movie.format, format());
        assert_eq!((movie.pictures.len(), movie.parts()), (210, vec![Track::Game, Track::Discord]));
        assert!((movie.length - length).abs() < 1000);
        for (i, picture) in movie.pictures.iter().enumerate() {
            assert!((picture.time - i as i64 * SECOND / 60).abs() < 1000);
            assert_eq!(picture.key, i % 60 == 0);
            assert_eq!(movie.read(picture).unwrap(), vec![i as u8; 30 + i]);
        }
        for (track, packets) in &movie.sound {
            // The first packet that starts after the first picture.
            let first = (0..).find(|i| frames_to_time(i * BLOCK as i64) >= START).unwrap();
            for (i, packet) in packets.iter().enumerate() {
                let number = first + i as i64;
                let time = frames_to_time(number * BLOCK as i64) - START;
                assert!((packet.time - time).abs() < 1000, "{} {time}", packet.time);
                assert_eq!(movie.read(packet).unwrap(), vec![number as u8; 10 + *track as usize]);
            }
            assert!(packets.last().unwrap().time > length - SECOND / 20);
        }
    }

    /// Offsets need more than 32 bits here, and the index has over 800,000 entries.
    #[test]
    #[ignore = "writes a file of 4.5 GB to the temporary folder and deletes it"]
    fn an_hour_and_more_than_four_gigabytes_fit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        let mut film = Fragments::new(File::create_new(&path).unwrap(), format(), 0).unwrap();
        // One unit of filler, which every reader skips.
        let mut data = 19_996u32.to_be_bytes().to_vec();
        data.resize(20_000, 0xFF);
        data[4] = 12;
        let (data, small) = (data.into(), vec![8; 300].into());
        let (data, small): (std::sync::Arc<[u8]>, std::sync::Arc<[u8]>) = (data, small);
        let mut packet = 0;
        for i in 0..216_000 {
            let time = i * SECOND / 60;
            film.picture(Picture { time, key: i % 60 == 0, data: data.clone() }).unwrap();
            while frames_to_time(packet * BLOCK as i64) <= time {
                let time = frames_to_time(packet * BLOCK as i64);
                for track in Track::ALL {
                    film.sound(track, Packet { time, silent: false, data: small.clone() });
                }
                packet += 1;
            }
        }
        let closing = std::time::Instant::now();
        let (length, size) = film.finish().unwrap();
        println!("closed in {:?}, {size} bytes", closing.elapsed());
        assert_eq!((length / SECOND, size > 4 << 30), (3600, true));
        let path = path.display().to_string();
        // Quiet, because these are not real pictures. Times, counts and sizes are what matters.
        let fields = "stream=nb_frames,duration:format=duration";
        let args = ["-v", "quiet", "-show_entries", fields, "-of", "csv=p=0", &path];
        let Some(text) = tool("ffprobe", &args) else { return };
        println!("{text}");
        assert!(text.starts_with("3600.000000,216000"), "{text}");
        // The very last picture, far behind the first four gigabytes.
        let args = ["-v", "quiet", "-read_intervals", "3599.5%", "-select_streams", "v"];
        let entry = ["-show_entries", "packet=pts_time,size", "-of", "csv=p=0", &path];
        let text = tool("ffprobe", &[&args[..], &entry].concat()).unwrap();
        let last = text.lines().last().unwrap();
        assert!(last.starts_with("3599.98") && last.contains(",20000"), "{last}");
    }

    #[test]
    fn a_film_without_pictures_after_the_first_still_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        let mut film = Fragments::new(File::create_new(&path).unwrap(), format(), 0).unwrap();
        film.picture(Picture { time: 0, key: true, data: vec![1; 9].into() }).unwrap();
        assert_eq!(film.finish().unwrap().0, SECOND / 60);
        assert_eq!(Movie::open(&path).unwrap().pictures.len(), 1);
    }

    /// Real pictures through the encoder of ffmpeg: the file plays while it is unfinished, cut off
    /// in the middle of a fragment, and finished. Skipped where ffmpeg is not installed.
    #[test]
    fn other_programs_play_it_finished_or_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        let source = "testsrc2=size=320x240:rate=60:duration=3";
        let raw = at("v.h264");
        let mut args = vec!["-v", "error", "-f", "lavfi", "-i", source, "-pix_fmt", "yuv420p"];
        args.extend(["-c:v", "libx264", "-bf", "0", "-g", "60", "-x264-params", "aud=1", &raw]);
        if tool("ffmpeg", &args).is_none() {
            return eprintln!("skipped: ffmpeg is not installed");
        }
        let stream = fs::read(&raw).unwrap();
        let mut starts: Vec<usize> =
            (0..stream.len()).filter(|at| stream[*at..].starts_with(&[0, 0, 0, 1, 9])).collect();
        starts.push(stream.len());
        let path = at("film.mp4");
        let mut film = None;
        for (i, range) in starts.windows(2).enumerate() {
            let parsed = super::super::nal::parse(Codec::H264, &stream[range[0]..range[1]]);
            let key = !parsed.headers.is_empty();
            let film = film.get_or_insert_with(|| {
                let headers = parsed.headers;
                let format = VideoFormat { codec: Codec::H264, width: 320, height: 240, headers };
                Fragments::new(File::create_new(&path).unwrap(), format, 0).unwrap()
            });
            let time = i as i64 * SECOND / 60;
            film.picture(Picture { time, key, data: parsed.picture.into() }).unwrap();
        }
        let film = film.unwrap();
        // Two of three seconds are written by now. A crash leaves them and maybe a part of more.
        let written = fs::read(&path).unwrap();
        fs::write(at("cut.mp4"), &written).unwrap();
        let count = |name: &str| {
            let args = ["-v", "error", "-count_frames", "-show_entries", "stream=nb_read_frames"];
            let file = at(name);
            let args = [&args[..], &["-select_streams", "v", "-of", "csv=p=0", &file]].concat();
            tool("ffprobe", &args).unwrap().trim().trim_end_matches(',').to_string()
        };
        assert_eq!(count("cut.mp4"), "120");
        assert!(Movie::open(Path::new(&at("cut.mp4"))).is_err(), "only for whole files");
        film.finish().unwrap();
        assert_eq!(count("film.mp4"), "180");
        let decode = ["-v", "error", "-xerror", "-i", &path, "-f", "null", "-"];
        assert_eq!(tool("ffmpeg", &decode).unwrap(), "");
    }
}
