//! SoundFont reading: the other half of [`Bank`], and the reason the sampler can replace the engine
//! that used to own `.sf2`.
//!
//! What is read is the part a handset's MIDI player would have used: the preset list, each preset's
//! instrument, each instrument's zones, and the sample headers with the wave data they point into.
//! What is *not* read yet, and is therefore the default rather than the bank's intent: the volume
//! envelope's generators (attack, hold, decay, sustain, release in timecents) and the filter's. A
//! SoundFont that leans on them will play with the sampler's default shape, which is stated here so
//! nobody has to infer it from a sound.
//!
//! Two conversions are worth knowing about:
//!
//! - `initialAttenuation` is in 0.1 dB units in a SoundFont and 0.01 dB in this bank's spelling, so
//!   it is multiplied by ten on the way in. The sampler applies the result as a plain gain, which is
//!   what makes the old engine's 40% factor unnecessary.
//! - A sample's loop is stated by its *sample header* as absolute frame numbers whose end is
//!   inclusive; a zone here states a start and a length from the wave's own first frame, and the
//!   sampler wraps at `start + length`. That is a `+ 1`, and getting it wrong plays the loop a
//!   sample short — which is a whole semitone on a twenty-frame cycle.

use crate::audio::bank::{Bank, Envelope, Instrument, Wave, Zone};
use crate::audio::riff::{find_chunk, find_list, i16_at, u16_at, u32_at};

const PHDR: usize = 38;
const PBAG: usize = 4;
const PGEN: usize = 4;
const INST: usize = 22;
const IBAG: usize = 4;
const IGEN: usize = 4;
const SHDR: usize = 46;

/// The generators this reader understands, by their numbers in the format.
mod gen {
    pub const INSTRUMENT: u16 = 41;
    pub const KEY_RANGE: u16 = 43;
    pub const VEL_RANGE: u16 = 44;
    pub const INITIAL_ATTENUATION: u16 = 48;
    pub const FINE_TUNE: u16 = 51;
    pub const SAMPLE_ID: u16 = 53;
    pub const SAMPLE_MODES: u16 = 54;
    pub const OVERRIDING_ROOT_KEY: u16 = 58;
    /// The volume envelope: delay, attack, hold, decay, release in timecents, sustain in centibels.
    pub const DELAY_VOL_ENV: u16 = 33;
    pub const ATTACK_VOL_ENV: u16 = 34;
    pub const HOLD_VOL_ENV: u16 = 35;
    pub const DECAY_VOL_ENV: u16 = 36;
    pub const SUSTAIN_VOL_ENV: u16 = 37;
    pub const RELEASE_VOL_ENV: u16 = 38;
}

/// Timecents to seconds: zero is a second, twelve hundred is two, and the format's floor is "at
/// once". A zone that says nothing gets the sampler's default rather than a guess at a shape.
fn seconds(timecents: i16) -> Option<f64> {
    if timecents <= -32_768 {
        return Some(0.0);
    }
    Some(2f64.powf(f64::from(timecents) / 1_200.0))
}

/// Centibels of attenuation to a gain: 0 is full scale, 200 is a factor of ten down.
fn gain_from_centibels(centibels: i16) -> f32 {
    if centibels <= 0 {
        return 1.0;
    }
    10f64.powf(-f64::from(centibels) / 200.0) as f32
}

/// One instrument zone, as the generators state it.
#[derive(Default, Clone)]
struct ZoneSpec {
    key_low: u8,
    key_high: u8,
    vel_low: u8,
    vel_high: u8,
    sample: Option<usize>,
    root_key: Option<u8>,
    fine_tune: i16,
    attenuation: i32,
    looped: bool,
    /// The volume envelope's generators, as the format states them.
    delay: Option<i16>,
    attack: Option<i16>,
    hold: Option<i16>,
    decay: Option<i16>,
    sustain: Option<i16>,
    release: Option<i16>,
}

