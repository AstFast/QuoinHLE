// The bank type is the seam three readers and one player meet at, so what it must get right is the
// question a note asks: which region answers this key at this velocity on this program.

use super::*;

fn zone(key_low: u8, key_high: u8, vel_low: u8, vel_high: u8) -> Zone {
    Zone {
        key_low,
        key_high,
        vel_low,
        vel_high,
        unity_note: 60,
        fine_tune: 0,
        attenuation: 0,
        wave: 0,
        loop_start: 0,
        loop_length: 0,
        envelope: Default::default(),
    }
}

fn bank(instrument_bank: u32, patch: u32, zones: Vec<Zone>) -> Bank {
    Bank {
        waves: vec![Wave {
            data: vec![0; 8],
            rate: 8_000,
        }],
        instruments: vec![Instrument {
            name: "test".to_string(),
            bank: instrument_bank,
            patch,
            zones,
        }],
    }
}

#[test]
fn a_key_inside_the_window_on_the_right_program_answers() {
    let bank = bank(0, 5, vec![zone(60, 72, 0, 127)]);
    assert!(bank.zone(0, 5, 69, 100).is_some(), "inside the window");
    assert!(bank.zone(0, 5, 60, 100).is_some(), "the low edge is inside");
    assert!(bank.zone(0, 5, 72, 100).is_some(), "the high edge is inside");
}

#[test]
fn everything_outside_the_window_is_a_different_question() {
    let bank = bank(0, 5, vec![zone(60, 72, 0, 127)]);
    assert!(bank.zone(0, 5, 59, 100).is_none(), "one key below");
    assert!(bank.zone(0, 5, 73, 100).is_none(), "one key above");
    assert!(bank.zone(0, 4, 69, 100).is_none(), "a program the bank has not");
}

#[test]
fn velocity_is_a_window_not_a_scale() {
    // A quiet-only region: a hard note has to miss it, which is what a two-layer instrument means.
    let bank = bank(0, 0, vec![zone(0, 127, 0, 63)]);
    assert!(bank.zone(0, 0, 60, 40).is_some());
    assert!(bank.zone(0, 0, 60, 64).is_none());
}

#[test]
fn the_first_window_that_answers_wins() {
    // Two overlapping regions: the sampler plays one of them, and it has to be a stable choice
    // rather than whichever the allocator happened to put first.
    let bank = bank(0, 0, vec![zone(0, 200, 0, 127), zone(0, 127, 0, 127)]);
    for _ in 0..8 {
        let chosen = bank.zone(0, 0, 60, 100).expect("a region answers");
        assert_eq!(chosen.key_low, 0);
    }
}

#[test]
fn the_percussion_bank_is_a_bank_number_not_a_channel() {
    // The sampler asks by bank and program; which MIDI channel a note came from is the caller's
    // business, and this is where that decision is recorded.
    let bank = Bank {
        waves: vec![Wave {
            data: vec![0; 4],
            rate: 8_000,
        }],
        instruments: vec![
            Instrument {
                name: "melodic".to_string(),
                bank: 0,
                patch: 0,
                zones: vec![zone(0, 127, 0, 127)],
            },
            Instrument {
                name: "drums".to_string(),
                bank: 128,
                patch: 0,
                zones: vec![zone(0, 127, 0, 127)],
            },
        ],
    };
    assert!(bank.zone(0, 0, 60, 100).is_some());
    assert!(bank.zone(128, 0, 60, 100).is_some());
    assert!(bank.zone(128, 0, 60, 100).is_some_and(|zone| zone.wave == 0));
}
