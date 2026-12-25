//! Reads clips back from disk. It understands what `mp4::write` writes, and nothing else; every
//! other file is refused, whatever is in it.

use super::{
    BLOCK, SAMPLE_RATE, SECOND, frames_to_time,
    ring::{Codec, Track, VideoFormat},
};
use std::{
    fs::File,
    io::{self, ErrorKind},
    os::windows::fs::FileExt,
    path::Path,
};

/// Far more than the index of the longest clip.
const LARGEST_INDEX: u64 = 32 << 20;

/// Far more than one picture takes. Files may claim anything, and this much gets read at once.
const LARGEST_SAMPLE: u32 = 32 << 20;
/// Far more than the longest replay. All of the sound is kept in memory.
const LONGEST: i64 = 600 * SECOND;

/// Where a picture or sound packet is in the file, and when it is due after the clip's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub time: i64,
    pub key: bool,
    offset: u64,
    len: u32,
}

#[derive(Debug)]
pub struct Movie {
    file: File,
    pub format: VideoFormat,
    pub pictures: Vec<Sample>,
    pub sound: Vec<(Track, Vec<Sample>)>,
    pub length: i64,
}

impl Movie {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let index = find_index(&file, size)?;
        let parsed = parse(&index, size).ok_or(io::Error::from(ErrorKind::InvalidData))?;
        let Parsed { format, pictures, sound, length } = parsed;
        Ok(Self { file, format, pictures, sound, length })
    }

    pub fn read(&self, sample: &Sample) -> io::Result<Vec<u8>> {
        let mut data = vec![0; sample.len as usize];
        read_at(&self.file, &mut data, sample.offset)?;
        Ok(data)
    }

    /// The picture that is shown at a time.
    pub fn picture_at(&self, time: i64) -> usize {
        self.pictures.partition_point(|picture| picture.time <= time).saturating_sub(1)
    }

    /// The keyframe that has to be decoded first to get to a picture.
    pub fn key_before(&self, picture: usize) -> usize {
        self.pictures[..=picture].iter().rposition(|picture| picture.key).unwrap_or(0)
    }

    /// The tracks that can be mixed. The combined one counts only when it is all there is.
    pub fn parts(&self) -> Vec<Track> {
        let all: Vec<Track> = self.sound.iter().map(|(track, _)| *track).collect();
        let parts: Vec<Track> = all.iter().copied().filter(|track| *track != Track::All).collect();
        if parts.is_empty() { all } else { parts }
    }
}

fn read_at(file: &File, mut data: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !data.is_empty() {
        match file.seek_read(data, offset)? {
            0 => return Err(ErrorKind::UnexpectedEof.into()),
            read => {
                data = &mut data[read..];
                offset += read as u64;
            }
        }
    }
    Ok(())
}

/// Goes through the boxes of the file until the one with the index.
fn find_index(file: &File, size: u64) -> io::Result<Vec<u8>> {
    let mut at = 0;
    while at + 8 <= size {
        let mut head = [0; 16];
        let have = 16.min((size - at) as usize);
        read_at(file, &mut head[..have], at)?;
        let (header, len) = match be32(&head, 0) {
            Some(1) => (16, u64::from_be_bytes(head[8..].try_into().unwrap_or_default())),
            len => (8, len.unwrap_or(0) as u64),
        };
        if len < header || len > size - at {
            break;
        }
        if &head[4..8] == b"moov" {
            if len > LARGEST_INDEX {
                break;
            }
            let mut index = vec![0; (len - header) as usize];
            read_at(file, &mut index, at + header)?;
            return Ok(index);
        }
        at += len;
    }
    Err(ErrorKind::InvalidData.into())
}

fn be16(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The boxes directly inside a box.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let len = be32(data, 0)? as usize;
        let inside = data.get(8..len)?;
        let kind = &data[4..8];
        data = &data[len..];
        Some((kind, inside))
    })
}

/// Follows a path of box names down.
fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, name| {
        boxes(data).find(|(kind, _)| kind == name).map(|(_, inside)| inside)
    })
}

