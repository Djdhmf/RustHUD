//! Lines sound up with recording time. Windows delivers it in packets that may start late, leave
//! gaps while an app is silent, or drift slightly.

use super::{BLOCK, time_to_frames};
use std::collections::VecDeque;

/// Differences this small are timestamp noise; correcting them would click.
const TOLERANCE: i64 = 480;

/// Left and right samples of one AAC packet, interleaved.
pub type Block = [f32; BLOCK * 2];

/// One source of sound as an endless line of stereo frames.
#[derive(Default)]
pub struct Timeline {
    waiting: VecDeque<f32>,
    /// Frame number just after the last waiting one.
    end: i64,
    /// Whether the line continues straight from real sound.
    flowing: bool,
}

impl Timeline {
    /// Adds stereo samples that start at a recording time.
    pub fn push(&mut self, time: i64, samples: &[f32]) {
        let at = time_to_frames(time);
        let gap = at - self.end;
        let mut skip = 0;
        if !self.flowing || gap.abs() > TOLERANCE {
            if gap > 0 {
                self.waiting.extend(std::iter::repeat_n(0.0, gap as usize * 2));
                self.end = at;
            } else {
                skip = (gap.unsigned_abs() as usize * 2).min(samples.len());
            }
        }
        let new = &samples[skip..];
        self.waiting.extend(new);
        self.end += new.len() as i64 / 2;
        self.flowing |= !new.is_empty();
    }

    /// Takes the next block of the line. What has not arrived by now is silence.
    pub fn take(&mut self, number: i64) -> Block {
        let mut block = [0.0; BLOCK * 2];
        let have = self.waiting.len().min(block.len());
        for (to, from) in block.iter_mut().zip(self.waiting.drain(..have)) {
            *to = from;
        }
        if have < block.len() {
            self.end = (number + 1) * BLOCK as i64;
            self.flowing = false;
        }
        block
    }
}

pub fn add(total: &mut Block, block: &Block) {
    for (sum, sample) in total.iter_mut().zip(block) {
        *sum += sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::frames_to_time;

    fn frames(values: std::ops::Range<i64>) -> Vec<f32> {
        values.flat_map(|v| [v as f32, -v as f32]).collect()
    }

    fn left(block: &Block) -> Vec<i64> {
        block.iter().step_by(2).map(|v| *v as i64).collect()
    }

    #[test]
    fn packets_join_without_seams_despite_timestamp_noise() {
        let mut line = Timeline::default();
        for i in 0..10 {
            let noise = if i % 2 == 0 { 0 } else { 40 };
            line.push(frames_to_time(i * 480 + noise), &frames(i * 480..(i + 1) * 480));
        }
        for number in 0..4 {
            let from = number * BLOCK as i64;
            assert_eq!(left(&line.take(number)), (from..from + BLOCK as i64).collect::<Vec<_>>());
        }
    }

    #[test]
    fn late_starts_and_gaps_become_silence_in_the_right_place() {
        let mut line = Timeline::default();
        line.push(frames_to_time(100), &frames(100..200));
        line.push(frames_to_time(5000), &frames(5000..6000));
        let all: Vec<i64> = (0..6).flat_map(|number| left(&line.take(number))).collect();
        for (at, value) in all.into_iter().enumerate() {
            let at = at as i64;
            let expected =
                if (100..200).contains(&at) || (5000..6000).contains(&at) { at } else { 0 };
            assert_eq!(value, expected, "frame {at}");
        }
    }

    #[test]
    fn sound_that_arrives_too_late_does_not_shift_the_rest() {
        let mut line = Timeline::default();
        line.take(0);
        line.push(frames_to_time(500), &frames(500..2000));
        line.push(frames_to_time(2000), &frames(2000..3000));
        assert_eq!(left(&line.take(1)), (1024..2048).collect::<Vec<_>>());
    }

    #[test]
    fn drift_is_corrected_once_it_can_be_heard() {
        let mut line = Timeline::default();
        line.push(0, &frames(0..100));
        line.push(frames_to_time(100 + 2000), &frames(2100..3000));
        line.take(0);
        line.take(1);
        assert_eq!(left(&line.take(2))[60], 2108);
    }

    #[test]
    fn blocks_add_up() {
        let mut total = [0.25; BLOCK * 2];
        add(&mut total, &[0.5; BLOCK * 2]);
        assert_eq!(total, [0.75; BLOCK * 2]);
    }
}
