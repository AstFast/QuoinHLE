//! What a sequencer needs from a synthesiser, in one trait: the seam the engine swap turns on.
//!
//! `Sequencer` was written against `rustysynth::Synthesizer` directly, and reading what it actually
//! uses leaves six things — reset, the block size it schedules events on, the sample rate it advances
//! time by, a way to end every note, one channel message, and a block of samples. Everything else
//! about a sequencer (the event index, the media window, a reversed score, the key shift a tune
//! applies, the speed factor) is its own and does not belong to an engine at all.
//!
//! So the trait is those six, and the two implementations are the old engine and this host's own
//! sampler. The point of the seam is that the swap can be made in two commits: this one, where
//! `Sequencer` holds a `Box<dyn VoiceEngine>` and still gets a `rustysynth` one — no behaviour change
//! anywhere — and the next, where a `Sampler` is handed over instead.
//!
//! `Send` is part of the trait because a `Sequencer` lives in a `Voice`, a `Mixer` owns the voices,
//! and the mixer crosses into the device callback's thread.

use crate::audio::bank::Bank;
use crate::audio::sampler::Sampler;
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use std::sync::Arc;

pub(crate) trait VoiceEngine: Send {
    /// Silence everything, discarding whatever was playing.
    fn reset(&mut self);

    /// How often the sequencer is allowed to dispatch events, in frames.
    fn block_size(&self) -> usize;

    fn sample_rate(&self) -> i32;

    /// End every sounding note. `immediate` silences them without their release.
    fn note_off_all(&mut self, immediate: bool);

    /// One MIDI channel message, already stripped of its channel bits by the caller's `command`.
    fn message(&mut self, channel: u8, command: u8, data1: u8, data2: u8);

    /// Render one block, adding to what is there.
    fn render(&mut self, left: &mut [f32], right: &mut [f32]);
}

/// The engine this host used before it had one: `rustysynth`, kept as the reference implementation
/// for the A/B comparison and for the feature that can still be switched back to it.
pub(crate) struct Rustysynth {
    inner: Synthesizer,
}

impl Rustysynth {
    /// Take a synthesizer that was built elsewhere — the mixer builds them per voice slot, and the
    /// bank-rebind path builds one on the audio thread.
    pub(crate) fn adopt(inner: Synthesizer) -> Self {
        Rustysynth { inner }
    }

    pub(crate) fn new(font: &Arc<SoundFont>, sample_rate: i32) -> Result<Self, String> {
        let settings = SynthesizerSettings::new(sample_rate);
        let inner = Synthesizer::new(font, &settings)
            .map_err(|error| format!("cannot build a synthesizer: {error}"))?;
        Ok(Rustysynth { inner })
    }
}

impl VoiceEngine for Rustysynth {
    fn reset(&mut self) {
        self.inner.reset();
    }

    fn block_size(&self) -> usize {
        self.inner.get_block_size()
    }

    fn sample_rate(&self) -> i32 {
        self.inner.get_sample_rate()
    }

    fn note_off_all(&mut self, immediate: bool) {
        self.inner.note_off_all(immediate);
    }

    fn message(&mut self, channel: u8, command: u8, data1: u8, data2: u8) {
        self.inner.process_midi_message(
            i32::from(channel),
            i32::from(command),
            i32::from(data1),
            i32::from(data2),
        );
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.inner.render(left, right);
    }
}

/// The bank sampler, as an engine.
///
/// Its block size is fixed at 64 rather than being whatever the sampler feels like: the sequencer
/// schedules events per block, and a different granularity would move every note by up to a block —
/// which is a timing change the tests would report as a pitch or length difference, not as a block.
impl VoiceEngine for Sampler {
    fn reset(&mut self) {
        self.reset();
    }

    fn block_size(&self) -> usize {
        64
    }

    fn sample_rate(&self) -> i32 {
        Sampler::sample_rate(self)
    }

    fn note_off_all(&mut self, immediate: bool) {
        Sampler::note_off_all(self, immediate);
    }

    fn message(&mut self, channel: u8, command: u8, data1: u8, data2: u8) {
        Sampler::message(self, channel, command, data1, data2);
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        Sampler::render(self, left, right);
    }
}

/// A sampler over a bank, as a boxed engine.
pub(crate) fn sampled(bank: Arc<Bank>, sample_rate: i32) -> Result<Box<dyn VoiceEngine>, String> {
    Ok(Box::new(Sampler::new(bank, sample_rate)?))
}