/// The 32-bit numbers of a table: `columns` in each row, after flags and a row count.
fn table<const COLUMNS: usize>(data: &[u8]) -> Option<Vec<[u32; COLUMNS]>> {
    let count = be32(data, 4)? as usize;
    let rows = data.get(8..count.checked_mul(COLUMNS * 4)?.checked_add(8)?)?;
    let row = |row: &[u8]| std::array::from_fn(|i| be32(row, i * 4).unwrap_or(0));
    Some(rows.chunks_exact(COLUMNS * 4).map(row).collect())
}

struct Parsed {
    format: VideoFormat,
    pictures: Vec<Sample>,
    sound: Vec<(Track, Vec<Sample>)>,
    length: i64,
}

fn parse(index: &[u8], size: u64) -> Option<Parsed> {
    let (mut picture, mut sound) = (None, vec![]);
    for (_, track) in boxes(index).filter(|(kind, _)| *kind == b"trak") {
        let media = find(track, &[b"mdia"])?;
        let handler = find(media, &[b"hdlr"])?;
        let per_second = be32(find(media, &[b"mdhd"])?, 12)? as i64;
        let samples = find(media, &[b"minf", b"stbl"])?;
        match handler.get(8..12)? {
            b"vide" if picture.is_none() => picture = Some(pictures(samples, per_second, size)?),
            b"soun" => {
                let name = handler.get(24..)?.split(|byte| *byte == 0).next()?;
                let track_kind = Track::ALL.into_iter().find(|t| t.name().as_bytes() == name)?;
                if per_second != SAMPLE_RATE {
                    return None;
                }
                sound.push((track_kind, packets(track, samples, size)?));
            }
            _ => return None,
        }
    }
    let (format, pictures, length) = picture?;
    Some(Parsed { format, pictures, sound, length })
}

fn pictures(samples: &[u8], per_second: i64, size: u64) -> Option<(VideoFormat, Vec<Sample>, i64)> {
    // Pictures out of order, which this program never writes.
    if per_second <= 0 || find(samples, &[b"ctts"]).is_some() {
        return None;
    }
    let format = picture_format(find(samples, &[b"stsd"])?)?;
    let mut all = places(samples, size)?;
    let (mut ticks, mut number) = (0i64, 0);
    let time = |ticks: i64| (ticks as i128 * SECOND as i128 / per_second as i128) as i64;
    for [count, length] in table::<2>(find(samples, &[b"stts"])?)? {
        for sample in all.get_mut(number..number + count as usize)? {
            sample.time = time(ticks);
            ticks += length as i64;
        }
        number += count as usize;
    }
    for [key] in table::<1>(find(samples, &[b"stss"])?)? {
        all.get_mut((key as usize).checked_sub(1)?)?.key = true;
    }
    let complete = number == all.len() && all.first()?.key && (1..=LONGEST).contains(&time(ticks));
    complete.then(|| (format, all, time(ticks)))
}

fn packets(track: &[u8], samples: &[u8], size: u64) -> Option<Vec<Sample>> {
    // An empty edit makes the track wait; the start of the other one skips into it.
    let mut shift = 0;
    for [length, start, _] in table::<3>(find(track, &[b"edts", b"elst"])?)? {
        shift += match start {
            u32::MAX => length as i64 * SECOND / 90_000,
            start => -frames_to_time(start as i64),
        };
    }
    let mut all = places(samples, size)?;
    for (i, packet) in all.iter_mut().enumerate() {
        packet.time = frames_to_time((i * BLOCK) as i64) + shift;
    }
    let limits = -LONGEST..=LONGEST;
    let plausible = limits.contains(&all.first()?.time) && limits.contains(&all.last()?.time);
    plausible.then_some(all)
}