pub fn parse(bytes: &[u8]) -> Result<Bank, String> {
    if bytes.get(..4) != Some(b"RIFF") {
        return Err("not a RIFF file".to_string());
    }
    let body = bytes.get(8..).ok_or("a RIFF header with no body")?;
    if body.get(..4) != Some(b"sfbk") {
        return Err("a RIFF file that is not a SoundFont".to_string());
    }
    let body = &body[4..];

    let pdta = find_list(body, b"pdta").ok_or("a SoundFont with no pdta list")?;
    let phdr = find_chunk(pdta, b"phdr").ok_or("no phdr")?;
    let pbag = find_chunk(pdta, b"pbag").ok_or("no pbag")?;
    let pgen = find_chunk(pdta, b"pgen").ok_or("no pgen")?;
    let inst = find_chunk(pdta, b"inst").ok_or("no inst")?;
    let ibag = find_chunk(pdta, b"ibag").ok_or("no ibag")?;
    let igen = find_chunk(pdta, b"igen").ok_or("no igen")?;
    let shdr = find_chunk(pdta, b"shdr").ok_or("no shdr")?;

    let sdta = find_list(body, b"sdta").ok_or("a SoundFont with no sdta list")?;
    let smpl = find_chunk(sdta, b"smpl").ok_or("no smpl")?;

    // The wave data, as signed 16-bit frames.
    let pcm: Vec<i16> = smpl
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    let samples = parse_samples(shdr, &pcm)?;
    let instruments = parse_instruments(inst, ibag, igen, shdr.len() / SHDR)?;
    let presets = parse_presets(phdr, pbag, pgen, instruments.len())?;

    // One wave per sample header: the header's own range, copied out. A bank that shares one wave
    // between zones still gets one copy per header, because a zone's loop and pitch belong to the
    // header rather than to the wave.
    let waves: Vec<Wave> = samples
        .iter()
        .map(|sample| Wave {
            data: sample.frames.clone(),
            rate: sample.rate,
        })
        .collect();

    let mut out = Vec::with_capacity(presets.len());
    for preset in presets {
        let mut zones = Vec::new();
        for instrument_index in &preset.zones {
            let Some(specs) = instruments.get(*instrument_index) else {
                continue;
            };
            for spec in specs {
                let Some(sample_index) = spec.sample else {
                    continue;
                };
                let Some(sample) = samples.get(sample_index) else {
                    continue;
                };
                let unity = spec.root_key.unwrap_or(sample.root_key);
                let loop_length = if spec.looped {
                    sample.loop_length()
                } else {
                    0
                };
                zones.push(Zone {
                    key_low: spec.key_low,
                    key_high: spec.key_high,
                    vel_low: spec.vel_low,
                    vel_high: spec.vel_high,
                    unity_note: unity,
                    // The zone's tuning and the sample's own correction add up; the second is what
                    // a bank uses to compensate its tables.
                    fine_tune: spec.fine_tune.saturating_add(sample.correction),
                    // 0.1 dB in the file, 0.01 dB here.
                    attenuation: spec.attenuation.saturating_mul(10),
                    wave: sample_index,
                    loop_start: sample.loop_start,
                    loop_length,
                    envelope: envelope_of(spec, Envelope::default()),
                });
            }
        }
        if zones.is_empty() {
            continue;
        }
        out.push(Instrument {
            name: preset.name.clone(),
            bank: u32::from(preset.bank),
            patch: u32::from(preset.patch),
            zones,
        });
    }
    if out.is_empty() {
        return Err("the SoundFont holds no preset with a playable zone".to_string());
    }
    Ok(Bank {
        waves,
        instruments: out,
    })
}

struct Sample {
    frames: Vec<i16>,
    rate: u32,
    root_key: u8,
    /// Cents the sample was detuned by its author, from the header's `byPitchCorrection`.
    ///
    /// Part of the note's tuning, not a decoration: the built-in bank uses it to compensate for
    /// tables whose period is not exactly one cycle, and a reader that drops it plays every note
    /// about a quarter tone flat — which is what the pitch test reported the first time the
    /// built-in bank went through this reader.
    correction: i16,
    /// Frames from the wave's first sample.
    loop_start: usize,
    /// Frames in the loop; zero when the header states none.
    loop_frames: usize,
}

impl Sample {
    fn loop_length(&self) -> usize {
        self.loop_frames
    }
}

fn parse_samples(shdr: &[u8], pcm: &[i16]) -> Result<Vec<Sample>, String> {
    let mut samples = Vec::new();
    let count = shdr.len() / SHDR;
    for index in 0..count {
        let at = index * SHDR;
        let start = u32_at(shdr, at + 20)? as usize;
        let end = u32_at(shdr, at + 24)? as usize;
        let start_loop = u32_at(shdr, at + 28)? as usize;
        let end_loop = u32_at(shdr, at + 32)? as usize;
        let rate = u32_at(shdr, at + 36)?;
        let root_key = shdr.get(at + 40).copied().unwrap_or(60);
        let correction = i16::from(shdr.get(at + 41).copied().unwrap_or(0) as i8);
        // The terminal "EOS" record has no frames; skip it rather than refusing the file.
        if start >= pcm.len() || end >= pcm.len() || end < start {
            continue;
        }
        let frames = pcm[start..=end].to_vec();
        let (loop_start, loop_frames) = if end_loop > start_loop && start_loop >= start {
            (
                start_loop - start,
                (end_loop - start_loop + 1).min(end - start_loop + 1),
            )
        } else {
            (0, 0)
        };
        samples.push(Sample {
            frames,
            rate,
            root_key,
            correction,
            loop_start,
            loop_frames,
        });
    }
    Ok(samples)
}

