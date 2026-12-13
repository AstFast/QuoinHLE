//! Tests for the SMAF decoder. The format parser is the MIT `smaf` crate and the synthesis is the
//! in-tree Rust port; these pin the host's side of the seam: what counts as SMAF, what a refusal
//! says, and — when a real file is named through the environment — that bytes become non-silent
//! PCM with a duration.

use super::*;
use crate::audio::smaf::sequencer::{Kind, Score};

fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = tag.to_vec();
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    out
}

/// A one-track format 3 (MA-7) file: 32 channel status bytes, then a sequence that uses both
/// channel banks. The event bytes are the reason the upstream parser could not read this format.
#[test]
fn a_format_three_track_addresses_both_channel_banks() {
    let mut track = vec![3u8, 0, 0x01, 0x01];
    let mut status = [0u8; 32];
    status[0] = 1;
    status[16] = 1;
    track.extend_from_slice(&status);

    let sequence = vec![
        0x00, 0x00, 0x3c, 0x05, // note, channel 0, running velocity
        0x0a, 0x90, 0x40, 0x64, 0x05, // note, channel 16, velocity 100
        0x00, 0xb5, 0x07, 0x50, // volume, channel 21
        0x00, 0xb5, 0x0f, 0x0c, // pitch bend range, channel 21
        0x00, 0xe3, 0x00, 0x40, // pitch bend, channel 19, centre
        0x00, 0xc2, 0x0c, // program change, channel 2
        0x00, 0xff, 0x2f, 0x00, // end of track
    ];
    track.extend_from_slice(&chunk(b"Mtsq", &sequence));
    let body = chunk(b"MTR7", &track);
    let mut file = b"MMMD".to_vec();
    file.extend_from_slice(&((body.len() + 2) as u32).to_be_bytes());
    file.extend_from_slice(&body);
    file.extend_from_slice(&[0, 0]);

    let score = Score::parse(&file).expect("the format 3 track parses");
    assert!(
        score
            .events
            .iter()
            .any(|e| e.kind == Kind::NoteOn && e.channel == 0 && e.a == 60),
        "the running-velocity note on channel 0 is missing"
    );
    assert!(
        score
            .events
            .iter()
            .any(|e| e.kind == Kind::NoteOn && e.channel == 16 && e.a == 64 && e.b == 100),
        "the note on channel 16 kept the wrong bank or velocity"
    );
    assert!(
        score
            .events
            .iter()
            .any(|e| e.kind == Kind::NoteOn && e.channel == 0 && e.b == 64),
        "the running velocity should start at 64"
    );
    assert!(score
        .events
        .iter()
        .any(|e| e.kind == Kind::Volume && e.channel == 21 && e.a == 80));
    assert!(score
        .events
        .iter()
        .any(|e| e.kind == Kind::PitchBendRange && e.channel == 21 && e.a == 12));
    assert!(score
        .events
        .iter()
        .any(|e| e.kind == Kind::PitchBend && e.channel == 19 && e.a == 0));
    assert!(score
        .events
        .iter()
        .any(|e| e.kind == Kind::Program && e.channel == 18 && e.a == 12));
    assert_eq!(score.length_ms, 1_030);
}

#[test]
fn a_named_format_three_sample_decodes_to_non_silent_pcm() {
    let Ok(path) = std::env::var("QUOIN_SMAF_FORMAT3_SAMPLE") else {
        eprintln!("skipped: QUOIN_SMAF_FORMAT3_SAMPLE is not set");
        return;
    };
    let raw = std::fs::read(&path).expect("read the sample named by QUOIN_SMAF_FORMAT3_SAMPLE");
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut inflated = Vec::new();
        std::io::Read::read_to_end(
            &mut flate2::read::GzDecoder::new(raw.as_slice()),
            &mut inflated,
        )
        .expect("inflate the gzip-wrapped sample");
        inflated
    } else {
        raw
    };
    let length = match duration_ms(&bytes) {
        Some(length) => length,
        None => {
            let error = Score::parse(&bytes).err().unwrap_or_default();
            panic!("the format 3 sample has no playable track: {error}");
        }
    };
    assert!(length > 20_000, "expected a full track, got {length} ms");
    let (rate, samples) = decode(&bytes).expect("the format 3 sample decodes");
    assert_eq!(rate, SAMPLE_RATE);
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    assert!(rms > 0.001, "the render is silent: rms={rms}");
}

#[test]
fn the_magic_needs_a_plausible_declared_size() {
    let mut good = b"MMMD".to_vec();
    good.extend_from_slice(&16u32.to_be_bytes());
    good.extend_from_slice(&[0u8; 16]);
    assert!(looks_like(&good));

    assert!(!looks_like(b"MMMD"), "an 8-byte header is not a file");
    assert!(!looks_like(b"not a smaf file"));

    let mut bad = b"MMMD".to_vec();
    bad.extend_from_slice(&9999u32.to_be_bytes());
    bad.extend_from_slice(&[0u8; 16]);
    assert!(
        !looks_like(&bad),
        "a declared size past the buffer is not a file"
    );
}

#[test]
fn garbage_is_refused_by_name() {
    let error = decode(b"definitely not a ringtone").unwrap_err();
    assert!(
        error.contains("not a SMAF") || error.contains("not built"),
        "unexpected refusal: {error}"
    );
    assert_eq!(duration_ms(b"definitely not a ringtone"), None);
}

#[test]
fn a_named_sample_decodes_to_non_silent_pcm() {
    let Ok(path) = std::env::var("QUOIN_SMAF_SAMPLE") else {
        eprintln!("skipped: QUOIN_SMAF_SAMPLE is not set");
        return;
    };
    let bytes = std::fs::read(&path).expect("read the sample named by QUOIN_SMAF_SAMPLE");
    let length = duration_ms(&bytes).expect("the sample has a playable track");
    let (rate, samples) = decode(&bytes).expect("the sample decodes");
    assert_eq!(rate, SAMPLE_RATE);
    assert!(
        samples.len() > rate as usize,
        "one second of audio at least, got {} frames",
        samples.len()
    );
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    assert!(rms > 0.001, "the render is silent: rms={rms}");

    let rendered_ms = (samples.len() as u64 * 1000 / u64::from(rate)) as u32;
    assert!(
        rendered_ms.abs_diff(length) <= 10,
        "duration said {length} ms, rendering produced {rendered_ms} ms"
    );
}