/// Where each sample is, still without times.
fn places(samples: &[u8], size: u64) -> Option<Vec<Sample>> {
    let sizes = find(samples, &[b"stsz"])?;
    // One size for all samples, which this program never writes, would leave out the table.
    if be32(sizes, 4)? != 0 {
        return None;
    }
    let sizes = table::<1>(&sizes[4..])?;
    let chunks = table::<2>(find(samples, &[b"co64"])?)?;
    let runs = table::<3>(find(samples, &[b"stsc"])?)?;
    let (mut all, mut left) = (Vec::with_capacity(sizes.len()), sizes.iter());
    let mut run = 0;
    for (i, [high, low]) in chunks.iter().enumerate() {
        while runs.get(run + 1).is_some_and(|[first, ..]| *first as usize <= i + 1) {
            run += 1;
        }
        let mut offset = (*high as u64) << 32 | *low as u64;
        for _ in 0..runs.get(run)?[1] {
            let Some([len]) = left.next() else { break };
            if *len > LARGEST_SAMPLE || offset.checked_add(*len as u64)? > size {
                return None;
            }
            all.push(Sample { time: 0, key: false, offset, len: *len });
            offset += *len as u64;
        }
    }
    (all.len() == sizes.len()).then_some(all)
}

fn picture_format(entries: &[u8]) -> Option<VideoFormat> {
    let (kind, entry) = boxes(entries.get(8..)?).next()?;
    let (width, height) = (be16(entry, 24)? as u32, be16(entry, 26)? as u32);
    let inside = entry.get(78..)?;
    let (codec, headers) = match kind {
        b"avc1" => {
            let config = find(inside, &[b"avcC"])?;
            let mut at = 5;
            let mut headers = units(config, &mut at, *config.get(5)? as usize & 0x1F, 1)?;
            let count = *config.get(at)? as usize;
            headers.extend(units(config, &mut at, count, 1)?);
            (Codec::H264, headers)
        }
        b"hvc1" => {
            let config = find(inside, &[b"hvcC"])?;
            let (mut at, mut headers) = (23, vec![]);
            for _ in 0..*config.get(22)? {
                let count = be16(config, at + 1)?;
                headers.extend(units(config, &mut at, count, 3)?);
            }
            (Codec::Hevc, headers)
        }
        _ => return None,
    };
    let fits = |side: u32| (16..=8192).contains(&side) && side.is_multiple_of(2);
    let usable = fits(width) && fits(height) && !headers.is_empty();
    usable.then_some(VideoFormat { codec, width, height, headers })
}