/// One instrument's zones, as specs.
fn parse_instruments(
    inst: &[u8],
    ibag: &[u8],
    igen: &[u8],
    sample_count: usize,
) -> Result<Vec<Vec<ZoneSpec>>, String> {
    let count = inst.len() / INST;
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let at = index * INST;
        let first = u16_at(inst, at + 20)? as usize;
        let next = if index + 1 < count {
            u16_at(inst, (index + 1) * INST + 20)? as usize
        } else {
            ibag.len() / IBAG
        };
        let mut zones = Vec::new();
        for bag_index in first..next.min(ibag.len() / IBAG) {
            let gen_at = u16_at(ibag, bag_index * IBAG)? as usize;
            let gen_end = if bag_index + 1 < ibag.len() / IBAG {
                u16_at(ibag, (bag_index + 1) * IBAG)? as usize
            } else {
                igen.len() / IGEN
            };
            let mut spec = ZoneSpec {
                key_low: 0,
                key_high: 127,
                vel_low: 0,
                vel_high: 127,
                ..Default::default()
            };
            for generator in gen_at..gen_end.min(igen.len() / IGEN) {
                let id = u16_at(igen, generator * IGEN)?;
                let amount = i16_at(igen, generator * IGEN + 2)?;
                match id {
                    gen::KEY_RANGE => {
                        spec.key_low = (amount as u16 & 0xFF) as u8;
                        spec.key_high = (amount as u16 >> 8) as u8;
                    }
                    gen::VEL_RANGE => {
                        spec.vel_low = (amount as u16 & 0xFF) as u8;
                        spec.vel_high = (amount as u16 >> 8) as u8;
                    }
                    gen::OVERRIDING_ROOT_KEY => spec.root_key = Some(amount.clamp(0, 127) as u8),
                    gen::FINE_TUNE => spec.fine_tune = amount,
                    gen::INITIAL_ATTENUATION => spec.attenuation = i32::from(amount.max(0)),
                    gen::SAMPLE_MODES => spec.looped = amount == 1 || amount == 3,
                    gen::DELAY_VOL_ENV => spec.delay = Some(amount),
                    gen::ATTACK_VOL_ENV => spec.attack = Some(amount),
                    gen::HOLD_VOL_ENV => spec.hold = Some(amount),
                    gen::DECAY_VOL_ENV => spec.decay = Some(amount),
                    gen::SUSTAIN_VOL_ENV => spec.sustain = Some(amount),
                    gen::RELEASE_VOL_ENV => spec.release = Some(amount),
                    gen::SAMPLE_ID => {
                        let sample = amount.max(0) as usize;
                        if sample < sample_count {
                            spec.sample = Some(sample);
                        }
                    }
                    _ => {}
                }
            }
            zones.push(spec);
        }
        out.push(zones);
    }
    Ok(out)
}

struct Preset {
    name: String,
    patch: u8,
    bank: u16,
    zones: Vec<usize>,
}

fn parse_presets(
    phdr: &[u8],
    pbag: &[u8],
    pgen: &[u8],
    instrument_count: usize,
) -> Result<Vec<Preset>, String> {
    let count = phdr.len() / PHDR;
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let at = index * PHDR;
        let name = String::from_utf8_lossy(&phdr[at..at + 20])
            .trim_end_matches('\0')
            .to_string();
        let patch = u16_at(phdr, at + 20)? as u8;
        let bank = u16_at(phdr, at + 22)?;
        let first = u16_at(phdr, at + 24)? as usize;
        let next = if index + 1 < count {
            u16_at(phdr, (index + 1) * PHDR + 24)? as usize
        } else {
            pbag.len() / PBAG
        };
        let mut zones = Vec::new();
        for bag_index in first..next.min(pbag.len() / PBAG) {
            let gen_at = u16_at(pbag, bag_index * PBAG)? as usize;
            let gen_end = if bag_index + 1 < pbag.len() / PBAG {
                u16_at(pbag, (bag_index + 1) * PBAG)? as usize
            } else {
                pgen.len() / PGEN
            };
            for generator in gen_at..gen_end.min(pgen.len() / PGEN) {
                let id = u16_at(pgen, generator * PGEN)?;
                let amount = i16_at(pgen, generator * PGEN + 2)?;
                if id == gen::INSTRUMENT {
                    let target = amount.max(0) as usize;
                    if target < instrument_count {
                        zones.push(target);
                    }
                }
            }
        }
        // The terminal "EOP" record has no zones and is skipped, which is what keeps the count in
        // step with the file's own list rather than with its sentinels.
        if zones.is_empty() {
            continue;
        }
        out.push(Preset {
            name,
            patch,
            bank,
            zones,
        });
    }
    Ok(out)
}

/// The bank's envelope from a zone's generators, with the sampler's default wherever the zone says
/// nothing.
///
/// The delay generator has no field in [`crate::audio::bank::Envelope`]: a handset's player has no
/// use for one, and folding it into the attack keeps the note's *onset* where the file put it
/// instead of dropping a stage.
fn envelope_of(spec: &ZoneSpec, default: Envelope) -> Envelope {
    let delay = spec.delay.and_then(seconds).unwrap_or(0.0);
    Envelope {
        attack: delay + spec.attack.and_then(seconds).unwrap_or(default.attack),
        hold: spec.hold.and_then(seconds).unwrap_or(default.hold),
        decay: spec.decay.and_then(seconds).unwrap_or(default.decay),
        sustain: spec
            .sustain
            .map(gain_from_centibels)
            .unwrap_or(default.sustain),
        release: spec.release.and_then(seconds).unwrap_or(default.release),
    }
}

#[cfg(test)]
#[path = "../test/sf2.rs"]
mod tests;
