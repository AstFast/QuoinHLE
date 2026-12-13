// A DLS bank has no sample in the corpus, so these tests build one and then measure what comes out
// of the synthesizer: a pitch, a ratio, a level, a silence. "It made a sound" would pass a
// conversion that wrote the right chunks and the wrong numbers.
//
// The fixture is deliberately the smallest bank the format allows — one instrument, one region, one
// wave — because everything the conversion does wrong (root key, loop, attenuation, key range) shows
// up there first.

use super::*;
use crate::audio::soundbank::{chunk, list};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use std::io::Cursor;
use std::sync::Arc;

/// What the one region of the fixture says.
pub(crate) struct Fixture {
    /// One cycle of a sine, `rate / hz` samples long, so a loop over it has no step at the seam.
    samples: Vec<i16>,
    rate: u32,
    unity_note: u8,
    fine_tune: i16,
    /// DLS units: 0.01 dB.
    attenuation: u32,
    key_low: u16,
    key_high: u16,
    /// 0 for a one-shot sample.
    loop_length: u32,
}

impl Default for Fixture {
    fn default() -> Self {
        Fixture {
            // 8800 / 20 = 440 Hz: a whole cycle, plus one sample that repeats its start.
            //
            // The extra sample is not padding. A SoundFont loop's end index must be a real sample
            // *and* the engine wraps at `position >= end_loop`, so the last sample of a loop is one
            // the loop never plays; a wave whose data stops at the loop's end cannot be looped over
            // its whole length, and the sanity check rejects `end_loop >= wave.len()`.
            samples: (0..=20)
                .map(|i| {
                    let phase = std::f64::consts::TAU * f64::from(i) / 20.0;
                    (phase.sin() * 12_000.0) as i16
                })
                .collect(),
            rate: 8_800,
            unity_note: 69, // A4
            fine_tune: 0,
            attenuation: 0,
            key_low: 0,
            key_high: 127,
            loop_length: 20,
        }
    }
}

fn wave_chunk(fixture: &Fixture) -> Vec<u8> {
    let mut format = Vec::new();
    format.extend_from_slice(&1u16.to_le_bytes()); // PCM
    format.extend_from_slice(&1u16.to_le_bytes()); // mono
    format.extend_from_slice(&fixture.rate.to_le_bytes());
    format.extend_from_slice(&(fixture.rate * 2).to_le_bytes()); // average bytes/second
    format.extend_from_slice(&2u16.to_le_bytes()); // block align
    format.extend_from_slice(&16u16.to_le_bytes()); // bits

    let data: Vec<u8> = fixture
        .samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();

    let mut body = Vec::new();
    body.extend_from_slice(b"wave"); // the chunk's own id, inside its parent's length
    let mut inner = Vec::new();
    chunk(&mut inner, b"fmt ", &format);
    chunk(&mut inner, b"data", &data);
    body.extend_from_slice(&(inner.len() as u32).to_le_bytes());
    body.extend_from_slice(&inner);
    body
}

