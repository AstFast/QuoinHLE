//! DLS banks: what `AEECLSID_MEDIADLS` loads, and what a MIDI voice plays through once a pack has
//! linked one to it.
//!
//! The container is RIFF `DLS `, and this file reads the part of it a handset's MIDI player would
//! have used: the instrument list, each instrument's regions (a key and velocity range over one
//! wave), the region's wave sample parameters, and the wave pool itself.
//!
//! **The output is a SoundFont, in memory.** `soundbank.rs` already builds one from generated tables
//! and records what `rustysynth` insists on (INFO, then `sdta`, then `pdta`; a terminal record on
//! every table; `LIST` sizes that count their own kind word). Converting instead of writing a second
//! synthesiser means the envelopes, the loops, the resampling and the eight-voice mixer all keep
//! working, and the only new risk is the mapping — which is why the tests assert pitches and levels
//! rather than "it made a sound".
//!
//! What is *not* mapped, and is refused rather than guessed at:
//!
//! - DLS Level 2 (compressed waves, multi-channel, the `art2` modulation matrix). A `wave` whose
//!   `fmt ` is not PCM is an error naming the format tag.
//! - Articulation chunks (`art1`, `lar2`): the region's own `wsmp` and `rgnh` are read, anything that
//!   would change the *shape* of a note is ignored. That is the one place this conversion is not a
//!   faithful copy, and it is visible: a bank that leans on articulation envelopes will sound like
//!   the default envelope in [`crate::audio::soundbank`], not like its author's intent.
//! - Bank and instrument numbers outside the melodic/drum pair the format defines. A bank that says
//!   something else is an error with the value in it, not a guess at which bank it meant.

use crate::audio::bank::{Bank, Instrument, Wave, Zone};
use crate::audio::riff::{find_chunk, find_list, u16_at, u32_at, walk};
use crate::audio::soundbank::{bag, chunk, list, push_gen, push_i32, push_name, push_u16};

/// SF2 generators this conversion writes. The numbers are the format's, not this file's invention.
mod gen {
    pub const INSTRUMENT: u16 = 41;
    pub const KEY_RANGE: u16 = 43;
    pub const VEL_RANGE: u16 = 44;
    pub const INITIAL_ATTENUATION: u16 = 48;
    pub const FINE_TUNE: u16 = 51;
    pub const SAMPLE_ID: u16 = 53;
    pub const SAMPLE_MODES: u16 = 54;
    pub const OVERRIDING_ROOT_KEY: u16 = 58;
}

/// Read a DLS bank and return the SoundFont image that plays it.
pub fn to_soundfont(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let bank = parse(bytes)?;
    Ok(write_soundfont(&bank))
}

// ---------------------------------------------------------------------------------------------
// Reading the container
// ---------------------------------------------------------------------------------------------

fn parse(bytes: &[u8]) -> Result<Bank, String> {
    if bytes.get(..4) != Some(b"RIFF") {
        return Err("not a RIFF file".to_string());
    }
    let body = bytes.get(8..).ok_or("a RIFF header with no body")?;
    if body.get(..4) != Some(b"DLS ") {
        return Err("a RIFF file that is not a DLS bank".to_string());
    }
    let body = &body[4..];

    let waves = parse_waves(bytes, body)?;
    let instruments = parse_instruments(body, waves.len())?;
    if instruments.is_empty() {
        return Err("the bank holds no instrument with a playable region".to_string());
    }
    Ok(Bank {
        waves,
        instruments,
    })
}

/// The wave pool. `ptbl` is what makes a pool index mean something: it holds an **absolute file
/// offset** per wave, and a region's `wlnk` names one by that index.
fn parse_waves(file: &[u8], body: &[u8]) -> Result<Vec<Wave>, String> {
    let table = find_chunk(body, b"ptbl").ok_or("a DLS bank with no ptbl")?;
    let count = u32_at(table, 0)? as usize;
    let mut waves = Vec::with_capacity(count);
    for index in 0..count {
        let offset = u32_at(table, 4 + index * 4)? as usize;
        let header = file
            .get(offset..offset + 8)
            .ok_or_else(|| format!("ptbl entry {index} points past the file"))?;
        if &header[..4] != b"wave" {
            return Err(format!(
                "ptbl entry {index} points at {:?}, not a wave chunk",
                &header[..4]
            ));
        }
        let length = u32::from_le_bytes(header[4..8].try_into().expect("four bytes")) as usize;
        let wave = file
            .get(offset + 8..offset + 8 + length)
            .ok_or_else(|| format!("wave {index} runs past the file"))?;
        waves.push(parse_wave(wave, index)?);
    }
    Ok(waves)
}

