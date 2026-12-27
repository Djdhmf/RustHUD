//! Writes a clip as MP4: one picture track and any number of named sound tracks. The index comes
//! first, so players and Discord can start before the whole file has loaded.

use super::{
    BLOCK, SAMPLE_RATE, SECOND,
    ring::{Clip, Codec, Packet, Picture, Track, VideoFormat},
    time_to_frames,
};
use std::io::{self, Write};

/// Ticks per second for the picture track, and for the file as a whole.
pub(super) const PICTURE_SCALE: i64 = 90_000;
/// Pictures and sound alternate in stretches of this length.
const STRETCH: i64 = SECOND / 2;
/// AAC, 48 kHz, stereo.
const SOUND_CONFIG: [u8; 2] = [0x11, 0x90];

pub fn write(clip: &Clip, out: &mut impl Write) -> io::Result<()> {
    let contents = Contents::of(clip);
    let plan = Plan::new(&contents);
    let head = file_type();
    // Offsets take the same space whatever their value, so a first pass finds the index's size.
    let index_len = plan.index(&contents, 0).len();
    let data_header = 16;
    let first = (head.len() + index_len + data_header) as u64;
    out.write_all(&head)?;
    out.write_all(&plan.index(&contents, first))?;
    out.write_all(&1u32.to_be_bytes())?;
    out.write_all(b"mdat")?;
    out.write_all(&(plan.data_len + data_header as u64).to_be_bytes())?;
    for chunk in &plan.order {
        for i in chunk.first..chunk.first + chunk.count {
            out.write_all(match chunk.track {
                0 => &clip.pictures[i].data,
                track => &clip.sound[track - 1].1[i].data,
            })?;
        }
    }
    out.flush()
}

/// A picture or a sound packet, as the index describes it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub time: i64,
    pub len: u32,
    pub key: bool,
}

/// Everything the index says about the samples, without the samples themselves.
pub(super) struct Contents {
    pub format: VideoFormat,
    pub start: i64,
    pub end: i64,
    pub pictures: Vec<Entry>,
    pub sound: Vec<(Track, Vec<Entry>)>,
}

impl Contents {
    fn of(clip: &Clip) -> Self {
        let picture = |p: &Picture| Entry { time: p.time, len: p.data.len() as u32, key: p.key };
        let packet = |p: &Packet| Entry { time: p.time, len: p.data.len() as u32, key: true };
        let sound = clip.sound.iter();
        Self {
            format: clip.format.clone(),
            start: clip.start(),
            end: clip.end(),
            pictures: clip.pictures.iter().map(picture).collect(),
            sound: sound.map(|(track, all)| (*track, all.iter().map(packet).collect())).collect(),
        }
    }
}

/// Neighbouring samples of one track.
#[derive(Debug, Clone, Copy)]
pub(super) struct Chunk {
    /// 0 for the picture, then the sound tracks in order.
    pub track: usize,
    pub first: usize,
    pub count: usize,
    /// From the start of the data.
    pub offset: u64,
}

pub(super) struct Plan {
    pub order: Vec<Chunk>,
    pub data_len: u64,
}

impl Plan {
    fn new(clip: &Contents) -> Self {
        let sound = clip.sound.iter().map(|(_, packets)| &packets[..]);
        let tracks: Vec<&[Entry]> = std::iter::once(&clip.pictures[..]).chain(sound).collect();
        let mut next = vec![0; tracks.len()];
        let (mut order, mut offset, mut until) = (vec![], 0, clip.start + STRETCH);
        while tracks.iter().zip(&next).any(|(track, next)| *next < track.len()) {
            for (track, samples) in tracks.iter().enumerate() {
                let first = next[track];
                let chunk: Vec<_> =
                    samples[first..].iter().take_while(|entry| entry.time < until).collect();
                if !chunk.is_empty() {
                    order.push(Chunk { track, first, count: chunk.len(), offset });
                    offset += chunk.iter().map(|entry| entry.len as u64).sum::<u64>();
                    next[track] += chunk.len();
                }
            }
            until += STRETCH;
        }
        Self { order, data_len: offset }
    }