/// A whole bank: one instrument, one region, one wave.
pub(crate) fn build(fixture: &Fixture) -> Vec<u8> {
    let wave = wave_chunk(fixture);
    let wvpl = list(b"wvpl", &wave);

    let assemble = |offset: u32| -> Vec<u8> {
        let mut ptbl = Vec::new();
        ptbl.extend_from_slice(&1u32.to_le_bytes());
        ptbl.extend_from_slice(&offset.to_le_bytes());

        let mut insh = Vec::new();
        insh.extend_from_slice(&1u32.to_le_bytes()); // one region
        insh.extend_from_slice(&0u32.to_le_bytes()); // melodic bank
        insh.extend_from_slice(&0u32.to_le_bytes()); // program 0
        insh.extend_from_slice(b"dls-test\0");

        let mut rgnh = Vec::new();
        rgnh.extend_from_slice(&fixture.key_low.to_le_bytes());
        rgnh.extend_from_slice(&fixture.key_high.to_le_bytes());
        rgnh.extend_from_slice(&0u16.to_le_bytes()); // velocity low
        rgnh.extend_from_slice(&127u16.to_le_bytes()); // velocity high
        rgnh.extend_from_slice(&0u16.to_le_bytes()); // options
        rgnh.extend_from_slice(&0u16.to_le_bytes()); // key group

        let mut wlnk = Vec::new();
        wlnk.extend_from_slice(&0u16.to_le_bytes()); // options
        wlnk.extend_from_slice(&0u16.to_le_bytes()); // phase group
        wlnk.extend_from_slice(&0u32.to_le_bytes()); // channel
        wlnk.extend_from_slice(&0u32.to_le_bytes()); // pool index

        let mut wsmp = Vec::new();
        let loops = u32::from(fixture.loop_length > 0);
        let size = 20 + loops as u32 * 16;
        wsmp.extend_from_slice(&size.to_le_bytes()); // cbSize
        wsmp.extend_from_slice(&u16::from(fixture.unity_note).to_le_bytes());
        wsmp.extend_from_slice(&(fixture.fine_tune as u16).to_le_bytes());
        wsmp.extend_from_slice(&fixture.attenuation.to_le_bytes());
        wsmp.extend_from_slice(&0u32.to_le_bytes()); // options
        wsmp.extend_from_slice(&loops.to_le_bytes());
        if loops > 0 {
            wsmp.extend_from_slice(&16u32.to_le_bytes()); // loop structure size
            wsmp.extend_from_slice(&0u32.to_le_bytes()); // forward loop
            wsmp.extend_from_slice(&0u32.to_le_bytes()); // start at the wave's first sample
            wsmp.extend_from_slice(&fixture.loop_length.to_le_bytes());
        }

        let mut region = Vec::new();
        chunk(&mut region, b"rgnh", &rgnh);
        chunk(&mut region, b"wlnk", &wlnk);
        chunk(&mut region, b"wsmp", &wsmp);

        let mut instrument = Vec::new();
        chunk(&mut instrument, b"insh", &insh);
        instrument.extend_from_slice(&list(b"lrgn", &list(b"rgn ", &region)));

        let mut body = Vec::new();
        body.extend_from_slice(b"DLS ");
        chunk(&mut body, b"colh", &1u32.to_le_bytes());
        chunk(&mut body, b"ptbl", &ptbl);
        body.extend_from_slice(&list(b"lins", &list(b"ins ", &instrument)));
        body.extend_from_slice(&wvpl);

        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    };

    // The pool table holds an absolute file offset, which is why this is assembled twice: the first
    // pass measures where the wave chunk lands, the second writes the number. The size cannot
    // change between them — one entry, one offset — so the measurement stays true.
    let first = assemble(0);
    let offset = (first.len() - wvpl.len() + 12) as u32;
    assemble(offset)
}

/// Play one note for `secs` and return the mono mix.
fn render(bank: &[u8], key: i32, secs: f64) -> Vec<f32> {
    let image = to_soundfont(bank).expect("the bank converts");
    let font = Arc::new(SoundFont::new(&mut Cursor::new(image)).expect("the image parses"));
    let mut synth = Synthesizer::new(&font, &SynthesizerSettings::new(44_100))
        .expect("a synthesizer over the converted bank");
    synth.note_on(0, key, 100);
    let frames = (44_100.0 * secs) as usize;
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    synth.render(&mut left, &mut right);
    left
}

fn pitch_of(samples: &[f32]) -> f64 {
    let crossings = samples
        .windows(2)
        .filter(|pair| (pair[0] >= 0.0) != (pair[1] >= 0.0))
        .count();
    crossings as f64 * 44_100.0 / (2.0 * samples.len() as f64)
}

fn energy(samples: &[f32]) -> f64 {
    samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum()
}

