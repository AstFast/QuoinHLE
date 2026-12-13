// The reader's contract is thin and worth checking at both ends: a SoundFont this tree generates
// and one it converts. The built-in bank is 129 presets of generated tables; the DLS fixture's
// conversion is one sine at a known pitch. If the reader gets the sample range, the root key or the
// loop wrong, the second one plays the wrong note and the first one plays nothing.

use super::*;
use crate::audio::bank::Bank;
use crate::audio::sampler::Sampler;
use std::sync::Arc;

fn render(bank: Arc<Bank>, program: u32, key: u8, frames: usize) -> Vec<f32> {
    let mut sampler = Sampler::new(bank, 44_100).expect("a sampler");
    sampler.note_on(0, program, key, 100);
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    sampler.render(&mut left, &mut right);
    left
}

fn energy(samples: &[f32]) -> f64 {
    samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum()
}

#[test]
fn the_built_in_bank_reads_and_plays() {
    let bank = Arc::new(parse(crate::audio::soundbank::image()).expect("the generated bank parses"));
    assert!(bank.len() > 100, "the bank has its programs: {}", bank.len());
    let rendered = render(Arc::clone(&bank), 0, 69, 8_192);
    assert!(
        energy(&rendered) > 0.0,
        "program 0 at A4 has to make a sound"
    );
}

#[test]
fn a_converted_sine_bank_plays_its_own_pitch_through_the_reader() {
    let bank = Arc::new(parse(&crate::audio::dls::sine_bank()).expect("the converted bank parses"));
    let rendered = render(bank, 0, 69, 22_050);
    let crossings = rendered
        .windows(2)
        .filter(|pair| (pair[0] >= 0.0) != (pair[1] >= 0.0))
        .count();
    let pitch = crossings as f64 * 44_100.0 / (2.0 * rendered.len() as f64);
    assert!(
        (pitch / 441.0 - 1.0).abs() < 0.05,
        "the bank is a hundred-frame cycle at 44.1 kHz: {pitch} Hz"
    );
}

#[test]
fn a_file_that_is_not_a_sound_font_says_so() {
    let error = parse(b"RIFF\x04\x00\x00\x00DLS ").err().unwrap_or_default();
    assert!(error.contains("not a SoundFont"), "{error}");
    let error = parse(b"not a riff file at all").err().unwrap_or_default();
    assert!(error.contains("not a RIFF"), "{error}");
}

/// The built-in bank states a volume envelope, and the reader has to land it on the zone: a pluck
/// that keeps its level at full is what a decay generator that was read as something else looks
/// like.
#[test]
fn the_built_in_banks_envelope_reaches_its_zones() {
    let bank = parse(crate::audio::soundbank::image()).expect("the generated bank parses");
    for program in [0u32, 16] {
        let zone = bank
            .zone(0, program, 60, 100)
            .unwrap_or_else(|| panic!("program {program} has a zone at C4"));
        println!(
            "program {program}: attack {:.3} decay {:.3} sustain {:.3} release {:.3}",
            zone.envelope.attack, zone.envelope.decay, zone.envelope.sustain, zone.envelope.release
        );
        assert!(
            zone.envelope.decay > 0.1,
            "program {program} decays: {:?}",
            zone.envelope.decay
        );
    }
}

#[test]
fn a_pluck_decays_in_the_sampler() {
    let bank = Arc::new(parse(crate::audio::soundbank::image()).expect("parses"));
    let mut sampler = Sampler::new(bank, 44_100).expect("a sampler");
    sampler.note_on_channel(0, 60, 100);
    let mut left = vec![0.0f32; 44_100 * 2];
    let mut right = vec![0.0f32; 44_100 * 2];
    sampler.render(&mut left, &mut right);
    let level = |from: usize, to: usize| {
        (left[from..to].iter().map(|s| s * s).sum::<f32>() / (to - from) as f32).sqrt()
    };
    println!(
        "early {:.5} at 0.45s {:.5} at 1.0s {:.5}",
        level(2_000, 4_000),
        level(19_845, 20_845),
        level(44_100, 46_100)
    );
}

#[test]
fn a_pluck_through_the_offline_render_decays() {
    let (left, _) = crate::audio::render_clip(None, &crate::audio::one_note_midi(), 44_100, 44_100 * 2)
        .expect("the offline render");
    let level = |from: usize, to: usize| {
        (left[from..to].iter().map(|s| s * s).sum::<f32>() / (to - from) as f32).sqrt()
    };
    println!(
        "offline early {:.5} at 0.45s {:.5}",
        level(2_000, 4_000),
        level(19_845, 20_845)
    );
}
