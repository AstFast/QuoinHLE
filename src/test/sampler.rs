// The sampler's rules, measured: a pitch, an octave, a level, a window, a loop. The same six shapes
// the DLS conversion is held to, because they are the only things about audio that can be checked
// without a recording of the device that made it.

use super::*;
use crate::audio::bank::{Bank, Envelope, Instrument, Wave, Zone};

/// One cycle of a sine at 440 Hz: 20 frames at 8.8 kHz, plus the guard frame a loop needs.
fn wave() -> Wave {
    Wave {
        data: (0..=20)
            .map(|i| {
                let phase = std::f64::consts::TAU * (i % 20) as f64 / 20.0;
                (phase.sin() * 12_000.0) as i16
            })
            .collect(),
        rate: 8_800,
    }
}

fn bank(attenuation: i32, key_low: u8, key_high: u8, cycle: usize) -> Arc<Bank> {
    Arc::new(Bank {
        waves: vec![wave()],
        instruments: vec![Instrument {
            name: "sine".to_string(),
            bank: 0,
            patch: 0,
            zones: vec![Zone {
                key_low,
                key_high,
                vel_low: 0,
                vel_high: 127,
                unity_note: 69,
                fine_tune: 0,
                attenuation,
                wave: 0,
                loop_start: 0,
                loop_length: cycle,
                envelope: Default::default(),
            }],
        }],
    })
}

/// The same sine, with an envelope on its one zone.
fn shaped(envelope: Envelope) -> Arc<Bank> {
    Arc::new(Bank {
        waves: vec![wave()],
        instruments: vec![Instrument {
            name: "sine".to_string(),
            bank: 0,
            patch: 0,
            zones: vec![Zone {
                key_low: 0,
                key_high: 127,
                vel_low: 0,
                vel_high: 127,
                unity_note: 69,
                fine_tune: 0,
                attenuation: 0,
                wave: 0,
                loop_start: 0,
                loop_length: 20,
                envelope,
            }],
        }],
    })
}

/// Peak absolute value in a window, which is the envelope's level where the wave is a constant sine.
fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()))
}