/// Reads parameter sets, each after its length, from behind a short header.
fn units(data: &[u8], at: &mut usize, count: usize, header: usize) -> Option<Vec<Vec<u8>>> {
    *at += header;
    let mut all = vec![];
    for _ in 0..count {
        let len = be16(data, *at)?;
        all.push(data.get(*at + 2..*at + 2 + len)?.to_vec());
        *at += 2 + len;
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{
        mp4,
        ring::{Clip, Packet, Picture},
    };
    use std::fs;

    fn clip(codec: Codec, headers: Vec<Vec<u8>>, sound_start: i64) -> Clip {
        let picture = |i: i64| Picture {
            time: 7 * SECOND + i * SECOND / 60,
            key: i % 60 == 0,
            data: vec![i as u8; 20 + i as usize].into(),
        };
        let packet = |i: i64| Packet {
            time: sound_start + frames_to_time(i * BLOCK as i64),
            silent: false,
            data: vec![200 - i as u8; 9 + i as usize].into(),
        };
        let sound = [Track::All, Track::Game, Track::Mic]
            .map(|track| (track, (0..100).map(packet).collect()));
        let format = VideoFormat { codec, width: 2560, height: 1600, headers };
        Clip { format, pictures: (0..130).map(picture).collect(), sound: sound.into() }
    }

    fn write(clip: &Clip, path: &Path) -> Vec<u8> {
        let mut file = vec![];
        mp4::write(clip, &mut file).unwrap();
        fs::write(path, &file).unwrap();
        file
    }

    #[test]
    fn a_written_clip_reads_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        let sets = [
            (Codec::H264, vec![vec![0x67, 100, 0, 51, 9], vec![0x68, 1, 2]]),
            (Codec::Hevc, vec![vec![0x40, 1, 2], vec![0x42; 20], vec![0x44, 1]]),
        ];
        for (codec, headers) in sets {
            // Sound that starts before the picture, and after it.
            for sound_start in [7 * SECOND - 120_000, 7 * SECOND + 300_000] {
                let clip = clip(codec, headers.clone(), sound_start);
                write(&clip, &path);
                let movie = Movie::open(&path).unwrap();
                assert_eq!(movie.format, clip.format);
                assert!((movie.length - (clip.end() - clip.start())).abs() < 1000);
                assert_eq!(movie.parts(), [Track::Game, Track::Mic]);
                assert_eq!(movie.pictures.len(), clip.pictures.len());
                for (read, written) in movie.pictures.iter().zip(&clip.pictures) {
                    assert!((read.time - (written.time - clip.start())).abs() < 1000);
                    assert_eq!(read.key, written.key);
                    assert_eq!(movie.read(read).unwrap()[..], written.data[..]);
                }
                for ((track, read), (wanted, written)) in movie.sound.iter().zip(&clip.sound) {
                    assert_eq!((track, read.len()), (wanted, written.len()));
                    for (read, written) in read.iter().zip(written) {
                        let time = written.time - clip.start();
                        assert!((read.time - time).abs() < 1000, "{} {time}", read.time);
                        assert_eq!(movie.read(read).unwrap()[..], written.data[..]);
                    }
                }
            }
        }
    }

    #[test]
    fn pictures_are_found_by_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        write(&clip(Codec::H264, vec![vec![0x67, 100, 0, 51]], 7 * SECOND), &path);
        let movie = Movie::open(&path).unwrap();
        let at = |time| movie.picture_at(time);
        assert_eq!(
            [at(-5), at(0), at(SECOND / 60 + 9), at(SECOND), at(99 * SECOND)],
            [0, 0, 1, 60, 129]
        );
        assert_eq!([0, 59, 60, 129].map(|i| movie.key_before(i)), [0, 0, 60, 120]);
    }

    #[test]
    fn damaged_files_are_refused_without_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        let file = write(&clip(Codec::H264, vec![vec![0x67, 100, 0, 51]], 7 * SECOND), &path);
        let index = file.windows(4).position(|name| name == b"mdat").unwrap();
        for len in [0, 5, 40, index / 2, index, file.len() - 1] {
            fs::write(&path, &file[..len]).unwrap();
            assert!(Movie::open(&path).is_err(), "cut at {len}");
        }
        // Every byte of the index in turn. Some changes do no harm, but none may crash.
        for at in 0..index {
            for value in [0, 0xFF, file[at] ^ 1] {
                let mut bad = file[..index + 12].to_vec();
                bad[at] = value;
                if let Some(start) = bad.windows(4).position(|name| name == b"moov") {
                    let _ = parse(&bad[start + 4..], file.len() as u64);
                }
            }
        }
        // Sizes that a small file can claim, but this program never writes.
        let claim = |name: &[u8; 4], at: usize, value: u32| {
            let mut bad = file.clone();
            let found = bad.windows(4).position(|part| part == name).unwrap() + 4 + at;
            bad[found..found + 4].copy_from_slice(&value.to_be_bytes());
            let start = bad.windows(4).position(|part| part == b"moov").unwrap() + 4;
            // As if the file were huge, so that only the limits can refuse it.
            parse(&bad[start..index], u64::MAX / 2).is_some()
        };
        assert!(claim(b"stsz", 12, LARGEST_SAMPLE));
        assert!(!claim(b"stsz", 12, u32::MAX));
        // The first group of picture times: four billion ticks for each.
        assert!(!claim(b"stts", 12, u32::MAX));
        // The first sound track skips a day.
        assert!(claim(b"elst", 12, 48_000));
        assert!(!claim(b"elst", 12, 48_000 * 86_400));
        fs::write(&path, "just some text that is not a movie").unwrap();
        assert!(Movie::open(&path).is_err());
    }
}