#[test]
fn a_converted_bank_is_a_sound_font_the_engine_accepts() {
    let bank = build(&Fixture::default());
    let image = to_soundfont(&bank).expect("the bank converts");
    let font = SoundFont::new(&mut Cursor::new(&image));
    assert!(font.is_ok(), "the image has to be one rustysynth reads");
}

#[test]
fn a_note_at_the_root_key_plays_the_waves_own_pitch() {
    let rendered = render(&build(&Fixture::default()), 69, 0.5);
    assert!(energy(&rendered) > 0.0, "the note has to make a sound");
    let pitch = pitch_of(&rendered[4_000..rendered.len() - 4_000]);
    assert!(
        (pitch / 440.0 - 1.0).abs() < 0.05,
        "the wave is one 440 Hz cycle and the root key says so: {pitch} Hz"
    );
}

#[test]
fn an_octave_above_the_root_key_is_twice_the_pitch() {
    let low = pitch_of(&render(&build(&Fixture::default()), 69, 0.5)[4_000..18_000]);
    let high = pitch_of(&render(&build(&Fixture::default()), 81, 0.5)[4_000..18_000]);
    assert!(
        (high / low - 2.0).abs() < 0.05,
        "root 69 -> 81 is twelve semitones: {low} -> {high}"
    );
}

#[test]
fn the_regions_attenuation_is_the_level_that_comes_out() {
    let loud = energy(&render(&build(&Fixture::default()), 69, 0.5));
    let mut quiet_fixture = Fixture::default();
    quiet_fixture.attenuation = 600; // DLS units of 0.01 dB: 6 dB
    let quiet = energy(&render(&build(&quiet_fixture), 69, 0.5));
    assert!(loud > 0.0 && quiet > 0.0, "both have to sound at all");
    // 6 dB is a factor of four in power, and the ratio has to be near that rather than merely less
    // than one: a unit mix-up (0.01 against 0.1 dB) would land on 0.6 dB, a factor of nearly one.
    let ratio = quiet / loud;
    assert!(
        (ratio / 0.25 - 1.0).abs() < 0.25,
        "6 dB down is a quarter of the power: {ratio}"
    );
}

#[test]
fn a_note_outside_the_regions_key_range_is_silence() {
    let mut fixture = Fixture::default();
    fixture.key_low = 60;
    fixture.key_high = 72;
    let inside = render(&build(&fixture), 69, 0.3);
    let outside = render(&build(&fixture), 40, 0.3);
    assert!(energy(&inside) > 0.0, "the window has to contain something");
    assert_eq!(energy(&outside), 0.0, "and nothing outside it");
}

#[test]
fn a_looped_wave_sounds_long_after_its_own_length() {
    // The wave is 20 samples at 8.8 kHz: 2.3 ms. A second of playback is 430 times its length, so
    // anything audible at the end can only come from the loop.
    let looped = render(&build(&Fixture::default()), 69, 1.0);
    let tail = &looped[looped.len() - 4_410..];
    assert!(energy(tail) > 0.0, "the loop has to still be running");

    let mut one_shot = Fixture::default();
    one_shot.loop_length = 0;
    let stopped = render(&build(&one_shot), 69, 1.0);
    let stopped_tail = &stopped[stopped.len() - 4_410..];
    assert!(
        energy(stopped_tail) < 1e-3,
        "and without a loop the same wave is over, bar the release envelope: {}",
        energy(stopped_tail)
    );
}

#[test]
fn a_bank_this_host_cannot_map_says_which_field() {
    let mut bytes = build(&Fixture::default());
    // The bank number sits at a fixed place in this fixture's insh; rewriting it to something this
    // host does not map has to be refused by value, not silently played as a melodic bank.
    let at = bytes
        .windows(4)
        .position(|window| window == b"insh")
        .expect("the fixture has an insh")
        + 8; // past "insh" and the chunk's own length
    bytes[at + 4..at + 8].copy_from_slice(&0x1234u32.to_le_bytes());
    let error = to_soundfont(&bytes).err().unwrap_or_default();
    assert!(error.contains("0x1234"), "{error}");
}