fn parse_wave(wave: &[u8], index: usize) -> Result<Wave, String> {
    let format = find_chunk(wave, b"fmt ").ok_or_else(|| format!("wave {index} has no fmt "))?;
    let data = find_chunk(wave, b"data").ok_or_else(|| format!("wave {index} has no data"))?;
    let tag = u16_at(format, 0)?;
    if tag != 1 {
        return Err(format!(
            "wave {index} is format tag {tag}, and this host only reads uncompressed PCM"
        ));
    }
    let channels = u16_at(format, 2)?;
    let rate = u32_at(format, 4)?;
    let bits = u16_at(format, 14)?;
    if channels == 0 || rate == 0 {
        return Err(format!("wave {index} states {channels} channels at {rate} Hz"));
    }
    let frame = usize::from(channels) * usize::from(bits / 8);
    if frame == 0 {
        return Err(format!("wave {index} states {bits} bits a sample"));
    }
    let mut samples = Vec::with_capacity(data.len() / frame.max(1));
    match bits {
        8 => {
            for at in (0..data.len() - data.len() % frame).step_by(frame) {
                // 8-bit RIFF PCM is unsigned; the engine wants signed.
                samples.push((i16::from(data[at]) - 128) * 256);
            }
        }
        16 => {
            for at in (0..data.len() - data.len() % frame).step_by(frame) {
                samples.push(i16::from_le_bytes([data[at], data[at + 1]]));
            }
        }
        other => {
            return Err(format!(
                "wave {index} is {other} bits a sample, and this host reads 8 or 16"
            ))
        }
    }
    if samples.is_empty() {
        return Err(format!("wave {index} has no samples"));
    }
    Ok(Wave {
        data: samples,
        rate,
    })
}

fn parse_instruments(body: &[u8], wave_count: usize) -> Result<Vec<Instrument>, String> {
    let list = find_list(body, b"lins").ok_or("a DLS bank with no lins list")?;
    let mut instruments = Vec::new();
    walk(list, |id, ins| {
        if id == b"LIST" && ins.get(..4) == Some(b"ins ") {
            if let Some(instrument) = parse_instrument(&ins[4..], wave_count)? {
                instruments.push(instrument);
            }
        }
        Ok(())
    })?;
    Ok(instruments)
}

fn parse_instrument(body: &[u8], wave_count: usize) -> Result<Option<Instrument>, String> {
    let insh = find_chunk(body, b"insh").ok_or("an instrument with no insh")?;
    let bank_number = u32_at(insh, 4)?;
    let instrument_number = u32_at(insh, 8)?;
    let bank = match bank_number {
        // DLS's two: melodic, and the one percussion bank. Anything else is refused below rather
        // than mapped somewhere it might not have meant.
        0 => 0u32,
        0x8000 => 128u32,
        other => {
            return Err(format!(
                "an instrument in bank {other:#x}, and this host maps only 0 and 0x8000"
            ))
        }
    };
    if instrument_number > 127 {
        return Err(format!(
            "an instrument numbered {instrument_number}, outside the 128 programs a MIDI channel has"
        ));
    }
    let name = String::from_utf8_lossy(&insh.get(12..20).unwrap_or(b"")).to_string();

    let mut zones = Vec::new();
    if let Some(regions) = find_list(body, b"lrgn") {
        walk(regions, |id, region| {
            let kind = region.get(..4);
            if id == b"LIST" && (kind == Some(b"rgn ") || kind == Some(b"rgn2")) {
                zones.push(parse_region(&region[4..], wave_count)?);
            }
            Ok(())
        })?;
    }
    if zones.is_empty() {
        return Ok(None);
    }
    Ok(Some(Instrument {
        name,
        bank,
        patch: instrument_number,
        zones,
    }))
}

fn parse_region(body: &[u8], wave_count: usize) -> Result<Zone, String> {
    let rgnh = find_chunk(body, b"rgnh").ok_or("a region with no rgnh")?;
    let key_low = u16_at(rgnh, 0)?;
    let key_high = u16_at(rgnh, 2)?;
    let vel_low = u16_at(rgnh, 4)?;
    let vel_high = u16_at(rgnh, 6)?;

    let wlnk = find_chunk(body, b"wlnk").ok_or("a region with no wlnk")?;
    let wave = u32_at(wlnk, 8)? as usize;
    if wave >= wave_count {
        return Err(format!(
            "a region names wave {wave} of {wave_count} in the pool"
        ));
    }

    let wsmp = find_chunk(body, b"wsmp").ok_or("a region with no wsmp")?;
    let unity_note = u16_at(wsmp, 4)?;
    let fine_tune = u16_at(wsmp, 6)? as i16;
    let attenuation = u32_at(wsmp, 8)? as i32;
    let loops = u32_at(wsmp, 16)? as usize;
    let (loop_start, loop_length) = if loops > 0 {
        // The first loop entry, at 20 bytes into the chunk: size, type, start, length.
        let at = 20 + 8; // past cbSize and ulLoopType
        (u32_at(wsmp, at)? as usize, u32_at(wsmp, at + 4)? as usize)
    } else {
        (0, 0)
    };

    Ok(Zone {
        key_low: u8::try_from(key_low).unwrap_or(0),
        key_high: u8::try_from(key_high).unwrap_or(127),
        vel_low: u8::try_from(vel_low).unwrap_or(0),
        vel_high: u8::try_from(vel_high).unwrap_or(127),
        unity_note: u8::try_from(unity_note).unwrap_or(60),
        fine_tune,
        attenuation,
        wave,
        loop_start,
        loop_length,
        // DLS Level 1 keeps its envelope in the articulation chunks, which this reader does not
        // walk yet: the default is the honest stand-in, and the comment says so rather than leaving
        // a reader to wonder whether the bank had no envelope or the parser lost it.
        envelope: Default::default(),
    })
}

