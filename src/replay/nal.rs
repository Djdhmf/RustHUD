//! Encoders separate the pieces of a picture with start codes; MP4 wants their lengths instead,
//! and keeps the parameter sets apart.

use super::ring::Codec;

/// The pieces of an encoded picture, without start codes.
pub fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut at = 0;
    while at + 3 <= data.len() {
        if data[at..at + 3] == [0, 0, 1] {
            starts.push(at);
            at += 3;
        } else {
            at += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([data.len()]);
    let unit = |(start, end): (&usize, usize)| {
        let unit = &data[start + 3..end];
        // Zeros at the end belong to the next, longer start code.
        &unit[..unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1)]
    };
    starts.iter().zip(ends).map(unit).filter(|unit| !unit.is_empty()).collect()
}

#[derive(Debug, PartialEq)]
pub struct Parsed {
    /// Parameter sets in the order MP4 wants them. Empty for most pictures.
    pub headers: Vec<Vec<u8>>,
    /// The picture itself, each piece after its length.
    pub picture: Vec<u8>,
}

pub fn parse(codec: Codec, data: &[u8]) -> Parsed {
    let mut parsed = Parsed { headers: vec![], picture: Vec::with_capacity(data.len() + 16) };
    for unit in units(data) {
        let (is_header, is_marker) = match codec {
            Codec::H264 => (matches!(unit[0] & 0x1F, 7 | 8), unit[0] & 0x1F == 9),
            Codec::Hevc => (matches!(unit[0] >> 1 & 0x3F, 32..=34), unit[0] >> 1 & 0x3F == 35),
        };
        if is_header {
            parsed.headers.push(unit.to_vec());
        } else if !is_marker {
            parsed.picture.extend((unit.len() as u32).to_be_bytes());
            parsed.picture.extend(unit);
        }
    }
    parsed.headers.sort_by_key(|unit| match codec {
        Codec::H264 => unit[0] & 0x1F,
        Codec::Hevc => unit[0] >> 1 & 0x3F,
    });
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_both_kinds_of_start_code() {
        let data = [0, 0, 0, 1, 0x67, 5, 0, 0, 1, 0x68, 6, 0, 0, 0, 1, 0x65, 0, 0, 3, 1];
        assert_eq!(units(&data), [&[0x67, 5][..], &[0x68, 6], &[0x65, 0, 0, 3, 1]]);
        assert!(units(&[]).is_empty() && units(&[0, 0, 1]).is_empty());
    }

    #[test]
    fn keeps_headers_apart_and_measures_the_rest() {
        // Delimiter, PPS, SPS, picture.
        let data = [0, 0, 1, 9, 0xF0, 0, 0, 1, 0x68, 6, 0, 0, 1, 0x67, 5, 0, 0, 1, 0x65, 7, 7];
        let parsed = parse(Codec::H264, &data);
        assert_eq!(parsed.headers, [vec![0x67, 5], vec![0x68, 6]]);
        assert_eq!(parsed.picture, [0, 0, 0, 3, 0x65, 7, 7]);
        let hevc =
            [0, 0, 1, 0x44, 1, 1, 0, 0, 1, 0x40, 1, 2, 0, 0, 1, 0x42, 1, 3, 0, 0, 1, 0x26, 1];
        let parsed = parse(Codec::Hevc, &hevc);
        assert_eq!(parsed.headers, [vec![0x40, 1, 2], vec![0x42, 1, 3], vec![0x44, 1, 1]]);
        assert_eq!(parsed.picture, [0, 0, 0, 2, 0x26, 1]);
    }
}
