use crate::resource;
use oxideav_core::{
    CodecId, CodecParameters, Decoder, Demuxer, Frame, MediaType, Packet, PixelFormat,
    RuntimeContext, StreamInfo, TimeBase, VideoFrame, VideoPlane,
};
use std::{
    io::{Cursor, Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex},
};

const MAX_PIXELS: u64 = 2 << 20;

pub(super) struct Picture {
    pub ms: u32,
    pub image: resource::Bitmap,
}

pub(super) struct Pipeline {
    demux: Box<dyn Demuxer>,
    decoder: Box<dyn Decoder>,
    stream: StreamInfo,
    flushed: bool,
    fallback_pts: i64,
    pub duration: u32,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
}

fn millis(base: TimeBase, pts: i64) -> u32 {
    ((pts as i128 * base.num() as i128 * 1000) / base.den().max(1) as i128)
        .clamp(0, u32::MAX as i128) as u32
}

impl Pipeline {
    pub fn open(bytes: Arc<[u8]>) -> Result<Self, String> {
        let mut context = RuntimeContext::new();
        oxideav_mpeg4video::register(&mut context);
        oxideav_h263::codec::register(&mut context);
        let demux = oxideav_mp4::demux::open(Box::new(Cursor::new(bytes)), &context.codecs)
            .map_err(|e| e.to_string())?;
        let has_audio = demux
            .streams()
            .iter()
            .any(|s| s.params.media_type == MediaType::Audio);
        let mut stream = demux
            .streams()
            .iter()
            .find(|s| s.params.media_type == MediaType::Video)
            .cloned()
            .ok_or("container has no video track")?;
        let width = stream.params.width.unwrap_or(0);
        let height = stream.params.height.unwrap_or(0);
        if width as u64 * height as u64 > MAX_PIXELS {
            return Err("video exceeds pixel budget".into());
        }
        stream.params.limits.max_pixels_per_frame = MAX_PIXELS;
        stream.params.limits.max_alloc_bytes_per_frame = 32 << 20;
        stream.params.limits.max_arenas_in_flight = 4;
        let duration = stream
            .duration
            .map(|d| millis(stream.time_base, d))
            .or_else(|| {
                demux
                    .duration_micros()
                    .map(|t| (t / 1000).clamp(0, u32::MAX as i64) as u32)
            })
            .ok_or("video duration is unavailable")?;
        let decoder = context
            .codecs
            .first_decoder(&stream.params)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            demux,
            decoder,
            stream,
            flushed: false,
            fallback_pts: 0,
            duration,
            width,
            height,
            has_audio,
        })
    }

    pub fn next(&mut self) -> Result<Option<Picture>, String> {
        for _ in 0..100000 {
            match self.decoder.receive_frame() {
                Ok(Frame::Video(frame)) => {
                    let params = self
                        .decoder
                        .output_params()
                        .unwrap_or_else(|| self.stream.params.clone());
                    let mut width = params.width.unwrap_or(self.width);
                    let mut height = params.height.unwrap_or(self.height);
                    let mut pixel_format = params.pixel_format;
                    if self.stream.params.codec_id == CodecId::new("h263") {
                        // This backend publishes tightly packed H.263 planes,
                        // but does not publish output_params. Their stride is
                        // the decoded width, including a source-format change.
                        let plane = frame
                            .image_planes()
                            .first()
                            .ok_or("missing H.263 luma plane")?;
                        if plane.stride == 0 || plane.data.len() % plane.stride != 0 {
                            return Err("invalid H.263 luma plane".into());
                        }
                        width = u32::try_from(plane.stride).map_err(|_| "H.263 width overflow")?;
                        height = u32::try_from(plane.data.len() / plane.stride)
                            .map_err(|_| "H.263 height overflow")?;
                        pixel_format = Some(PixelFormat::Yuv420P);
                    }
                    if width == 0
                        || height == 0
                        || width as u64 * height as u64 > MAX_PIXELS
                        || pixel_format != Some(PixelFormat::Yuv420P)
                    {
                        return Err(format!(
                            "unsupported decoded video shape {width}x{height} {pixel_format:?}"
                        ));
                    }
                    let ms = millis(
                        self.stream.time_base,
                        frame.pts.unwrap_or(self.fallback_pts),
                    );
                    self.fallback_pts = frame.pts.unwrap_or(self.fallback_pts).saturating_add(
                        self.stream.time_base.ticks_of(
                            1.0 / self
                                .stream
                                .params
                                .frame_rate
                                .map(|r| r.num as f64 / r.den.max(1) as f64)
                                .unwrap_or(30.0),
                        ),
                    );
                    let image = yuv_to_rgb(&frame, width as usize, height as usize)?;
                    self.width = width;
                    self.height = height;
                    return Ok(Some(Picture { ms, image }));
                }
                Ok(Frame::StreamParams(params)) => {
                    self.stream.params = *params;
                }
                Ok(_) => {}
                Err(oxideav_core::Error::Eof) => return Ok(None),
                Err(oxideav_core::Error::NeedMore) => {
                    if self.flushed {
                        return Ok(None);
                    }
                    match self.demux.next_packet() {
                        Ok(packet) => {
                            if packet.stream_index == self.stream.index {
                                self.decoder
                                    .send_packet(&packet)
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                        Err(oxideav_core::Error::Eof) => {
                            self.flushed = true;
                            self.decoder.flush().map_err(|e| e.to_string())?;
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("video packet budget exceeded".into())
    }
}

fn yuv_to_rgb(frame: &VideoFrame, w: usize, h: usize) -> Result<resource::Bitmap, String> {
    let planes = frame.image_planes();
    if planes.len() < 3 {
        return Err("video planes are missing".into());
    }
    let sample = |plane: usize, x: usize, y: usize| -> Result<i32, String> {
        let p = &planes[plane];
        let at = y
            .checked_mul(p.stride)
            .and_then(|i| i.checked_add(x))
            .ok_or("video plane overflow")?;
        p.data
            .get(at)
            .map(|b| *b as i32)
            .ok_or_else(|| "truncated video plane".into())
    };
    let mut pixels = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let c = (sample(0, x, y)? - 16).max(0);
            let d = sample(1, x / 2, y / 2)? - 128;
            let e = sample(2, x / 2, y / 2)? - 128;
            pixels.extend_from_slice(&[
                ((298 * c + 409 * e + 128) >> 8).clamp(0, 255) as u8,
                ((298 * c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8,
                ((298 * c + 516 * d + 128) >> 8).clamp(0, 255) as u8,
            ]);
        }
    }
    Ok(resource::Bitmap {
        width: w,
        height: h,
        pixels,
        palette: None,
        alpha: resource::Alpha::Opaque,
    })
}

pub(super) fn rgb_to_yuv(image: &resource::Bitmap, pts: i64) -> VideoFrame {
    let (w, h) = (image.width, image.height);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut y = vec![0; w * h];
    let mut u = vec![0; cw * ch];
    let mut v = vec![0; cw * ch];
    for row in 0..h {
        for col in 0..w {
            let (r, g, b) = image.rgb(col, row);
            y[row * w + col] = (((66 * r as i32 + 129 * g as i32 + 25 * b as i32 + 128) >> 8) + 16)
                .clamp(0, 255) as u8;
        }
    }
    for row in 0..ch {
        for col in 0..cw {
            let (mut us, mut vs, mut n) = (0, 0, 0);
            for yy in row * 2..(row * 2 + 2).min(h) {
                for xx in col * 2..(col * 2 + 2).min(w) {
                    let (r, g, b) = image.rgb(xx, yy);
                    us += ((-38 * r as i32 - 74 * g as i32 + 112 * b as i32 + 128) >> 8) + 128;
                    vs += ((112 * r as i32 - 94 * g as i32 - 18 * b as i32 + 128) >> 8) + 128;
                    n += 1;
                }
            }
            u[row * cw + col] = (us / n).clamp(0, 255) as u8;
            v[row * cw + col] = (vs / n).clamp(0, 255) as u8;
        }
    }
    VideoFrame {
        pts: Some(pts),
        planes: vec![
            VideoPlane { stride: w, data: y },
            VideoPlane {
                stride: cw,
                data: u,
            },
            VideoPlane {
                stride: cw,
                data: v,
            },
        ],
    }
}

#[derive(Clone)]
struct Output(Arc<Mutex<Cursor<Vec<u8>>>>);
impl Read for Output {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().read(b)
    }
}
impl Write for Output {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for Output {
    fn seek(&mut self, s: SeekFrom) -> std::io::Result<u64> {
        self.0.lock().unwrap().seek(s)
    }
}

pub(super) fn encode(frames: Vec<VideoFrame>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    encode_as(frames, width, height, "mpeg4video")
}

fn encode_as(
    frames: Vec<VideoFrame>,
    width: u32,
    height: u32,
    codec: &str,
) -> Result<Vec<u8>, String> {
    if frames.is_empty() {
        return Err("recording has no frames".into());
    }
    let mut params = CodecParameters::video(CodecId::new(codec));
    params.width = Some(width);
    params.height = Some(height);
    params.pixel_format = Some(PixelFormat::Yuv420P);
    params.frame_rate = Some(oxideav_core::Rational::new(10, 1));
    let mut encoder = match codec {
        "h263" => oxideav_h263::codec::make_encoder(&params),
        _ => oxideav_mpeg4video::make_encoder(&params),
    }
    .map_err(|e| e.to_string())?;
    let mut packets = Vec::new();
    let drain = |encoder: &mut dyn oxideav_core::Encoder,
                 packets: &mut Vec<Packet>|
     -> Result<(), String> {
        loop {
            match encoder.receive_packet() {
                Ok(mut packet) => {
                    packet.stream_index = 0;
                    packets.push(packet);
                }
                Err(oxideav_core::Error::NeedMore | oxideav_core::Error::Eof) => return Ok(()),
                Err(e) => return Err(e.to_string()),
            }
        }
    };
    for frame in frames {
        encoder
            .send_frame(&Frame::Video(frame))
            .map_err(|e| e.to_string())?;
        drain(encoder.as_mut(), &mut packets)?;
    }
    encoder.flush().map_err(|e| e.to_string())?;
    drain(encoder.as_mut(), &mut packets)?;
    let base = packets
        .first()
        .map(|p| p.time_base)
        .ok_or("encoder returned no packets")?;
    for packet in &mut packets {
        if packet.duration.is_none() {
            packet.duration = Some(base.ticks_of(0.1));
        }
    }
    let stream = StreamInfo {
        index: 0,
        time_base: base,
        duration: None,
        start_time: Some(0),
        params: encoder.output_params().clone(),
    };
    let out = Output(Arc::new(Mutex::new(Cursor::new(Vec::new()))));
    let mut mux =
        oxideav_mp4::muxer::open(Box::new(out.clone()), &[stream]).map_err(|e| e.to_string())?;
    mux.write_header().map_err(|e| e.to_string())?;
    for packet in packets {
        mux.write_packet(&packet).map_err(|e| e.to_string())?;
    }
    mux.write_trailer().map_err(|e| e.to_string())?;
    drop(mux);
    let bytes = out.0.lock().unwrap().get_ref().clone();
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mp_video_mpeg4_container_roundtrip_preserves_pixels_and_pts() {
        let mut frames = Vec::new();
        for (i, color) in [[220, 30, 30], [20, 40, 220]].iter().enumerate() {
            let image = resource::Bitmap {
                width: 16,
                height: 16,
                pixels: color.repeat(256),
                palette: None,
                alpha: resource::Alpha::Opaque,
            };
            frames.push(rgb_to_yuv(&image, i as i64));
        }
        let bytes = encode(frames, 16, 16).unwrap();
        let mut pipe = Pipeline::open(bytes.into()).unwrap();
        assert_eq!((pipe.width, pipe.height), (16, 16));
        let first = pipe.next().unwrap().unwrap();
        let second = pipe.next().unwrap().unwrap();
        assert!(first.image.pixels[0] > 170);
        assert!(second.image.pixels[2] > 170);
        assert!(second.ms > first.ms);
        assert!(pipe.next().unwrap().is_none());
        assert!(pipe.duration >= second.ms);
    }
    #[test]
    fn mp_video_h263_container_decodes_a_synthetic_baseline_picture() {
        let image = resource::Bitmap {
            width: 128,
            height: 96,
            pixels: [220, 30, 30].repeat(128 * 96),
            palette: None,
            alpha: resource::Alpha::Opaque,
        };
        let bytes = encode_as(vec![rgb_to_yuv(&image, 0)], 128, 96, "h263").unwrap();
        let mut pipe = Pipeline::open(bytes.into()).unwrap();
        let frame = pipe.next().unwrap().unwrap();
        assert_eq!((frame.image.width, frame.image.height), (128, 96));
        assert!(frame.image.pixels[0] > 170);
        assert!(frame.image.pixels[2] < 80);
        assert!(pipe.next().unwrap().is_none());
    }
}
