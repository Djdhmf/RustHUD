//! Goes to any picture of a clip, or through all of them in order.

use super::{
    decoder::{Decoder, Frame},
    gpu::Gpu,
    movie::Movie,
};
use std::sync::Arc;
use windows::{Win32::Foundation::E_FAIL, core::Error};

#[derive(Debug, thiserror::Error)]
pub enum Fault {
    #[error("the clip cannot be read: {0}")]
    File(#[from] std::io::Error),
    #[error("the clip cannot be decoded: {0}")]
    Windows(#[from] Error),
}

pub struct Reel {
    movie: Arc<Movie>,
    decoder: Decoder,
    /// The next picture the decoder gets.
    next: usize,
    /// The last picture that came out since the last jump.
    last: Option<usize>,
    drained: bool,
}

impl Reel {
    pub fn new(gpu: &Gpu, movie: Arc<Movie>) -> Result<Self, Fault> {
        let decoder = Decoder::new(gpu, &movie.format)?;
        Ok(Self { movie, decoder, next: 0, last: None, drained: false })
    }

    /// Does a small piece of the work towards a picture. Pictures on the way come out as well.
    pub fn step(&mut self, wanted: usize) -> Result<Option<(usize, Frame)>, Fault> {
        let key = self.movie.key_before(wanted);
        if self.last.is_some_and(|last| wanted <= last) || key > self.next {
            self.decoder.flush()?;
            (self.next, self.last, self.drained) = (key, None, false);
        }
        if let Some(frame) = self.take()? {
            return Ok(Some(frame));
        }
        if let Some(sample) = self.movie.pictures.get(self.next) {
            let data = self.movie.read(sample)?;
            if self.decoder.push(sample.time, sample.key, &data)? {
                self.next += 1;
            }
        } else if self.drained {
            // Everything went in, but the picture never came out.
            return Err(Error::from(E_FAIL).into());
        } else {
            self.decoder.drain()?;
            self.drained = true;
        }
        self.take()
    }

    fn take(&mut self) -> Result<Option<(usize, Frame)>, Fault> {
        let Some(frame) = self.decoder.take()? else { return Ok(None) };
        let number = self.movie.picture_at(frame.time);
        self.last = Some(number);
        Ok(Some((number, frame)))
    }
}