    /// The index. Without any samples it is the start of a file that continues in fragments.
    pub fn index(&self, clip: &Contents, first: u64) -> Vec<u8> {
        let length = scale(clip.end - clip.start, PICTURE_SCALE);
        let mut index = Bytes::default();
        index.boxed(b"moov", |b| {
            b.full(b"mvhd", 0, 0, |b| {
                b.zeros(8);
                b.u32(PICTURE_SCALE as u32);
                b.u32(length as u32);
                b.u32(0x0001_0000);
                b.u16(0x0100);
                b.zeros(10);
                b.matrix();
                b.zeros(24);
                b.u32(clip.sound.len() as u32 + 2);
            });
            self.picture_track(b, clip, length, first);
            for number in 0..clip.sound.len() {
                self.sound_track(b, clip, number, length, first);
            }
            if clip.pictures.is_empty() {
                b.boxed(b"mvex", |b| {
                    for id in 1..=clip.sound.len() as u32 + 1 {
                        // Fragments bring their own times and sizes.
                        b.full(b"trex", 0, 0, |b| {
                            [id, 1, 0, 0, 0].into_iter().for_each(|v| b.u32(v))
                        });
                    }
                });
            }
        });
        index.0
    }

    fn chunks(&self, b: &mut Bytes, track: usize, first: u64) {
        let chunks: Vec<_> = self.order.iter().filter(|chunk| chunk.track == track).collect();
        b.full(b"stsc", 0, 0, |b| {
            b.u32(chunks.len() as u32);
            for (i, chunk) in chunks.iter().enumerate() {
                b.u32(i as u32 + 1);
                b.u32(chunk.count as u32);
                b.u32(1);
            }
        });
        b.full(b"co64", 0, 0, |b| {
            b.u32(chunks.len() as u32);
            chunks.iter().for_each(|chunk| b.u64(first + chunk.offset));
        });
    }

    fn picture_track(&self, b: &mut Bytes, clip: &Contents, length: i64, first: u64) {
        let VideoFormat { width, height, .. } = clip.format;
        let ticks = |picture: &Entry| scale(picture.time - clip.start, PICTURE_SCALE);
        let starts: Vec<i64> = clip.pictures.iter().map(ticks).chain([length]).collect();
        b.boxed(b"trak", |b| {
            track_header(b, 1, length, 3, (width, height));
            b.boxed(b"mdia", |b| {
                media_header(b, PICTURE_SCALE, length, b"vide", "Game picture");
                b.boxed(b"minf", |b| {
                    b.full(b"vmhd", 0, 1, |b| b.zeros(8));
                    data_info(b);
                    b.boxed(b"stbl", |b| {
                        b.full(b"stsd", 0, 0, |b| {
                            b.u32(1);
                            picture_entry(b, &clip.format);
                        });
                        b.full(b"stts", 0, 0, |b| {
                            let lengths: Vec<i64> =
                                starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
                            let runs: Vec<&[i64]> = lengths.chunk_by(|a, b| a == b).collect();
                            b.u32(runs.len() as u32);
                            for run in runs {
                                b.u32(run.len() as u32);
                                b.u32(run[0] as u32);
                            }
                        });
                        if !clip.pictures.is_empty() {
                            b.full(b"stss", 0, 0, |b| {
                                let keys = clip.pictures.iter().enumerate().filter(|(_, p)| p.key);
                                let keys: Vec<u32> = keys.map(|(i, _)| i as u32 + 1).collect();
                                b.u32(keys.len() as u32);
                                keys.into_iter().for_each(|key| b.u32(key));
                            });
                        }
                        b.sizes(&clip.pictures);
                        self.chunks(b, 0, first);
                    });
                });
            });
        });
    }

