//! The GPU's own video encoder, through Media Foundation.

use super::{SECOND, convert::Target, gpu::Gpu, linger, ring::Codec};
use std::{
    mem::ManuallyDrop,
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_TIMEOUT, LUID},
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::*},
    },
    core::{GUID, Interface, Result},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bits_per_second: u32,
    /// Pictures from one keyframe to the next.
    pub keyframe_every: u32,
}

/// An encoded picture as the encoder delivers it, with start codes.
pub struct Encoded {
    pub time: i64,
    pub key: bool,
    pub data: Vec<u8>,
}

pub struct Encoder {
    activate: IMFActivate,
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    manager: IMFDXGIDeviceManager,
    fps: u32,
    /// How many pictures the encoder has asked for.
    wanted: u32,
    /// Pictures handed over that have not come out yet.
    inside: usize,
    drained: bool,
}

impl Encoder {
    /// Fails when this GPU has no encoder for the codec.
    pub fn new(gpu: &Gpu, settings: &Settings) -> Result<Self> {
        let mut last = E_FAIL.into();
        for activate in find(gpu.luid, settings.codec)? {
            match Self::start(gpu, activate.clone(), settings) {
                Ok(encoder) => return Ok(encoder),
                Err(error) => {
                    unsafe {
                        let _ = activate.ShutdownObject();
                    }
                    last = error;
                }
            }
        }
        Err(last)
    }

    fn start(gpu: &Gpu, activate: IMFActivate, settings: &Settings) -> Result<Self> {
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(&gpu.device, token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let output = media_type(subtype(settings.codec), settings)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, settings.bits_per_second)?;
            let profile = match settings.codec {
                Codec::H264 => eAVEncH264VProfile_High.0,
                Codec::Hevc => eAVEncH265VProfile_Main_420_8.0,
            };
            output.SetUINT32(&MF_MT_VIDEO_PROFILE, profile as u32)?;
            let codec: ICodecAPI = transform.cast()?;
            let set = |name: &str, key: GUID, value: VARIANT| {
                if let Err(error) = codec.SetValue(&key, &value) {
                    tracing::debug!(%error, name, "encoder setting not taken");
                }
            };
            // A steady rate keeps the buffer's memory use predictable.
            let steady = eAVEncCommonRateControlMode_CBR.0 as u32;
            set("rate control", CODECAPI_AVEncCommonRateControlMode, number(steady));
            set("bitrate", CODECAPI_AVEncCommonMeanBitRate, number(settings.bits_per_second));
            set("keyframes", CODECAPI_AVEncMPVGOPSize, number(settings.keyframe_every));
            // Pictures leave in the order they came in.
            set("reordering", CODECAPI_AVEncMPVDefaultBPictureCount, number(0));
            transform.SetOutputType(0, &output, 0)?;
            transform.SetInputType(0, &media_type(MFVideoFormat_NV12, settings)?, 0)?;

            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let events = transform.cast()?;
            Ok(Self {
                activate,
                transform,
                events,
                manager,
                fps: settings.fps,
                wanted: 0,
                inside: 0,
                drained: false,
            })
        }
    }

    /// Whether the encoder takes another picture now.
    pub fn is_ready(&self) -> bool {
        self.wanted > 0
    }

    /// Pictures still being encoded. Their textures must not be drawn to.
    pub fn inside(&self) -> usize {
        self.inside
    }

    pub fn push(&mut self, target: &Target, time: i64) -> Result<()> {
        unsafe {
            let texture: &ID3D11Texture2D = &target.texture;
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(SECOND / self.fps as i64)?;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        self.wanted = self.wanted.saturating_sub(1);
        self.inside += 1;
        Ok(())
    }

    /// Asks for a keyframe soon instead of at its usual time. Encoders may ignore it.
    pub fn ask_for_key(&self) {
        let asked = self.transform.cast::<ICodecAPI>().and_then(|codec| unsafe {
            codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &number(1))
        });
        if let Err(error) = asked {
            tracing::debug!(%error, "no early keyframe");
        }
    }

    /// Handles what the encoder has reported and returns finished pictures. Never waits.
    pub fn poll(&mut self) -> Result<Vec<Encoded>> {
        let mut done = vec![];
        loop {
            let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(done),
                Err(error) => return Err(error),
            };
            unsafe {
                event.GetStatus()?.ok()?;
                let kind = MF_EVENT_TYPE(event.GetType()? as i32);
                if kind == METransformNeedInput {
                    self.wanted += 1;
                } else if kind == METransformHaveOutput {
                    done.extend(self.take()?);
                } else if kind == METransformDrainComplete {
                    self.drained = true;
                }
            }
        }
    }

    /// Has the encoder finish everything it holds and returns the last pictures.
    pub fn finish(&mut self) -> Result<Vec<Encoded>> {
        let mut last = vec![];
        if !self.drained {
            unsafe {
                self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
                self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            }
        }
        let end = Instant::now() + Duration::from_secs(1);
        while !self.drained {
            last.extend(self.poll()?);
            if Instant::now() > end {
                return Err(ERROR_TIMEOUT.into());
            }
            sleep(Duration::from_millis(1));
        }
        Ok(last)
    }

    unsafe fn take(&mut self) -> Result<Option<Encoded>> {
        unsafe {
            let mut output = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let result = self.transform.ProcessOutput(0, &mut output, &mut status);
            let [output] = output;
            let sample = ManuallyDrop::into_inner(output.pSample);
            drop(ManuallyDrop::into_inner(output.pEvents));
            if let Err(error) = result {
                if error.code() != MF_E_TRANSFORM_STREAM_CHANGE {
                    return Err(error);
                }
                let changed = self.transform.GetOutputAvailableType(0, 0)?;
                self.transform.SetOutputType(0, &changed, 0)?;
                return Ok(None);
            }
            let sample = sample.ok_or(E_FAIL)?;
            self.inside = self.inside.saturating_sub(1);
            Ok(Some(Encoded {
                time: sample.GetSampleTime()?,
                key: sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0,
                data: read(&sample)?,
            }))
        }
    }
}

