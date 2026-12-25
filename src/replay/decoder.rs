//! Turns the pictures of a clip back into textures, with the decoders that come with Windows.

use super::{
    gpu::Gpu,
    linger,
    ring::{Codec, VideoFormat},
};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::E_FAIL, Graphics::Direct3D11::ID3D11Texture2D, Media::MediaFoundation::*,
        System::Com::CoTaskMemFree,
    },
    core::{Interface, Result},
};

/// A decoded picture. The texture belongs to the decoder, which reuses it after this is dropped.
pub struct Frame {
    pub time: i64,
    pub texture: ID3D11Texture2D,
    /// Which of the texture's layers holds the picture.
    pub layer: u32,
    _sample: IMFSample,
}

pub struct Decoder {
    activate: IMFActivate,
    transform: IMFTransform,
    manager: IMFDXGIDeviceManager,
    codec: Codec,
    /// Parameter sets with start codes, sent along with every keyframe.
    headers: Vec<u8>,
}

/// Whether Windows can decode this. HEVC comes with an add-on that some PCs lack.
pub fn exists(codec: Codec) -> bool {
    find(codec).is_ok_and(|found| !found.is_empty())
}

impl Decoder {
    pub fn new(gpu: &Gpu, format: &VideoFormat) -> Result<Self> {
        let activate = find(format.codec)?.into_iter().next();
        let activate = activate.ok_or(MF_E_TOPO_CODEC_NOT_FOUND)?;
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(&gpu.device, token)?;
            // Pictures come out as soon as they are done. None of them wait for a later one.
            transform.GetAttributes()?.SetUINT32(&MF_LOW_LATENCY, 1)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &super::encoder::subtype(format.codec))?;
            let size = (format.width as u64) << 32 | format.height as u64;
            input.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
            transform.SetInputType(0, &input, 0)?;
            let headers =
                format.headers.iter().flat_map(|unit| [&[0, 0, 0, 1], &unit[..]].concat());
            let decoder = Self {
                activate,
                transform,
                manager,
                codec: format.codec,
                headers: headers.collect(),
            };
            decoder.choose_output()?;
            decoder.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            decoder.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(decoder)
        }
    }

    fn choose_output(&self) -> Result<()> {
        unsafe {
            for i in 0.. {
                let kind = self.transform.GetOutputAvailableType(0, i)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    return self.transform.SetOutputType(0, &kind, 0);
                }
            }
        }
        Ok(())
    }

    /// Adds a picture as the clip stores it. Returns false when `take` has to be called first.
    pub fn push(&mut self, time: i64, key: bool, picture: &[u8]) -> Result<bool> {
        let mut data = if key { self.headers.clone() } else { vec![] };
        data.extend(with_start_codes(picture).ok_or(E_FAIL)?);
        unsafe {
            let sample = super::aac::sample(&data)?;
            sample.SetSampleTime(time)?;
            if key {
                sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            match self.transform.ProcessInput(0, &sample, 0) {
                Ok(()) => Ok(true),
                Err(error) if error.code() == MF_E_NOTACCEPTING => Ok(false),
                Err(error) => Err(error),
            }
        }
    }

    /// The next finished picture, if there is one.
    pub fn take(&mut self) -> Result<Option<Frame>> {
        loop {
            let mut output = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let result = unsafe { self.transform.ProcessOutput(0, &mut output, &mut status) };
            let [output] = output;
            let sample = ManuallyDrop::into_inner(output.pSample);
            drop(ManuallyDrop::into_inner(output.pEvents));
            match result {
                Ok(()) => {
                    let Some(sample) = sample else { continue };
                    return self.frame(sample).map(Some);
                }
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.choose_output()?
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) => return Err(error),
            }
        }
    }

    fn frame(&self, sample: IMFSample) -> Result<Frame> {
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut texture = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut texture)?;
            let texture = ID3D11Texture2D::from_raw(texture);
            let (time, layer) = (sample.GetSampleTime()?, buffer.GetSubresourceIndex()?);
            Ok(Frame { time, texture, layer, _sample: sample })
        }
    }

    /// Forgets everything, so that any keyframe can come next.
    pub fn flush(&mut self) -> Result<()> {
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) }
    }

    /// No more pictures follow, so the decoder must hand out those it holds.
    pub fn drain(&mut self) -> Result<()> {
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }
    }

    pub fn codec(&self) -> Codec {
        self.codec
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.flush();
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.activate.ShutdownObject();
        }
        linger::keep((self.activate.clone(), self.transform.clone(), self.manager.clone()));
    }
}

fn find(codec: Codec) -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: super::encoder::subtype(codec),
    };
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            None,
            &mut list,
            &mut count,
        )?;
        let found = (0..count as usize).filter_map(|i| (*list.add(i)).take()).collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

/// Puts start codes back where MP4 has lengths.
fn with_start_codes(picture: &[u8]) -> Option<Vec<u8>> {
    let (mut data, mut rest) = (Vec::with_capacity(picture.len()), picture);
    while !rest.is_empty() {
        let len = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let unit = rest[4..].get(..len)?;
        data.extend([0, 0, 0, 1]);
        data.extend(unit);
        rest = &rest[4 + len..];
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::nal;

    #[test]
    fn start_codes_replace_lengths() {
        let data = [0, 0, 0, 1, 0x65, 7, 7, 0, 0, 0, 1, 0x65, 8];
        let picture = nal::parse(Codec::H264, &data).picture;
        assert_eq!(with_start_codes(&picture).unwrap(), data);
        assert_eq!(with_start_codes(&[]), Some(vec![]));
        assert_eq!(with_start_codes(&[0, 0, 0, 9, 1]), None);
        assert_eq!(with_start_codes(&[0, 0]), None);
    }
}