    fn sound_track(&self, b: &mut Bytes, clip: &Contents, number: usize, length: i64, first: u64) {
        let (track, packets) = &clip.sound[number];
        let frames = (packets.len() * BLOCK) as i64;
        // Only the default track is enabled, or some players would play the same sound twice.
        let flags = if number == 0 { 3 } else { 2 };
        b.boxed(b"trak", |b| {
            track_header(b, number as u32 + 2, length, flags, (0, 0));
            if let Some(sound) = packets.first() {
                b.boxed(b"edts", |b| {
                    // Sound rarely starts exactly with the picture: skip into it, or wait for it.
                    let skip = time_to_frames(clip.start - sound.time);
                    let wait = scale((sound.time - clip.start).max(0), PICTURE_SCALE);
                    b.full(b"elst", 0, 0, |b| {
                        b.u32(if wait > 0 { 2 } else { 1 });
                        if wait > 0 {
                            b.u32(wait as u32);
                            b.u32(u32::MAX);
                            b.u32(0x0001_0000);
                        }
                        let skip = skip.max(0);
                        let heard = (frames - skip) * PICTURE_SCALE / SAMPLE_RATE;
                        b.u32(heard.min(length - wait) as u32);
                        b.u32(skip as u32);
                        b.u32(0x0001_0000);
                    });
                });
            }
            b.boxed(b"mdia", |b| {
                media_header(b, SAMPLE_RATE, frames, b"soun", track.name());
                b.boxed(b"minf", |b| {
                    b.full(b"smhd", 0, 0, |b| b.zeros(4));
                    data_info(b);
                    b.boxed(b"stbl", |b| {
                        b.full(b"stsd", 0, 0, |b| {
                            b.u32(1);
                            sound_entry(b);
                        });
                        b.full(b"stts", 0, 0, |b| {
                            b.u32(!packets.is_empty() as u32);
                            if !packets.is_empty() {
                                b.u32(packets.len() as u32);
                                b.u32(BLOCK as u32);
                            }
                        });
                        b.sizes(packets);
                        self.chunks(b, number + 1, first);
                    });
                });
            });
        });
    }
}

pub(super) fn scale(time: i64, ticks: i64) -> i64 {
    (time * ticks + SECOND / 2) / SECOND
}

fn file_type() -> Vec<u8> {
    let mut head = Bytes::default();
    head.boxed(b"ftyp", |b| b.raw(b"isom\0\0\x02\0isomiso2mp41"));
    head.0
}

fn track_header(b: &mut Bytes, id: u32, length: i64, flags: u32, (width, height): (u32, u32)) {
    let is_sound = width == 0;
    b.full(b"tkhd", 0, flags, |b| {
        b.zeros(8);
        b.u32(id);
        b.zeros(4);
        b.u32(length as u32);
        b.zeros(10);
        // Sound tracks are alternatives to each other.
        b.u16(is_sound as u16);
        b.u16(if is_sound { 0x0100 } else { 0 });
        b.zeros(2);
        b.matrix();
        b.u32(width << 16);
        b.u32(height << 16);
    });
}

fn media_header(b: &mut Bytes, ticks: i64, length: i64, kind: &[u8; 4], name: &str) {
    b.full(b"mdhd", 0, 0, |b| {
        b.zeros(8);
        b.u32(ticks as u32);
        b.u32(length as u32);
        // Language "und": undetermined.
        b.u16(0x55C4);
        b.zeros(2);
    });
    b.full(b"hdlr", 0, 0, |b| {
        b.zeros(4);
        b.raw(kind);
        b.zeros(12);
        b.raw(name.as_bytes());
        b.zeros(1);
    });
}

/// Says that the data is in this same file.
fn data_info(b: &mut Bytes) {
    b.boxed(b"dinf", |b| {
        b.full(b"dref", 0, 0, |b| {
            b.u32(1);
            b.full(b"url ", 0, 1, |_| {});
        });
    });
}

