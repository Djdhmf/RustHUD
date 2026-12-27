//! The rolling buffer. It always starts with a keyframe, so any moment can be saved.

use super::{BLOCK, frames_to_time};
use std::{collections::VecDeque, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
}

/// What a player needs before the first picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFormat {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    /// Parameter sets, without start codes: VPS (HEVC only), SPS, PPS.
    pub headers: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub time: i64,
    pub key: bool,
    pub data: Arc<[u8]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    /// When the first decoded frame of this packet is heard.
    pub time: i64,
    pub silent: bool,
    pub data: Arc<[u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    All,
    Game,
    Discord,
    Mic,
}

impl Track {
    pub const ALL: [Self; 4] = [Self::All, Self::Game, Self::Discord, Self::Mic];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All sound",
            Self::Game => "Game",
            Self::Discord => "Discord",
            Self::Mic => "Microphone",
        }
    }
}

/// A saved moment. Shares its data with the buffer instead of copying it.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub format: VideoFormat,
    pub pictures: Vec<Picture>,
    pub sound: Vec<(Track, Vec<Packet>)>,
}

impl Clip {
    pub fn start(&self) -> i64 {
        self.pictures[0].time
    }

    /// Until the last picture has been shown for as long as the one before it.
    pub fn end(&self) -> i64 {
        let last = self.pictures[self.pictures.len() - 1].time;
        let before = self.pictures.iter().rev().nth(1).map_or(last, |picture| picture.time);
        last + (last - before)
    }
}

pub struct Ring {
    length: i64,
    format: Option<VideoFormat>,
    pictures: VecDeque<Picture>,
    sound: [VecDeque<Packet>; 4],
}

impl Ring {
    pub fn new(length: i64) -> Self {
        Self { length, format: None, pictures: VecDeque::new(), sound: Default::default() }
    }

    pub fn set_length(&mut self, length: i64) {
        self.length = length;
        self.trim();
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        *self = Self::new(self.length);
    }

    /// Pictures of different formats cannot share a clip, so a new format starts over.
    pub fn set_format(&mut self, format: VideoFormat) {
        if self.format.as_ref() != Some(&format) {
            self.pictures.clear();
            self.format = Some(format);
        }
    }

    pub fn push_picture(&mut self, picture: Picture) {
        if self.format.is_some() && (picture.key || !self.pictures.is_empty()) {
            self.pictures.push_back(picture);
            self.trim();
        }
    }

    pub fn push_sound(&mut self, track: Track, packet: Packet) {
        let sound = &mut self.sound[track as usize];
        sound.push_back(packet);
        // Pictures decide what is old. Until there are some, two seconds are plenty.
        if self.pictures.is_empty() && sound.len() > 100 {
            sound.pop_front();
        }
    }

    pub fn bytes(&self) -> usize {
        let pictures: usize = self.pictures.iter().map(|picture| picture.data.len()).sum();
        let sound: usize = self.sound.iter().flatten().map(|packet| packet.data.len()).sum();
        pictures + sound
    }

    fn trim(&mut self) {
        let Some(newest) = self.pictures.back().map(|picture| picture.time) else { return };
        // Drops a whole group of pictures once the next one alone covers the length.
        while let Some(next) = self.pictures.iter().skip(1).position(|picture| picture.key) {
            if newest - self.pictures[next + 1].time < self.length {
                break;
            }
            self.pictures.drain(..=next);
        }
        let oldest = self.pictures[0].time - frames_to_time(BLOCK as i64);
        for track in &mut self.sound {
            while track.front().is_some_and(|packet| packet.time <= oldest) {
                track.pop_front();
            }
        }
    }

    /// Everything buffered, without tracks that never made a sound.
    pub fn snapshot(&self) -> Option<Clip> {
        let format = self.format.clone().filter(|_| self.pictures.len() > 1)?;
        let mut clip =
            Clip { format, pictures: self.pictures.iter().cloned().collect(), sound: vec![] };
        let end = clip.end();
        for track in Track::ALL {
            let packets = self.sound[track as usize].iter().filter(|packet| packet.time < end);
            let packets: Vec<_> = packets.cloned().collect();
            if packets.iter().any(|packet| !packet.silent) {
                clip.sound.push((track, packets));
            }
        }
        Some(clip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::SECOND;

    fn format(width: u32) -> VideoFormat {
        VideoFormat { codec: Codec::Hevc, width, height: 10, headers: vec![] }
    }

    fn picture(tenth: i64) -> Picture {
        let time = tenth * SECOND / 10;
        Picture { time, key: tenth % 10 == 0, data: vec![0; 5].into() }
    }

    fn packet(index: i64, silent: bool) -> Packet {
        Packet { time: frames_to_time(index * BLOCK as i64), silent, data: vec![0; 3].into() }
    }

    fn filled(tenths: i64) -> Ring {
        let mut ring = Ring::new(3 * SECOND);
        ring.set_format(format(10));
        (0..tenths).for_each(|i| ring.push_picture(picture(i)));
        ring
    }

    #[test]
    fn keeps_the_length_and_starts_with_a_keyframe() {
        for tenths in 31..80 {
            let clip = filled(tenths).snapshot().unwrap();
            assert!(clip.pictures[0].key);
            let kept = clip.pictures.last().unwrap().time - clip.start();
            assert!((3 * SECOND..4 * SECOND).contains(&kept), "{tenths}: {kept}");
        }
    }

    #[test]
    fn nothing_to_save_before_the_second_picture() {
        assert_eq!(filled(1).snapshot(), None);
        assert_eq!(filled(2).snapshot().unwrap().end(), SECOND / 5);
        let mut ring = Ring::new(SECOND);
        ring.push_picture(picture(0));
        ring.set_format(format(10));
        ring.push_picture(picture(1));
        ring.push_picture(picture(2));
        assert_eq!(ring.snapshot(), None, "must wait for a keyframe");
    }

    #[test]
    fn a_shorter_length_applies_at_once() {
        let mut ring = filled(40);
        ring.set_length(SECOND);
        assert_eq!(ring.snapshot().unwrap().pictures.len(), 20);
    }

    #[test]
    fn a_new_picture_size_starts_over() {
        let mut ring = filled(25);
        ring.set_format(format(10));
        assert_eq!(ring.snapshot().unwrap().pictures.len(), 25);
        ring.set_format(format(20));
        assert_eq!(ring.snapshot(), None);
    }

    #[test]
    fn sound_without_pictures_does_not_pile_up() {
        let mut ring = Ring::new(SECOND);
        (0..10_000).for_each(|i| ring.push_sound(Track::Game, packet(i, false)));
        assert!(ring.bytes() < 1000);
    }

    #[test]
    fn sound_covers_the_pictures_and_silent_tracks_are_left_out() {
        let mut ring = filled(1);
        for i in 0..400 {
            ring.push_sound(Track::All, packet(i, i != 350));
            ring.push_sound(Track::Game, packet(i, i != 350));
            ring.push_sound(Track::Discord, packet(i, true));
            ring.push_sound(Track::Mic, packet(i, i != 0));
        }
        (1..80).for_each(|i| ring.push_picture(picture(i)));
        let clip = ring.snapshot().unwrap();
        let tracks: Vec<_> = clip.sound.iter().map(|(track, _)| *track).collect();
        assert_eq!(tracks, [Track::All, Track::Game]);
        let packets = &clip.sound[0].1;
        let block = frames_to_time(BLOCK as i64);
        assert!(packets[0].time <= clip.start() && packets[0].time + block > clip.start());
        let last = packets.last().unwrap().time;
        assert!(last < clip.end() && last + block + 1 >= clip.end());
    }
}
