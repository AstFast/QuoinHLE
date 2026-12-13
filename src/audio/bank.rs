//! A bank of sampled instruments: what a DLS file says, what a SoundFont says, what the built-in
//! tone tables are, and what the sampler plays.
//!
//! The three sources disagree about everything except the shape, and the shape is the whole point of
//! this file: one instrument list, each instrument holding regions, each region a key and velocity
//! window over one wave with its own pitch, tuning, attenuation and loop. `dls.rs` produces it from a
//! DLS container. A SoundFont reader will produce it from `.sf2`. `soundbank.rs` can hand back the
//! tables it generates instead of building a file. `sampler.rs` plays it without knowing which of the
//! three it came from.
//!
//! Why this rather than staying on `rustysynth`'s `SoundFont`: that type owns both the parsing *and*
//! the synthesis, and its region accessors are `pub(crate)` — a voice built outside it cannot ask
//! "which sample does this key play". Owning the bank type is what makes a synthesiser we control
//! possible at all, and it is also what makes DLS and SF2 one path instead of two.

/// One decoded wave: mono, 16-bit, at the rate the container declares.
pub struct Wave {
    pub data: Vec<i16>,
    pub rate: u32,
}

/// A note's volume over time: attack, hold, decay, sustain, release.
///
/// Times are seconds from the moment the stage begins, the way a SoundFont's timecents and DLS's
/// articulation times both resolve to; the sustain is a gain in 0.0..=1.0, applied on top of the
/// zone's own attenuation. The defaults are "no shape at all" — instant on, full level, a short
/// release — because a region that says nothing about its envelope should sound like a sample, not
/// like a guess at what its author would have wanted.
#[derive(Clone, Copy)]
pub struct Envelope {
    pub attack: f64,
    pub hold: f64,
    pub decay: f64,
    pub sustain: f32,
    pub release: f64,
}

impl Default for Envelope {
    fn default() -> Self {
        Envelope {
            attack: 0.0,
            hold: 0.0,
            decay: 0.0,
            sustain: 1.0,
            // Long enough to stop a click, short enough that a stolen voice is free at once.
            release: 0.005,
        }
    }
}

/// One region: a key and velocity window over one wave.
///
/// The sample parameters live here rather than on the wave because that is where DLS puts them: two
/// regions may play one wave at two pitches, and a SoundFont says the same thing by giving each zone
/// its own sample header pointing into the shared `smpl` array.
pub struct Zone {
    pub key_low: u8,
    pub key_high: u8,
    pub vel_low: u8,
    pub vel_high: u8,
    /// The key at which the wave plays at its own rate.
    pub unity_note: u8,
    /// Cents, added to the unity note's pitch.
    pub fine_tune: i16,
    /// The bank's own attenuation in 0.01 dB units (DLS's spelling; a SoundFont reader converts).
    pub attenuation: i32,
    /// Index into [`Bank::waves`].
    pub wave: usize,
    /// Loop start in frames from the wave's first sample.
    pub loop_start: usize,
    /// Loop length in frames; zero for a one-shot.
    pub loop_length: usize,
    pub envelope: Envelope,
}

pub struct Instrument {
    pub name: String,
    /// The MIDI bank: 0 for melodic, 128 for percussion (the sampler's own convention, not DLS's).
    pub bank: u32,
    /// The MIDI program.
    pub patch: u32,
    pub zones: Vec<Zone>,
}

pub struct Bank {
    pub waves: Vec<Wave>,
    pub instruments: Vec<Instrument>,
}

impl Bank {
    /// The region that answers a note, or `None` when the bank has nothing for it.
    ///
    /// A linear walk over the instruments, then over their zones. That is honest for a handset bank
    /// — the largest one measured here has a handful of instruments — and it is the shape a
    /// per-preset key table can replace without changing the caller.
    pub fn zone(&self, bank: u32, patch: u32, key: u8, velocity: u8) -> Option<&Zone> {
        self.instruments
            .iter()
            .filter(|instrument| instrument.bank == bank && instrument.patch == patch)
            .flat_map(|instrument| instrument.zones.iter())
            .find(|zone| {
                zone.key_low <= key
                    && key <= zone.key_high
                    && zone.vel_low <= velocity
                    && velocity <= zone.vel_high
            })
    }

    /// The number of instruments, for a report.
    pub fn len(&self) -> usize {
        self.instruments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instruments.is_empty()
    }
}

#[cfg(test)]
#[path = "../test/bank.rs"]
mod tests;
