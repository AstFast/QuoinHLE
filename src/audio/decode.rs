//! The seam a decoder is pulled through, rather than handed a file and a buffer.
//!
//! Today every decoder in this tree produces a whole clip at once: [`crate::audio::media_decode`]
//! runs Symphonia to the end, and the frame-based ones here (QCELP, iMelody, SMAF) decode what they
//! were given and stop. That is why a speaker holds a decoded clip in memory for as long as it is
//! cached, why the cache needs a byte budget at all, and why a three-minute track costs thirty
//! megabytes.
//!
//! This trait is the shape that changes it: a decoder is *asked* for frames. The whole-clip
//! implementations become a [`Whole`] view over the buffer they already produce, which is exactly
//! today's behaviour behind the new interface — and a frame-based codec can implement it directly,
//! reading one frame at a time from a ring instead of from a `Vec` of the entire clip. Until that
//! second implementation exists, this file is the seam and nothing more, and it says so.

use crate::audio::media_decode::{self, Decoded};

/// One clip, asked for frames.
pub trait Decoder: Send {
    /// The source rate the frames are at.
    fn rate(&self) -> u32;

    /// How many frames the decoder expects to produce, when it can say. A whole-file decode knows;
    /// a streaming one may not.
    fn frames(&self) -> Option<usize> {
        None
    }

    /// Fill `out` with up to `out.len()` frames, mono. `Ok(0)` is the end of the clip.
    fn read(&mut self, out: &mut [f32]) -> Result<usize, String>;

    /// Frames the container handed over that the codec refused, for the report.
    fn dropped(&self) -> usize {
        0
    }

    /// Whether the container asked to be re-probed part-way through — a chained stream this host
    /// does not follow.
    fn chained(&self) -> bool {
        false
    }
}

/// A clip that is already decoded, read out of its buffer.
///
/// The whole-file path, behind the pull interface: the same samples in the same order, handed over
/// in whatever sizes the caller asks for. It exists so that the callers can be written against
/// [`Decoder`] before any decoder in the tree can stream.
pub struct Whole {
    decoded: Decoded,
    at: usize,
}

impl Whole {
    pub fn new(decoded: Decoded) -> Self {
        Whole { decoded, at: 0 }
    }
}

impl Decoder for Whole {
    fn rate(&self) -> u32 {
        self.decoded.rate
    }

    fn frames(&self) -> Option<usize> {
        Some(self.decoded.samples.len())
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, String> {
        let left = self.decoded.samples.len().saturating_sub(self.at);
        let take = left.min(out.len());
        out[..take].copy_from_slice(&self.decoded.samples[self.at..self.at + take]);
        self.at += take;
        Ok(take)
    }

    fn dropped(&self) -> usize {
        self.decoded.dropped
    }

    fn chained(&self) -> bool {
        self.decoded.chained
    }
}

/// Read a decoder to its end, which is what every caller does today.
///
/// The buffer is sized once from `frames()` where the decoder knows, so a long clip is not copied
/// through a dozen doublings on the way to its final size.
pub fn drain(mut decoder: Box<dyn Decoder>) -> Result<Decoded, String> {
    let rate = decoder.rate();
    let mut samples = Vec::with_capacity(decoder.frames().unwrap_or(0));
    let mut chunk = vec![0.0f32; 4_096];
    loop {
        let read = decoder.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        samples.extend_from_slice(&chunk[..read]);
    }
    if samples.is_empty() {
        return Err("the decoder produced no audio samples".to_string());
    }
    Ok(Decoded {
        rate,
        samples,
        dropped: decoder.dropped(),
        chained: decoder.chained(),
    })
}

/// Open a clip with whichever decoder claims it.
///
/// The order is the format's own: the containers this host reads itself are looked at first, because
/// they are the ones Symphonia would otherwise probe and mis-name; everything else goes to the
/// chosen backend. `name` is the source's own name when the caller has one — vgmstream uses its
/// extension as a hint and may reopen it, while the other backends ignore it.
pub fn open(
    backend: crate::audio::out::AudioBackend,
    bytes: &[u8],
    name: &str,
) -> Result<Box<dyn Decoder>, String> {
    fn whole(rate: u32, samples: Vec<f32>) -> Box<dyn Decoder> {
        Box::new(Whole::new(Decoded::whole(rate, samples)))
    }
    if crate::audio::smaf::looks_like(bytes) {
        let (rate, samples) = crate::audio::smaf::decode(bytes)?;
        return Ok(whole(rate, samples));
    }
    if crate::audio::imelody::looks_like(bytes) {
        let (rate, samples) = crate::audio::imelody::decode(bytes)?;
        return Ok(whole(rate, samples));
    }
    fn default_flow(bytes: &[u8]) -> Result<Box<dyn Decoder>, String> {
        match crate::audio::qcelp::decode_qcp(bytes) {
            Ok((rate, samples)) => Ok(Box::new(Whole::new(Decoded::whole(rate, samples)))),
            Err(_) => media_decode::decode(bytes)
                .map(|decoded| Box::new(Whole::new(decoded)) as Box<dyn Decoder>),
        }
    }
    match backend {
        crate::audio::out::AudioBackend::Rust => default_flow(bytes),
        crate::audio::out::AudioBackend::Ffmpeg => {
            #[cfg(feature = "ffmpeg")]
            {
                let (rate, samples) = crate::audio::ffmpeg_decode::decode(bytes)?;
                Ok(whole(rate, samples))
            }
            #[cfg(not(feature = "ffmpeg"))]
            {
                default_flow(bytes)
            }
        }
        crate::audio::out::AudioBackend::Vgmstream => {
            // vgmstream first, then the default flow: its own codecs cover the game containers,
            // and a format it does not know is not a reason to give up on the clip.
            #[cfg(feature = "vgmstream")]
            {
                match crate::audio::vgmstream_decode::decode(bytes, name) {
                    Ok(decoded) => Ok(Box::new(Whole::new(decoded)) as Box<dyn Decoder>),
                    Err(_) => default_flow(bytes),
                }
            }
            #[cfg(not(feature = "vgmstream"))]
            {
                let _ = name;
                default_flow(bytes)
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/decode.rs"]
mod tests;