fn picture_entry(b: &mut Bytes, format: &VideoFormat) {
    let (kind, config) = match format.codec {
        Codec::H264 => (b"avc1", b"avcC"),
        Codec::Hevc => (b"hvc1", b"hvcC"),
    };
    b.boxed(kind, |b| {
        b.zeros(6);
        b.u16(1);
        b.zeros(16);
        b.u16(format.width as u16);
        b.u16(format.height as u16);
        b.u32(0x0048_0000);
        b.u32(0x0048_0000);
        b.zeros(4);
        b.u16(1);
        b.zeros(32);
        b.u16(24);
        b.u16(u16::MAX);
        b.boxed(config, |b| match format.codec {
            Codec::H264 => h264_config(b, &format.headers),
            Codec::Hevc => hevc_config(b, &format.headers),
        });
        // BT.709 colors with limited range, as `convert` produces.
        b.boxed(b"colr", |b| b.raw(b"nclx\0\x01\0\x01\0\x01\0"));
    });
}

fn h264_config(b: &mut Bytes, headers: &[Vec<u8>]) {
    let of = |kind: u8| headers.iter().filter(move |unit| unit[0] & 0x1F == kind);
    let profile = of(7).next().and_then(|unit| unit.get(1..4)).unwrap_or(&[100, 0, 51]);
    b.raw(&[1]);
    b.raw(profile);
    // Lengths take four bytes.
    b.raw(&[0xFF, 0xE0 | of(7).count() as u8]);
    let mut add = |unit: &Vec<u8>| {
        b.u16(unit.len() as u16);
        b.raw(unit);
    };
    of(7).for_each(&mut add);
    b.raw(&[of(8).count() as u8]);
    let mut add = |unit: &Vec<u8>| {
        b.u16(unit.len() as u16);
        b.raw(unit);
    };
    of(8).for_each(&mut add);
    if profile[0] >= 100 {
        // 4:2:0 with 8 bits.
        b.raw(&[0xFD, 0xF8, 0xF8, 0]);
    }
}

fn hevc_config(b: &mut Bytes, headers: &[Vec<u8>]) {
    let of = |kind: u8| headers.iter().filter(move |unit| unit[0] >> 1 & 0x3F == kind);
    // The profile and level follow two header bytes and one more, with escapes removed.
    let sps = of(33).next().map(|unit| unescape(unit)).unwrap_or_default();
    let profile = sps.get(3..15).unwrap_or(&[1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 153]);
    b.raw(&[1]);
    b.raw(profile);
    // No spatial segments, unknown parallelism, 4:2:0, 8 bits, unknown frame rate, one temporal
    // layer, four byte lengths.
    b.raw(&[0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0, 0x0F, 3]);
    for kind in [32, 33, 34] {
        b.raw(&[0x80 | kind]);
        b.u16(of(kind).count() as u16);
        for unit in of(kind) {
            b.u16(unit.len() as u16);
            b.raw(unit);
        }
    }
}

/// Removes the 3 that encoders put after two zeros to avoid false start codes.
fn unescape(unit: &[u8]) -> Vec<u8> {
    let mut clean: Vec<u8> = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for byte in unit {
        if zeros >= 2 && *byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        clean.push(*byte);
    }
    clean
}

fn sound_entry(b: &mut Bytes) {
    b.boxed(b"mp4a", |b| {
        b.zeros(6);
        b.u16(1);
        b.zeros(8);
        b.u16(2);
        b.u16(16);
        b.zeros(4);
        b.u32((SAMPLE_RATE as u32) << 16);
        b.full(b"esds", 0, 0, |b| {
            // Nested descriptors: stream 3, decoder 4 (AAC, sound), its setup 5, and 6 for MP4.
            let setup = SOUND_CONFIG.len() as u8;
            b.raw(&[3, 3 + 15 + 2 + setup + 3, 0, 0, 0]);
            b.raw(&[4, 13 + 2 + setup, 0x40, 0x15, 0, 0, 0]);
            b.zeros(8);
            b.raw(&[5, setup]);
            b.raw(&SOUND_CONFIG);
            b.raw(&[6, 1, 2]);
        });
    });
}

