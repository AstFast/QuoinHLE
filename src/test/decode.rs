// The pull interface is only worth having if it hands over exactly the samples the buffer held, in
// any chunking, and if the dispatch through it is the same dispatch that was there before.

use super::*;
use crate::audio::out::AudioBackend;

fn decoded(samples: Vec<f32>) -> Decoded {
    Decoded {
        rate: 8_000,
        samples,
        dropped: 3,
        chained: true,
    }
}

#[test]
fn a_whole_clip_reads_out_exactly_in_any_chunking() {
    let samples: Vec<f32> = (0..1_000).map(|i| i as f32 * 0.001).collect();
    for chunk in [1usize, 7, 64, 999, 1_000, 4_096] {
        let mut whole = Whole::new(decoded(samples.clone()));
        let mut out = vec![0.0f32; chunk];
        let mut seen = Vec::new();
        loop {
            let read = whole.read(&mut out).expect("a whole clip cannot fail");
            if read == 0 {
                break;
            }
            seen.extend_from_slice(&out[..read]);
        }
        assert_eq!(seen, samples, "chunk size {chunk} has to be lossless");
        assert_eq!(whole.frames(), Some(samples.len()));
        assert_eq!(whole.rate(), 8_000);
        assert_eq!(whole.dropped(), 3);
        assert!(whole.chained());
    }
}

#[test]
fn draining_a_whole_clip_gives_back_what_it_held() {
    let samples: Vec<f32> = (0..5_000).map(|i| (i as f32 * 0.01).sin()).collect();
    let back = drain(Box::new(Whole::new(decoded(samples.clone())))).expect("a drain");
    assert_eq!(back.samples, samples);
    assert_eq!(back.rate, 8_000);
    assert_eq!(back.dropped, 3, "the report's count survives the trip");
    assert!(back.chained, "and so does the flag");
}

/// A decoder that produces nothing is a failed clip, not an empty one: every caller above this
/// treats zero frames as "this is not audio", and an empty clip that plays for zero seconds would be
/// a silence nothing reports.
#[test]
fn a_decoder_that_produces_nothing_is_an_error() {
    let error = drain(Box::new(Whole::new(decoded(Vec::new()))))
        .err()
        .expect("nothing is not a clip");
    assert!(error.contains("no audio samples"), "{error}");
}

#[test]
fn a_clip_this_host_reads_itself_is_opened_by_it_first() {
    let imelody = b"BEGIN:IMELODY\r\nVERSION:1.2\r\nBEAT:120\r\nMELODY:C5R1\r\nEND:IMELODY\r\n";
    assert!(
        crate::audio::imelody::looks_like(imelody),
        "the fixture has to be something this host claims"
    );
    let decoded =
        drain(open(AudioBackend::Rust, imelody, "").expect("iMelody opens")).expect("drains");
    assert!(decoded.rate > 0);
    assert!(!decoded.samples.is_empty(), "and it produces frames");
}

#[test]
fn bytes_that_are_not_audio_are_refused_by_the_probe() {
    let error = open(AudioBackend::Rust, &[0x42u8; 256], "")
        .err()
        .expect("noise is not a container");
    assert!(
        error.contains("Symphonia") || error.contains("format"),
        "{error}"
    );
}

fn riff_wave() -> Vec<u8> {
    let rate = 8_000u32;
    let frames = 800usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let value = (12_000.0
            * (2.0 * std::f32::consts::PI * 440.0 * frame as f32 / rate as f32).sin())
            as i16;
        samples.extend_from_slice(&value.to_le_bytes());
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36u32 + samples.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    out.extend_from_slice(&samples);
    out
}

#[cfg(feature = "vgmstream")]
#[test]
fn the_vgmstream_backend_decodes_a_riff_wave() {
    // The second name is the buffer source's case: the seam has bytes and no path, so vgmstream
    // must still accept the stream. RIFF's extension list includes the empty one for that.
    for name in ["fixture.wav", ""] {
        let decoded =
            drain(open(AudioBackend::Vgmstream, &riff_wave(), name).expect("vgmstream opens"))
                .expect("drains");
        assert_eq!(decoded.rate, 8_000);
        assert!(
            decoded.samples.len() >= 800,
            "{} frames",
            decoded.samples.len()
        );
        let peak = decoded
            .samples
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.01, "the vgmstream render is silent: peak={peak}");
    }
}

#[cfg(feature = "vgmstream")]
#[test]
fn a_named_vgmstream_sample_decodes() {
    let Ok(path) = std::env::var("QUOIN_VGMSTREAM_SAMPLE") else {
        eprintln!("skipped: QUOIN_VGMSTREAM_SAMPLE is not set");
        return;
    };
    let bytes = std::fs::read(&path).expect("read the sample named by QUOIN_VGMSTREAM_SAMPLE");
    let name = std::path::Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .expect("the sample path has a file name");
    let decoded = drain(open(AudioBackend::Vgmstream, &bytes, name).expect("vgmstream opens"))
        .expect("drains");
    assert!(decoded.rate > 0);
    let peak = decoded
        .samples
        .iter()
        .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    assert!(peak > 0.001, "the vgmstream render is silent: peak={peak}");
}

/// A one-frame QCP: vgmstream does not claim this container, so it is the fallback's probe.
fn qcp_frame() -> Vec<u8> {
    let mut format = vec![0u8; 0x96];
    format[20..29].copy_from_slice(b"Qcelp 13K");
    let data = [&[4u8][..], &[0u8; 34]].concat();
    let chunk = |id: &[u8; 4], payload: &[u8]| {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() & 1 != 0 {
            out.push(0);
        }
        out
    };
    let body = [
        &b"QLCM"[..],
        &chunk(b"fmt ", &format),
        &chunk(b"data", &data),
    ]
    .concat();
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// A stream vgmstream does not take must still decode through the default flow; comparing against
/// the Rust backend's own answer is what proves the fallback ran instead of a coincidental success.
#[test]
fn vgmstream_falls_back_to_the_default_flow() {
    let qcp = qcp_frame();
    let fallback = drain(open(AudioBackend::Vgmstream, &qcp, "tone.qcp").expect("fallback opens"))
        .expect("fallback drains");
    let rust =
        drain(open(AudioBackend::Rust, &qcp, "tone.qcp").expect("QCP opens")).expect("QCP drains");
    assert_eq!(fallback.rate, rust.rate);
    assert_eq!(fallback.samples, rust.samples);
    assert!(!fallback.samples.is_empty());
}

#[test]
fn a_vgmstream_refusal_does_not_hide_the_default_error() {
    let error = open(AudioBackend::Vgmstream, &[0x42u8; 256], "")
        .err()
        .expect("noise is not a container");
    assert!(
        error.contains("Symphonia") || error.contains("format"),
        "{error}"
    );
}
