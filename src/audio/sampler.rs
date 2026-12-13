//! The sampler: what plays a [`Bank`], and the whole of the synthesis this host owns.
//!
//! It exists because [`crate::audio::out`] needs to play banks that are not SoundFonts, and because
//! the engine it used before this — `rustysynth` — is a parser *and* a synthesiser whose region
//! accessors are `pub(crate)`, so a voice written outside it cannot even ask which sample a key
//! plays. What is here is the small half of that: read a sample at a rate derived from the note's
//! distance to the zone's unity note, interpolate, loop if the zone says to, and scale.
//!
//! Deliberately not here yet, in the order they are planned: the volume envelope (attack, decay,
//! sustain, release), the filter, and the modulation matrix. A zone's `attenuation` is applied
//! because it is a static gain and the tests pin it; the envelope is the next step, and the reason a
//! note here starts and stops on a five-millisecond ramp rather than on its zone's times is that
//! "no envelope" and "an envelope of zero" must not sound like a click.
//!
//! The arithmetic is `f64` for the read position and `f32` for the samples, which is the shape the
//! rest of the mixer uses; a fixed-point position is a later optimisation with the benchmark to
//! justify it.

use crate::audio::bank::{Bank, Envelope, Zone};
use std::sync::Arc;

/// How many notes one sampler can have sounding.
pub const VOICES: usize = 8;

/// What the platform tells a synthesiser per channel rather than per note.
///
/// The sequencer dispatches every message a score or a pack sends into one of these, so this is the
/// whole of the "MIDI channel" the sampler knows: which patch the channel plays, how loud, whether
/// the pedal is down, and how far it is bent.
struct Channel {
    program: u32,
    /// CC7, 0.0..=1.0.
    volume: f32,
    /// CC11, 0.0..=1.0, multiplied with the volume.
    expression: f32,
    /// CC64: while it is down a note-off is remembered rather than obeyed.
    sustain: bool,
    /// Pitch bend in semitones, within the default two-semitone range.
    bend: f64,
}

impl Default for Channel {
    fn default() -> Self {
        Channel {
            program: 0,
            volume: 1.0,
            expression: 1.0,
            sustain: false,
            bend: 0.0,
        }
    }
}

/// One sounding note: where it is reading, how fast, and how loud.
struct Voice {
    /// Index into the bank's waves.
    wave: usize,
    /// First and last frame of the wave that this note may read.
    start: usize,
    end: usize,
    /// The loop, in absolute frames, or `None` for a one-shot.
    looped: Option<(f64, f64)>,
    /// Read position, in the wave's own frames.
    position: f64,
    /// Frames of the wave consumed per output frame.
    step: f64,
    /// The note's gain with the zone's attenuation and the velocity already in it, before the
    /// channel's volume and expression — kept apart so a volume change is a multiply on this rather
    /// than compounding the channel gain into itself on every message.
    base_gain: f32,
    /// What the sample is multiplied by: `base_gain` times the channel's volume and expression.
    gain: f32,
    /// What the envelope is doing, and for how long it has been doing it.
    stage: Stage,
    stage_at: f64,
    /// The envelope's output, 0.0..=1.0, multiplied by `gain` for the sample.
    level: f32,
    /// Where a release started from, so it can fall from there rather than from full scale.
    release_from: f32,
    envelope: Envelope,
    /// The key, for a report.
    key: u8,
    /// Which channel started it, so a channel's volume, bend or pedal can reach it.
    channel: u8,
    /// Set when a note-off arrived with the pedal down; released when the pedal comes up.
    held: bool,
    /// The wave's own frames per second, so a bend can be re-applied without re-resolving the zone.
    wave_rate: u32,
    /// The note's own pitch factor: `2^((key - unity)/12 + fine/1200)`.
    pitch: f64,
}

/// The four stages a note's volume passes through, plus the hold between attack and decay.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

/// The shortest attack or release this sampler will use, whatever the zone says.
///
/// A bank that asks for a zero attack is asking for a step from silence to full level, which is a
/// click; every sampler ramps the first couple of milliseconds for that reason, and two milliseconds
/// is short enough that no note's *shape* is changed by it.
const MIN_RAMP: f64 = 0.002;