#[derive(Default)]
pub(super) struct Bytes(pub Vec<u8>);

impl Bytes {
    pub fn raw(&mut self, bytes: &[u8]) {
        self.0.extend(bytes);
    }

    pub fn zeros(&mut self, count: usize) {
        self.0.resize(self.0.len() + count, 0);
    }

    pub fn u16(&mut self, value: u16) {
        self.raw(&value.to_be_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.raw(&value.to_be_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.raw(&value.to_be_bytes());
    }

    pub fn boxed(&mut self, kind: &[u8; 4], fill: impl FnOnce(&mut Self)) {
        let start = self.0.len();
        self.u32(0);
        self.raw(kind);
        fill(self);
        let len = (self.0.len() - start) as u32;
        self.0[start..start + 4].copy_from_slice(&len.to_be_bytes());
    }

    /// A box with a version and flags.
    pub fn full(&mut self, kind: &[u8; 4], version: u8, flags: u32, fill: impl FnOnce(&mut Self)) {
        self.boxed(kind, |b| {
            b.u32((version as u32) << 24 | flags);
            fill(b);
        });
    }

    pub fn sizes(&mut self, samples: &[Entry]) {
        self.full(b"stsz", 0, 0, |b| {
            b.u32(0);
            b.u32(samples.len() as u32);
            samples.iter().for_each(|sample| b.u32(sample.len));
        });
    }

    /// No rotation or scaling.
    pub fn matrix(&mut self) {
        for value in [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            self.u32(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{frames_to_time, nal, ring::Ring};
    use std::{
        path::Path,
        process::{Command, Stdio},
    };

    fn tool(name: &str, args: &[&str], dir: &Path) -> Option<String> {
        let output = Command::new(name).args(args).current_dir(dir).stdin(Stdio::null()).output();
        let output = output.ok()?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert!(output.status.success(), "{name}: {}", text(&output.stderr));
        Some(text(&output.stdout) + &text(&output.stderr))
    }

    /// ADTS puts a 7 byte header before every AAC packet; MP4 does without.
    fn packets(adts: &[u8]) -> Vec<Vec<u8>> {
        let (mut packets, mut at) = (vec![], 0);
        while at + 7 <= adts.len() {
            let h = &adts[at..];
            let len = (h[3] as usize & 3) << 11 | (h[4] as usize) << 3 | h[5] as usize >> 5;
            packets.push(h[7..len].to_vec());
            at += len;
        }
        packets
    }

    /// Encodes three seconds with ffmpeg, runs them through the buffer and this writer, and has
    /// ffmpeg read the result back. Skipped where ffmpeg is not installed.
    #[test]
    fn other_programs_read_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let sound = "sine=frequency=440:sample_rate=48000:duration=3";
        let aac = ["-v", "error", "-f", "lavfi", "-i", sound, "-ac", "2", "-c:a", "aac", "a.aac"];
        if tool("ffmpeg", &aac, dir.path()).is_none() {
            return eprintln!("skipped: ffmpeg is not installed");
        }
        let packets = packets(&std::fs::read(dir.path().join("a.aac")).unwrap());
        for (codec, encoder, name) in
            [(Codec::H264, "libx264", "h264"), (Codec::Hevc, "libx265", "hevc")]
        {
            let source = "testsrc2=size=322x242:rate=30:duration=3";
            // One access unit delimiter per picture marks where each one starts.
            let marks = if codec == Codec::H264 { "aud=1" } else { "aud=1:log-level=none" };
            let option = if codec == Codec::H264 { "-x264-params" } else { "-x265-params" };
            let raw = format!("v.{name}");
            let mut args = vec!["-v", "error", "-f", "lavfi", "-i", source, "-pix_fmt", "yuv420p"];
            args.extend(["-c:v", encoder, "-bf", "0", "-g", "30", option, marks, &raw]);
            tool("ffmpeg", &args, dir.path()).unwrap();
            let stream = std::fs::read(dir.path().join(&raw)).unwrap();
            let mark: &[u8] =
                if codec == Codec::H264 { &[0, 0, 0, 1, 9] } else { &[0, 0, 0, 1, 70] };
            let mut starts: Vec<usize> =
                (0..stream.len()).filter(|at| stream[*at..].starts_with(mark)).collect();
            assert_eq!(starts.len(), 90);
            starts.push(stream.len());

            let mut ring = Ring::new(60 * SECOND);
            for (i, range) in starts.windows(2).enumerate() {
                let parsed = nal::parse(codec, &stream[range[0]..range[1]]);
                let key = !parsed.headers.is_empty();
                if key {
                    let headers = parsed.headers;
                    ring.set_format(VideoFormat { codec, width: 322, height: 242, headers });
                }
                let time = SECOND + i as i64 * SECOND / 30;
                ring.push_picture(Picture { time, key, data: parsed.picture.into() });
            }
            for (i, data) in packets.iter().enumerate() {
                let time = SECOND / 2 + frames_to_time((i * BLOCK) as i64);
                for track in [Track::All, Track::Mic] {
                    let data = data.clone().into();
                    ring.push_sound(track, Packet { time, silent: false, data });
                }
            }
            let clip = ring.snapshot().unwrap();
            let mut file = vec![];
            write(&clip, &mut file).unwrap();
            let mp4 = format!("{name}.mp4");
            std::fs::write(dir.path().join(&mp4), file).unwrap();

            let fields = "stream=codec_name,codec_tag_string,width,nb_read_frames,start_time,\
                duration:stream_tags=handler_name:stream_disposition=default";
            let show =
                ["-v", "error", "-count_frames", "-show_entries", fields, "-of", "csv", &mp4];
            let text = tool("ffprobe", &show, dir.path()).unwrap();
            println!("{text}");
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 3, "{text}");
            assert!(lines[0].contains(&format!("{name},")) && lines[0].contains(",322,"));
            assert!(lines[0].contains(",0.000000,3.000000,90,"));
            assert!(lines[1].contains("aac") && lines[1].contains(",1,All sound"));
            assert!(lines[2].contains("aac") && lines[2].contains(",0,Microphone"));
            // A full decode reports any damage as an error.
            let decode = ["-v", "error", "-xerror", "-i", &mp4, "-map", "0", "-f", "null", "-"];
            assert_eq!(tool("ffmpeg", &decode, dir.path()).unwrap(), "");
        }
    }

    #[test]
    fn sound_that_starts_late_waits_and_nothing_overlaps() {
        let format = VideoFormat { codec: Codec::H264, width: 2, height: 2, headers: vec![] };
        let picture = |i: i64| Picture {
            time: i * SECOND / 2,
            key: true,
            data: vec![i as u8; 10 + i as usize].into(),
        };
        let packet = |i: i64| Packet {
            time: SECOND + frames_to_time(i * BLOCK as i64),
            silent: false,
            data: vec![100 + i as u8; 7].into(),
        };
        let sound = vec![(Track::Game, (0..50).map(packet).collect())];
        let clip = Clip { format, pictures: (0..5).map(picture).collect(), sound };
        let mut file = vec![];
        write(&clip, &mut file).unwrap();
        let find = |name: &[u8]| file.windows(4).position(|at| at == name).unwrap();
        let number = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap());
        let list = find(b"elst") + 8;
        assert_eq!([number(list), number(list + 4), number(list + 8)], [2, 90_000, u32::MAX]);
        // Every chunk offset must point at its first sample's bytes.
        let offsets = find(b"co64") + 8;
        assert_eq!(number(offsets), 5);
        for i in 0..5 {
            assert_eq!(file[number(offsets + 8 + i * 8) as usize], i as u8);
        }
        assert!(find(b"moov") < find(b"mdat"));
        assert_eq!(
            file.len() - find(b"mdat") + 4,
            16 + (0..5).map(|i| 10 + i).sum::<usize>() + 350
        );
    }
}