fn render(bank: Arc<Bank>, key: u8, frames: usize) -> Vec<f32> {
    let mut sampler = Sampler::new(bank, 44_100).expect("a sampler");
    sampler.note_on(0, 0, key, 127);
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    sampler.render(&mut left, &mut right);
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
fn a_note_at_the_unity_note_plays_the_waves_own_pitch() {
    let rendered = render(bank(0, 0, 127, 20), 69, 22_050);
    assert!(energy(&rendered) > 0.0, "the note has to sound");
    let pitch = pitch_of(&rendered[1_000..rendered.len() - 1_000]);
    assert!(
        (pitch / 440.0 - 1.0).abs() < 0.05,
        "one 440 Hz cycle per twenty frames: {pitch} Hz"
    );
}

#[test]
fn twelve_semitones_up_is_twice_the_pitch() {
    let low = pitch_of(&render(bank(0, 0, 127, 20), 69, 22_050)[1_000..20_000]);
    let high = pitch_of(&render(bank(0, 0, 127, 20), 81, 22_050)[1_000..20_000]);
    assert!(
        (high / low - 2.0).abs() < 0.05,
        "69 -> 81 is an octave: {low} -> {high}"
    );
}

#[test]
fn a_key_outside_the_zone_starts_nothing() {
    let bank = bank(0, 60, 72, 20);
    let mut sampler = Sampler::new(Arc::clone(&bank), 44_100).expect("a sampler");
    sampler.note_on(0, 0, 40, 127);
    assert_eq!(sampler.sounding().count(), 0, "no voice for a key outside");
    let mut left = vec![0.0f32; 512];
    let mut right = vec![0.0f32; 512];
    sampler.render(&mut left, &mut right);
    assert_eq!(energy(&left), 0.0, "and the block is silent");
}

#[test]
fn the_zones_attenuation_is_the_level_that_comes_out() {
    let loud = energy(&render(bank(0, 0, 127, 20), 69, 22_050));
    // 600 units of 0.01 dB is 6 dB, which is a quarter of the power.
    let quiet = energy(&render(bank(600, 0, 127, 20), 69, 22_050));
    assert!(loud > 0.0 && quiet > 0.0, "both have to sound");
    let ratio = quiet / loud;
    assert!(
        (ratio / 0.25 - 1.0).abs() < 0.1,
        "6 dB down is a quarter of the power: {ratio}"
    );
}

#[test]
fn a_looped_wave_is_still_sounding_long_after_its_own_length() {
    // The wave is 2.3 ms long. One second of playback is 430 times that, so anything left at the
    // end can only be the loop.
    let looped = render(bank(0, 0, 127, 20), 69, 44_100);
    let tail = &looped[looped.len() - 4_410..];
    assert!(energy(tail) > 0.0, "the loop has to still be running");

    let one_shot = render(bank(0, 0, 127, 0), 69, 44_100);
    let stopped = &one_shot[one_shot.len() - 4_410..];
    assert!(
        energy(stopped) < 1e-3,
        "and a one-shot of the same wave is over: {}",
        energy(stopped)
    );
}

#[test]
fn a_released_note_ramps_down_and_leaves_the_pool() {
    let mut sampler = Sampler::new(bank(0, 0, 127, 20), 44_100).expect("a sampler");
    sampler.note_on(0, 0, 69, 127);
    let mut left = vec![0.0f32; 4_410];
    let mut right = vec![0.0f32; 4_410];
    sampler.render(&mut left, &mut right);
    assert_eq!(sampler.sounding().count(), 1, "it is playing");
    sampler.note_off(0, 69);
    // Long enough for the five-millisecond ramp plus a block.
    for _ in 0..4 {
        sampler.render(&mut left, &mut right);
    }
    assert_eq!(sampler.sounding().count(), 0, "and then it is gone");
}

#[test]
fn an_attack_is_a_ramp_of_the_length_the_zone_asks_for() {
    let envelope = Envelope {
        attack: 0.1, // 100 ms
        ..Default::default()
    };
    let rendered = render(shaped(envelope), 69, 22_050);
    let quarter_way = peak(&rendered[1_000..1_200]); // ~25 ms in
    let past_it = peak(&rendered[6_000..6_200]); // ~136 ms in
    assert!(
        quarter_way < past_it * 0.5,
        "a quarter into a 100 ms attack is well below full level: {quarter_way} vs {past_it}"
    );
    assert!(
        (quarter_way / past_it - 0.27).abs() < 0.15,
        "and it is roughly a quarter, not merely quieter: {}",
        quarter_way / past_it
    );
}

#[test]
fn a_decay_falls_to_the_sustain_and_stays_there() {
    let envelope = Envelope {
        attack: 0.002,
        decay: 0.05,
        sustain: 0.25,
        ..Default::default()
    };
    let rendered = render(shaped(envelope), 69, 44_100);
    let full = peak(&rendered[100..300]); // just after the attack
    let sustained = peak(&rendered[20_000..20_200]); // well past the decay
    assert!(
        (sustained / full - 0.25).abs() < 0.1,
        "the sustain is the level the bank asked for: {}",
        sustained / full
    );
}

#[test]
fn a_release_falls_to_silence_over_its_own_time() {
    let envelope = Envelope {
        attack: 0.002,
        release: 0.1, // 100 ms
        ..Default::default()
    };
    let mut sampler = Sampler::new(shaped(envelope), 44_100).expect("a sampler");
    sampler.note_on(0, 0, 69, 127);
    let mut left = vec![0.0f32; 4_410];
    let mut right = vec![0.0f32; 4_410];
    sampler.render(&mut left, &mut right);
    assert!(sampler.is_sounding(69), "the note is playing");

    sampler.note_off(0, 69);
    // 20 ms into a 100 ms release: still audible.
    sampler.render(&mut left, &mut right);
    assert!(
        peak(&left[..900]) > 0.001,
        "the release is still sounding: {}",
        peak(&left[..900])
    );
    // Two more blocks carry it past the end of the release.
    sampler.render(&mut left, &mut right);
    sampler.render(&mut left, &mut right);
    assert!(!sampler.is_sounding(69), "and then it is gone");
}

/// Two programs with different waves, so a program change is audible rather than merely stored:
/// program 0 is the 440 Hz cycle, program 1 is a cycle twice as long, which is an octave down.
fn two_programs() -> Arc<Bank> {
    let mut second = wave();
    second.data = (0..=40)
        .map(|i| {
            let phase = std::f64::consts::TAU * (i % 40) as f64 / 40.0;
            (phase.sin() * 12_000.0) as i16
        })
        .collect();
    Arc::new(Bank {
        waves: vec![wave(), second],
        instruments: vec![
            Instrument {
                name: "high".to_string(),
                bank: 0,
                patch: 0,
                zones: vec![zone_for_wave(0, 20)],
            },
            Instrument {
                name: "low".to_string(),
                bank: 0,
                patch: 1,
                zones: vec![zone_for_wave(1, 40)],
            },
        ],
    })
}

fn zone_for_wave(wave: usize, cycle: usize) -> Zone {
    Zone {
        key_low: 0,
        key_high: 127,
        vel_low: 0,
        vel_high: 127,
        unity_note: 69,
        fine_tune: 0,
        attenuation: 0,
        wave,
        loop_start: 0,
        loop_length: cycle,
        envelope: Default::default(),
    }
}

#[test]
fn a_program_change_selects_the_instrument_the_channel_plays() {
    let mut sampler = Sampler::new(two_programs(), 44_100).expect("a sampler");
    let mut left = vec![0.0f32; 8_192];
    let mut right = vec![0.0f32; 8_192];
    sampler.message(0, 0xC0, 1, 0); // program 1
    sampler.note_on_channel(0, 69, 100);
    sampler.render(&mut left, &mut right);
    let low = pitch_of(&left[1_000..8_000]);

    let mut sampler = Sampler::new(two_programs(), 44_100).expect("a sampler");
    sampler.note_on_channel(0, 69, 100); // program 0
    left.fill(0.0);
    right.fill(0.0);
    sampler.render(&mut left, &mut right);
    let high = pitch_of(&left[1_000..8_000]);
    assert!(
        (high / low - 2.0).abs() < 0.1,
        "the two programs differ by an octave: {high} vs {low}"
    );
}

#[test]
fn channel_volume_scales_what_the_channel_is_sounding() {
    let mut sampler = Sampler::new(shaped(Envelope::default()), 44_100).expect("a sampler");
    sampler.note_on_channel(0, 69, 127);
    let mut loud = vec![0.0f32; 8_192];
    let mut right = vec![0.0f32; 8_192];
    sampler.render(&mut loud, &mut right);

    let mut sampler = Sampler::new(shaped(Envelope::default()), 44_100).expect("a sampler");
    sampler.message(0, 0xB0, 7, 64); // CC7 to about half
    sampler.note_on_channel(0, 69, 127);
    let mut quiet = vec![0.0f32; 8_192];
    sampler.render(&mut quiet, &mut right);

    let ratio = peak(&quiet) / peak(&loud);
    assert!(
        (ratio - 64.0 / 127.0).abs() < 0.05,
        "CC7 64 is 64/127 of full: {ratio}"
    );
}

#[test]
fn the_sustain_pedal_holds_a_note_until_it_is_lifted() {
    let mut sampler = Sampler::new(shaped(Envelope::default()), 44_100).expect("a sampler");
    sampler.message(0, 0xB0, 64, 127); // pedal down
    sampler.note_on_channel(0, 69, 127);
    let mut left = vec![0.0f32; 4_410];
    let mut right = vec![0.0f32; 4_410];
    sampler.render(&mut left, &mut right);

    sampler.message(0, 0x80, 69, 0); // note off, pedal still down
    assert!(sampler.is_sounding(69), "the pedal is holding it");
    sampler.render(&mut left, &mut right);
    assert!(sampler.is_sounding(69), "and it is still held a block later");

    sampler.message(0, 0xB0, 64, 0); // pedal up
    for _ in 0..4 {
        sampler.render(&mut left, &mut right);
    }
    assert!(!sampler.is_sounding(69), "lifting the pedal releases it");
}

#[test]
fn all_notes_off_ends_everything_and_a_bend_moves_the_pitch() {
    let mut sampler = Sampler::new(shaped(Envelope::default()), 44_100).expect("a sampler");
    sampler.note_on_channel(0, 69, 127);
    sampler.message(0, 0xB0, 123, 0); // all notes off
    let mut left = vec![0.0f32; 4_410];
    let mut right = vec![0.0f32; 4_410];
    for _ in 0..4 {
        sampler.render(&mut left, &mut right);
    }
    assert!(!sampler.is_sounding(69), "all notes off released it");

    // A bend of the full two semitones is a factor of 2^(2/12).
    let mut sampler = Sampler::new(shaped(Envelope::default()), 44_100).expect("a sampler");
    sampler.note_on_channel(0, 69, 127);
    sampler.render(&mut left, &mut right);
    let unbent = pitch_of(&left[1_000..4_000]);
    sampler.message(0, 0xE0, 0x7F, 0x7F); // bend fully up
    left.fill(0.0);
    right.fill(0.0);
    sampler.render(&mut left, &mut right);
    let bent = pitch_of(&left[1_000..4_000]);
    let expected = 2f64.powf(2.0 / 12.0);
    assert!(
        (bent / unbent / expected - 1.0).abs() < 0.05,
        "a full bend is two semitones: {} vs {expected}",
        bent / unbent
    );
}