impl Drop for Encoder {
    /// Lets the encoder finish what it holds. Its own threads still use the device until then, and
    /// taking that away under them crashes the whole program.
    fn drop(&mut self) {
        unsafe {
            if let Err(error) = self.finish() {
                tracing::warn!(%error, "the encoder did not finish");
            }
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            sleep(Duration::from_millis(50));
            let _ = self.activate.ShutdownObject();
            linger::keep((
                self.activate.clone(),
                self.transform.clone(),
                self.events.clone(),
                self.manager.clone(),
            ));
        }
    }
}

/// Copies a sample's bytes.
pub(super) fn read(sample: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut len))?;
        let bytes = std::slice::from_raw_parts(data, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}

/// Hardware encoders on one GPU, best first.
fn find(luid: LUID, codec: Codec) -> Result<Vec<IMFActivate>> {
    let output =
        MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
    let id = [luid.LowPart.to_le_bytes(), luid.HighPart.to_le_bytes()].concat();
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        let mut only = None;
        MFCreateAttributes(&mut only, 1)?;
        let only: IMFAttributes = only.ok_or(E_FAIL)?;
        only.SetBlob(&MFT_ENUM_ADAPTER_LUID, &id)?;
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&output),
            &only,
            &mut list,
            &mut count,
        )?;
        let found = (0..count as usize).filter_map(|i| (*list.add(i)).take()).collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

pub(super) fn subtype(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
    }
}

fn media_type(format: GUID, settings: &Settings) -> Result<IMFMediaType> {
    let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &format)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(settings.width, settings.height))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(settings.fps, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(kind)
    }
}

fn variant(vt: VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    let inner = VARIANT_0_0 { vt, Anonymous: value, ..Default::default() };
    VARIANT { Anonymous: VARIANT_0 { Anonymous: ManuallyDrop::new(inner) } }
}

fn number(value: u32) -> VARIANT {
    variant(VT_UI4, VARIANT_0_0_0 { ulVal: value })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{
        convert::{Converter, Source, tests::fill},
        mp4, nal,
        ring::{Picture, Ring, VideoFormat},
    };
    use std::process::Command;
    use windows::Win32::{Foundation::HWND, Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM};

    /// Encodes four seconds of changing colors and has ffmpeg read them back.
    #[test]
    fn hardware_encoder_makes_playable_pictures_with_a_keyframe_every_second() {
        if crate::common::no_hardware() {
            return;
        }
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.unwrap();
        let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
        let converter = Converter::new(&gpu).unwrap();
        let (width, height, fps) = (1280, 800, 60);
        for codec in [Codec::Hevc, Codec::H264] {
            let bits_per_second = 16_000_000;
            let settings =
                Settings { codec, width, height, fps, bits_per_second, keyframe_every: 60 };
            let mut encoder = match Encoder::new(&gpu, &settings) {
                Ok(encoder) => encoder,
                Err(error) => {
                    eprintln!("skipped {codec:?}: {error}");
                    continue;
                }
            };
            let targets: Vec<_> =
                (0..8).map(|_| Target::new(&gpu, width, height).unwrap()).collect();
            let source = Source::new(&gpu, width, height, DXGI_FORMAT_B8G8R8A8_UNORM).unwrap();
            let mut ring = Ring::new(60 * SECOND);
            let (mut pushed, mut got, mut most) = (0, 0, 0);
            let mut keys = vec![];
            for _ in 0..5000 {
                for picture in encoder.poll().unwrap() {
                    let parsed = nal::parse(codec, &picture.data);
                    if picture.key {
                        keys.push(got);
                        let headers = parsed.headers;
                        ring.set_format(VideoFormat { codec, width, height, headers });
                    }
                    let (time, key) = (picture.time, picture.key);
                    assert_eq!(time, got as i64 * SECOND / fps as i64, "out of order");
                    ring.push_picture(Picture { time, key, data: parsed.picture.into() });
                    got += 1;
                }
                if got == 240 {
                    break;
                }
                most = most.max(encoder.inside());
                if pushed < 240 + 8 && encoder.is_ready() && encoder.inside() < targets.len() {
                    let target = &targets[pushed as usize % targets.len()];
                    let level = pushed as f32 / 255.0;
                    fill(&gpu, &source, [level, 0.5, 1.0 - level, 1.0]);
                    converter.convert(&gpu, &source, 1.0, target);
                    encoder.push(target, pushed * SECOND / fps as i64).unwrap();
                    pushed += 1;
                } else {
                    sleep(Duration::from_millis(1));
                }
            }
            println!("{codec:?}: {got} pictures, keyframes {keys:?}, at most {most} inside");
            assert_eq!((got, keys), (240, vec![0, 60, 120, 180]));
            let clip = ring.snapshot().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("clip.mp4");
            mp4::write(&clip, &mut std::fs::File::create(&path).unwrap()).unwrap();
            let decode = Command::new("ffmpeg")
                .args(["-v", "error", "-xerror", "-i"])
                .arg(&path)
                .args(["-f", "null", "-"])
                .output();
            if let Ok(output) = decode {
                assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
            }
        }
    }
}