// ---------------------------------------------------------------------------------------------
// Writing the SoundFont
// ---------------------------------------------------------------------------------------------

fn write_soundfont(bank: &Bank) -> Vec<u8> {
    // The pool, once: every wave's samples, 16-bit little endian, and where each one starts.
    let mut smpl: Vec<i16> = Vec::new();
    let mut starts = Vec::with_capacity(bank.waves.len());
    for wave in &bank.waves {
        starts.push(smpl.len());
        smpl.extend_from_slice(&wave.data);
    }

    // One sample header per *zone*, not per wave: DLS puts the pitch, the tuning, the attenuation
    // and the loop on the region, and two regions over one wave may disagree about all four.
    let mut shdr: Vec<u8> = Vec::new();
    let mut header_of: Vec<Vec<usize>> = Vec::with_capacity(bank.instruments.len());
    for instrument in &bank.instruments {
        let mut headers = Vec::with_capacity(instrument.zones.len());
        for zone in &instrument.zones {
            let wave = &bank.waves[zone.wave];
            let start = starts[zone.wave];
            let end = start + wave.data.len() - 1;
            // The loop's end is one past its last sample, which is the convention this engine
            // actually reads (`Oscillator` wraps at `position >= end_loop`, so a loop written as
            // `start + length - 1` is a sample short and plays sharp by `n/(n-1)` semitones — a
            // whole one at a twenty-sample loop). `soundbank.rs` writes the same `start + length`
            // for the same reason; the SoundFont specification's "inclusive" wording is not what
            // the reader does.
            let (loop_start, loop_end) = if zone.loop_length > 0 {
                let from = start + zone.loop_start.min(wave.data.len() - 1);
                let to = (from + zone.loop_length).min(end + 1);
                (from, to.max(from + 1))
            } else {
                (start, (start + 1).min(end))
            };
            push_name(&mut shdr, &instrument.name);
            push_i32(&mut shdr, start as i32);
            push_i32(&mut shdr, end as i32);
            push_i32(&mut shdr, loop_start as i32);
            push_i32(&mut shdr, loop_end as i32);
            push_i32(&mut shdr, wave.rate as i32);
            shdr.push(zone.unity_note);
            shdr.push(zone.fine_tune as i8 as u8);
            push_u16(&mut shdr, 0);
            push_u16(&mut shdr, 1); // mono
            headers.push(shdr.len());
        }
        header_of.push(headers);
    }
    push_name(&mut shdr, "EOS");
    for _ in 0..5 {
        push_i32(&mut shdr, 0);
    }
    shdr.extend_from_slice(&[0; 6]);

    // Instrument level: one zone per region, with the sample id written last so the reader knows
    // where the zone ends (the same ordering `soundbank.rs` documents).
    let mut inst: Vec<u8> = Vec::new();
    let mut ibag: Vec<u8> = Vec::new();
    let mut igen: Vec<u8> = Vec::new();
    let mut zone_index = 0usize;
    for instrument in &bank.instruments {
        push_name(&mut inst, &instrument.name);
        push_u16(&mut inst, zone_index as u16);
        for zone in &instrument.zones {
            bag(&mut ibag, (igen.len() / 4) as u16);
            push_gen(
                &mut igen,
                gen::KEY_RANGE,
                i16::from(zone.key_low) | (i16::from(zone.key_high) << 8),
            );
            push_gen(
                &mut igen,
                gen::VEL_RANGE,
                i16::from(zone.vel_low) | (i16::from(zone.vel_high) << 8),
            );
            push_gen(&mut igen, gen::OVERRIDING_ROOT_KEY, i16::from(zone.unity_note));
            push_gen(&mut igen, gen::FINE_TUNE, zone.fine_tune);
            // DLS states attenuation in 0.01 dB; the SoundFont generator nominally in 0.1 dB, and
            // `rustysynth` then applies 40% of that (`voice.rs`: "the initial attenuation should be
            // reduced to 40%, according to Polyphone's implementation"). So a value here is worth
            // 0.04 dB, and a quarter of the DLS figure lands on the level the bank asked for —
            // measured by the test, which requires 6 dB to come out as a quarter of the power.
            let atten = (zone.attenuation / 4).clamp(0, 1_440) as i16;
            push_gen(&mut igen, gen::INITIAL_ATTENUATION, atten);
            push_gen(
                &mut igen,
                gen::SAMPLE_MODES,
                if zone.loop_length > 0 { 1 } else { 0 },
            );
            push_gen(&mut igen, gen::SAMPLE_ID, zone_index as i16);
            zone_index += 1;
        }
    }
    push_name(&mut inst, "EOI");
    push_u16(&mut inst, zone_index as u16);
    bag(&mut ibag, (igen.len() / 4) as u16);
    push_gen(&mut igen, 0, 0);

    // Preset level: one preset per DLS instrument, so a program change on a channel reaches it.
    let mut phdr: Vec<u8> = Vec::new();
    let mut pbag: Vec<u8> = Vec::new();
    let mut pgen: Vec<u8> = Vec::new();
    for (index, instrument) in bank.instruments.iter().enumerate() {
        push_name(&mut phdr, &instrument.name);
        push_u16(&mut phdr, instrument.patch as u16);
        push_u16(&mut phdr, instrument.bank as u16);
        push_u16(&mut phdr, index as u16);
        for _ in 0..3 {
            push_i32(&mut phdr, 0);
        }
        bag(&mut pbag, (pgen.len() / 4) as u16);
        push_gen(&mut pgen, gen::INSTRUMENT, index as i16);
    }
    push_name(&mut phdr, "EOP");
    push_u16(&mut phdr, 0);
    push_u16(&mut phdr, 0);
    push_u16(&mut phdr, bank.instruments.len() as u16);
    for _ in 0..3 {
        push_i32(&mut phdr, 0);
    }
    bag(&mut pbag, (pgen.len() / 4) as u16);
    push_gen(&mut pgen, 0, 0);

    let mut pdta: Vec<u8> = Vec::new();
    chunk(&mut pdta, b"phdr", &phdr);
    chunk(&mut pdta, b"pbag", &pbag);
    chunk(&mut pdta, b"pgen", &pgen);
    chunk(&mut pdta, b"inst", &inst);
    chunk(&mut pdta, b"ibag", &ibag);
    chunk(&mut pdta, b"igen", &igen);
    chunk(&mut pdta, b"shdr", &shdr);

    let mut info: Vec<u8> = Vec::new();
    chunk(&mut info, b"ifil", &[2, 0, 1, 0]);
    crate::audio::soundbank::text(&mut info, b"isng", "EMU8000");
    crate::audio::soundbank::text(&mut info, b"INAM", "Quoin DLS");
    crate::audio::soundbank::text(&mut info, b"irom", "QuoinHLE");

    let samples: Vec<u8> = smpl.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut sdta: Vec<u8> = Vec::new();
    chunk(&mut sdta, b"smpl", &samples);

    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(b"sfbk");
    body.extend_from_slice(&list(b"INFO", &info));
    body.extend_from_slice(&list(b"sdta", &sdta));
    body.extend_from_slice(&list(b"pdta", &pdta));

    let mut out: Vec<u8> = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

// `pub(crate)` so the runtime's own tests can build a bank to hand to `IDLS::Load`: the alternative
// was a second DLS writer in `src/test/runtime.rs`, and two writers is how the two drift.
#[cfg(test)]
#[path = "../test/dls.rs"]
pub(crate) mod tests;

/// A one-instrument bank whose sample is a plain sine, for tests that need a timbre nothing else in
/// the tree has — the way to prove a voice played through the bank it was handed rather than the
/// speaker's own.
#[cfg(test)]
pub(crate) fn sine_bank() -> Vec<u8> {
    // 441 Hz at 44.1 kHz is a hundred samples a cycle, plus the guard sample a loop needs (see the
    // fixture in `src/test/dls.rs` for why the loop's end must be a real sample).
    let cycle = 100;
    let samples: Vec<i16> = (0..=cycle)
        .map(|i| {
            let phase = std::f64::consts::TAU * (i % cycle) as f64 / cycle as f64;
            (phase.sin() * 12_000.0) as i16
        })
        .collect();
    let bank = Bank {
        waves: vec![Wave {
            data: samples,
            rate: 44_100,
        }],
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
                loop_length: cycle,
                envelope: Default::default(),
            }],
        }],
    };
    write_soundfont(&bank)
}