/// Channel 10, the percussion channel, counted from zero.
const DRUM_CHANNEL: u8 = 9;

pub struct Sampler {
    bank: Arc<Bank>,
    rate: f64,
    voices: Vec<Voice>,
    channels: [Channel; 16],
}

impl Voice {
    /// Start the release from where the level is now.
    fn begin_release(&mut self) {
        self.release_from = self.level;
        self.stage = Stage::Release;
        self.stage_at = 0.0;
        self.held = false;
    }

    /// Advance the envelope by one output frame.
    ///
    /// A stage that has no time (an attack of zero, a decay of zero) completes on the frame it
    /// starts, so a region that says nothing about its shape costs nothing to run.
    fn step_envelope(&mut self, dt: f64) {
        let envelope = self.envelope;
        match self.stage {
            Stage::Attack => {
                let attack = envelope.attack.max(MIN_RAMP);
                self.stage_at += dt;
                self.level = (self.stage_at / attack).min(1.0) as f32;
                if self.stage_at >= attack {
                    self.stage = Stage::Hold;
                    self.stage_at = 0.0;
                    self.level = 1.0;
                }
            }
            Stage::Hold => {
                self.stage_at += dt;
                if self.stage_at >= envelope.hold {
                    self.stage = Stage::Decay;
                    self.stage_at = 0.0;
                }
            }
            Stage::Decay => {
                if envelope.decay <= 0.0 {
                    self.level = envelope.sustain;
                    self.stage = Stage::Sustain;
                    return;
                }
                self.stage_at += dt;
                let through = (self.stage_at / envelope.decay).min(1.0) as f32;
                self.level = 1.0 - (1.0 - envelope.sustain) * through;
                if through >= 1.0 {
                    self.level = envelope.sustain;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => self.level = envelope.sustain,
            Stage::Release => {
                let release = envelope.release.max(MIN_RAMP);
                self.stage_at += dt;
                let through = (self.stage_at / release).min(1.0) as f32;
                self.level = self.release_from * (1.0 - through);
                if through >= 1.0 {
                    self.level = 0.0;
                }
            }
        }
    }
}

impl Sampler {
    pub fn new(bank: Arc<Bank>, sample_rate: i32) -> Result<Self, String> {
        if sample_rate <= 0 {
            return Err(format!("a sampler at {sample_rate} Hz"));
        }
        Ok(Sampler {
            bank,
            rate: f64::from(sample_rate),
            voices: Vec::with_capacity(VOICES),
            channels: Default::default(),
        })
    }

    /// The rate this sampler renders at.
    pub fn sample_rate(&self) -> i32 {
        self.rate as i32
    }

    /// Silence everything and forget the channels: what a `play` or a `stop` on a media object means.
    pub fn reset(&mut self) {
        self.voices.clear();
        self.channels = Default::default();
    }

    /// Start a note with the bank and program named outright, for a caller that is not a score.
    pub fn note_on(&mut self, bank: u32, patch: u32, key: u8, velocity: u8) {
        self.start(0, bank, patch, key, velocity);
    }

    /// Start a note on a MIDI channel, which is what the sequencer dispatches: the channel supplies
    /// the program and (for channel 10) the percussion bank, and the note-off has to find it again.
    pub fn note_on_channel(&mut self, channel: u8, key: u8, velocity: u8) {
        let (bank, patch) = self.channel_target(channel);
        self.start(channel, bank, patch, key, velocity);
    }

    /// The bank and program a channel plays.
    fn channel_target(&self, channel: u8) -> (u32, u32) {
        // Channel 10 is percussion by the format's convention, and a handset's MIDI player makes
        // the same substitution: the patch the channel holds is irrelevant there.
        let bank = if channel == DRUM_CHANNEL { 128 } else { 0 };
        (bank, self.channels[usize::from(channel) & 15].program)
    }

    fn start(&mut self, channel: u8, bank: u32, patch: u32, key: u8, velocity: u8) {
        let Some(zone) = self.bank.zone(bank, patch, key, velocity) else {
            return;
        };
        let wave = &self.bank.waves[zone.wave];
        if wave.data.is_empty() {
            return;
        }
        let ratio = 2f64.powf(
            (f64::from(key) - f64::from(zone.unity_note)) / 12.0
                + f64::from(zone.fine_tune) / 1_200.0,
        );
        let step = f64::from(wave.rate) / self.rate * ratio;
        let start = 0usize;
        let end = wave.data.len() - 1;
        let looped = if zone.loop_length > 0 {
            let from = zone.loop_start.min(end) as f64;
            Some((from, (from + zone.loop_length as f64).min(end as f64 + 1.0)))
        } else {
            None
        };
        // DLS units of 0.01 dB, applied as a plain gain rather than through the SoundFont
        // generator's 0.1 dB and the 40% factor the old engine multiplied in.
        let gain = 10f64.powf(-(f64::from(zone.attenuation) / 100.0) / 20.0) as f32;
        let velocity_gain = f32::from(velocity) / 127.0;
        let channel_state = &self.channels[usize::from(channel) & 15];
        let channel_gain = channel_state.volume * channel_state.expression;
        let bend = channel_state.bend;

        let voice = Voice {
            channel,
            held: false,
            wave_rate: wave.rate,
            pitch: ratio,
            base_gain: gain * velocity_gain,
            wave: zone.wave,
            start,
            end,
            looped,
            position: 0.0,
            step: step * 2f64.powf(bend / 12.0),
            gain: gain * velocity_gain * channel_gain,
            stage: Stage::Attack,
            stage_at: 0.0,
            level: 0.0,
            release_from: 0.0,
            envelope: zone.envelope,
            key,
        };
        if self.voices.len() < VOICES {
            self.voices.push(voice);
        } else if let Some(slot) = self.voices.first_mut() {
            *slot = voice;
        }
    }

    /// Let go of a key on a channel, which the sustain pedal can turn into "remember this".
    pub fn note_off(&mut self, channel: u8, key: u8) {
        let sustained = self.channels[usize::from(channel) & 15].sustain;
        for voice in &mut self.voices {
            if voice.channel != channel || voice.key != key || voice.stage == Stage::Release {
                continue;
            }
            if sustained {
                // The pedal is down: remember it, and release when the pedal comes up — which is
                // what a sustain pedal means, and why the voice cannot simply be released here.
                voice.held = true;
            } else {
                voice.begin_release();
            }
        }
    }

    /// Every voice, released; `immediate` silences them without their release, which is `CC120`.
    pub fn note_off_all(&mut self, immediate: bool) {
        for voice in &mut self.voices {
            if voice.stage != Stage::Release {
                voice.begin_release();
            }
            if immediate {
                voice.level = 0.0;
            }
        }
        if immediate {
            self.voices.clear();
        }
    }

    /// One MIDI channel message, as the sequencer hands them over.
    ///
    /// The messages this sampler does not use — aftertouch, and the system messages a score cannot
    /// carry — are ignored deliberately: the platform's player ignores them too, and inventing a
    /// response would be a difference from the device rather than a feature.
    pub fn message(&mut self, channel: u8, command: u8, data1: u8, data2: u8) {
        let index = usize::from(channel) & 15;
        match command & 0xF0 {
            0x80 => self.note_off(channel, data1),
            0x90 => {
                if data2 == 0 {
                    // A note-on at velocity zero is a note-off; every score in the corpus that uses
                    // it means the same thing.
                    self.note_off(channel, data1);
                } else {
                    self.note_on_channel(channel, data1, data2);
                }
            }
            0xA0 | 0xD0 => {}
            0xB0 => match data1 {
                7 => self.channels[index].volume = f32::from(data2) / 127.0,
                11 => self.channels[index].expression = f32::from(data2) / 127.0,
                64 => {
                    self.channels[index].sustain = data2 >= 64;
                    if data2 < 64 {
                        self.lift_pedal(channel);
                    }
                }
                120 => self.note_off_all(true),
                123 => self.note_off_all(false),
                121 => {
                    let program = self.channels[index].program;
                    self.channels[index] = Channel {
                        program,
                        ..Channel::default()
                    };
                    self.retune(channel);
                }
                _ => {}
            },
            0xC0 => self.channels[index].program = u32::from(data1),
            0xE0 => {
                // Fourteen bits, centred at 8192, over the two-semitone default range.
                let value = i32::from(data2) << 7 | i32::from(data1);
                self.channels[index].bend = f64::from(value - 8_192) / 8_192.0 * 2.0;
                self.retune(channel);
            }
            _ => {}
        }
        self.apply_channel_gain(channel);
    }

    /// Let go of everything the pedal was holding on this channel.
    fn lift_pedal(&mut self, channel: u8) {
        for voice in &mut self.voices {
            if voice.channel == channel && voice.held {
                voice.held = false;
                voice.begin_release();
            }
        }
    }

    /// Re-derive the read step of this channel's voices after a bend.
    fn retune(&mut self, channel: u8) {
        let bend = self.channels[usize::from(channel) & 15].bend;
        let factor = 2f64.powf(bend / 12.0);
        let rate = self.rate;
        for voice in &mut self.voices {
            if voice.channel == channel {
                voice.step = f64::from(voice.wave_rate) / rate * voice.pitch * factor;
            }
        }
    }

    /// Push the channel's volume and expression onto the voices that channel is sounding.
    fn apply_channel_gain(&mut self, channel: u8) {
        let state = &self.channels[usize::from(channel) & 15];
        let gain = state.volume * state.expression;
        for voice in &mut self.voices {
            if voice.channel == channel {
                voice.gain = voice.base_gain * gain;
            }
        }
    }

    /// Whether the sampler has a voice on this key, for a report or a test.
    pub fn is_sounding(&self, key: u8) -> bool {
        self.voices.iter().any(|voice| voice.key == key)
    }

    /// Render one block, adding to what is there. Mono into both channels: the platform's samples
    /// are mono, and a bank that carries stereo is downmixed by its reader, not here.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        assert_eq!(left.len(), right.len(), "one frame count both ways");
        let dt = 1.0 / self.rate;
        for voice in &mut self.voices {
            let samples = &self.bank.waves[voice.wave].data;
            for frame in 0..left.len() {
                if voice.stage == Stage::Release && voice.level <= 0.0 {
                    break;
                }
                voice.step_envelope(dt);
                let index = voice.position as usize;
                if index > voice.end {
                    if voice.looped.is_none() {
                        voice.level = 0.0;
                        break;
                    }
                }
                let value = if index + 1 <= voice.end {
                    let frac = (voice.position - index as f64) as f32;
                    samples[index] as f32 * (1.0 - frac) + samples[index + 1] as f32 * frac
                } else {
                    samples[index.min(voice.end)] as f32
                };
                let scaled = value * voice.level * voice.gain / 32_768.0;
                left[frame] += scaled;
                right[frame] += scaled;
                voice.position += voice.step;
                if let Some((from, to)) = voice.looped {
                    if voice.position >= to {
                        voice.position = from + (voice.position - to);
                    }
                }
            }
        }
        // A released voice that has finished goes away, so the pool is not full of silence.
        self.voices
            .retain(|voice| !(voice.stage == Stage::Release && voice.level <= 0.0));
        for channel in [left, right] {
            for sample in channel.iter_mut() {
                *sample = sample.clamp(-1.0, 1.0);
            }
        }
    }

    /// What is sounding, for a test or a report: the keys and how far into their samples they are.
    pub fn sounding(&self) -> impl Iterator<Item = (u8, f64)> + '_ {
        self.voices.iter().map(|voice| (voice.key, voice.position))
    }
}

/// The zone a note would use, for a caller that wants to know before starting one.
pub fn zone_for<'a>(bank: &'a Bank, program: u32, key: u8, velocity: u8) -> Option<&'a Zone> {
    bank.zone(0, program, key, velocity)
}

#[cfg(test)]
#[path = "../test/sampler.rs"]
mod tests;
