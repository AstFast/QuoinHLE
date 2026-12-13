//! A decoder on its own thread, and the ring the mixer reads it through.
//!
//! The device callback cannot decode: a Symphonia pass over a block is milliseconds, and a callback
//! that misses its deadline is a dropout, not a delay. So a long clip is decoded ahead of the play
//! position, in blocks of a thousand and twenty-four frames, and the mixer reads whole blocks.
//!
//! Three rules make it safe, and each has a cost that is stated where it is paid:
//!
//! - **Underrun is silence, not a repeat.** When the ring is empty the mixer is handed zeros and the
//!   clip's clock keeps running. Repeating the last block instead — the cheaper mistake — is a
//!   low-frequency buzz, which sounds like a broken decoder rather than like a late one.
//! - **The thread always ends with an end chunk.** A decoder that fails, or a clip that runs out,
//!   says so with an empty chunk marked `end`, so the mixer can tell "finished" from "not ready yet".
//!   The one case with no end chunk is the stop flag, which is the mixer telling itself to stop.
//! - **Buffers are recycled, not allocated.** Every chunk the mixer finishes with goes back on the
//!   free ring and is filled again, so a streamed clip costs a fixed 32 KB whether it is ten seconds
//!   or ten minutes long.

use crate::audio::decode::Decoder;
use crate::audio::out::Frames;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

/// Frames in one chunk: small enough to keep the ring's latency under a block, large enough that the
/// per-chunk cost disappears.
const CHUNK: usize = 1_024;

/// Chunks in flight, which is where the latency comes from: eight of them is about 190 ms at 44.1 kHz,
/// and it is also the most a decoder thread is allowed to run ahead of the callback.
const DEPTH: usize = 8;

/// One block of frames, with the two states the mixer has to tell apart.
pub(crate) struct Chunk {
    pub data: Vec<f32>,
    /// The decoder said this is the end; `data` may still hold the last frames.
    pub end: bool,
}

impl Chunk {
    fn empty() -> Self {
        Chunk {
            data: Vec::with_capacity(CHUNK),
            end: false,
        }
    }
}

/// The mixer's end of a streamed decode.
pub(crate) struct Ringed {
    ready: crate::audio::ring::Consumer<Chunk>,
    free: crate::audio::ring::Producer<Chunk>,
    current: Vec<f32>,
    at: usize,
    /// The end chunk has been read and drained.
    finished: bool,
    stop: Arc<AtomicBool>,
    /// Shared with the speaker, because the count reaches a report and this runs on the audio thread.
    underruns: Arc<std::sync::atomic::AtomicU64>,
}

impl Ringed {
    pub(crate) fn new(
        ready: crate::audio::ring::Consumer<Chunk>,
        free: crate::audio::ring::Producer<Chunk>,
        stop: Arc<AtomicBool>,
        underruns: Arc<std::sync::atomic::AtomicU64>,
    ) -> Self {
        Ringed {
            ready,
            free,
            current: Vec::new(),
            at: 0,
            finished: false,
            stop,
            underruns,
        }
    }

    /// How many times the mixer asked and the decoder had not got there yet.
    pub(crate) fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    /// Recycle the block that is spent and take the next one, if there is one.
    fn advance(&mut self) -> bool {
        if !self.current.is_empty() {
            let spent = std::mem::take(&mut self.current);
            // The buffer goes back whether or not the ring has room: dropping it would allocate a
            // new one per block, which is the thing chunks exist to avoid.
            let _ = self.free.push(Chunk {
                data: spent,
                end: false,
            });
            self.at = 0;
        }
        match self.ready.pop() {
            Some(next) => {
                self.current = next.data;
                self.at = 0;
                self.finished = next.end && self.current.is_empty();
                true
            }
            None => {
                if self.stop.load(Ordering::Relaxed) {
                    self.finished = true;
                }
                false
            }
        }
    }
}

impl Frames for Ringed {
    fn read(&mut self, out: &mut [f32]) -> usize {
        let mut filled = 0;
        while filled < out.len() {
            if self.at < self.current.len() {
                let take = (self.current.len() - self.at).min(out.len() - filled);
                out[filled..filled + take]
                    .copy_from_slice(&self.current[self.at..self.at + take]);
                self.at += take;
                filled += take;
                continue;
            }
            if self.finished {
                break;
            }
            if !self.advance() && self.finished {
                break;
            }
            if !self.finished && self.at >= self.current.len() && filled < out.len() {
                // Nothing arrived and the clip is not over: an underrun, paid in silence rather than
                // in a repeated block.
                self.underruns.fetch_add(1, Ordering::Relaxed);
                for sample in &mut out[filled..] {
                    *sample = 0.0;
                }
                return out.len();
            }
        }
        filled
    }
}

impl Drop for Ringed {
    fn drop(&mut self) {
        // The mixer dropped the source: the thread has to go with it, or a stopped clip decodes on.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Start decoding a clip on its own thread, and hand back the ring that reads it.
pub(crate) fn spawn(
    mut decoder: Box<dyn Decoder>,
    stop: Arc<AtomicBool>,
    underruns: Arc<std::sync::atomic::AtomicU64>,
) -> (Ringed, JoinHandle<()>) {
    let (ready_tx, ready_rx) = crate::audio::ring::channel::<Chunk>(DEPTH);
    let (free_tx, free_rx) = crate::audio::ring::channel::<Chunk>(DEPTH);
    for _ in 0..DEPTH {
        let _ = free_tx.push(Chunk::empty());
    }
    let thread_stop = Arc::clone(&stop);
    let handle = thread::Builder::new()
        .name("quoin-audio-decode".to_string())
        .spawn(move || loop {
            if thread_stop.load(Ordering::Relaxed) {
                return;
            }
            let mut chunk = match free_rx.pop() {
                Some(chunk) => chunk,
                None => Chunk::empty(),
            };
            chunk.data.resize(CHUNK, 0.0);
            let read = match decoder.read(&mut chunk.data) {
                Ok(read) => read,
                // A decoder that fails ends the clip the same way a short one does: the mixer has to
                // hear "finished", not wait for frames that will never come.
                Err(_) => 0,
            };
            chunk.data.truncate(read);
            chunk.end = read == 0;
            let end = chunk.end;
            let mut held = chunk;
            loop {
                match ready_tx.push(held) {
                    Ok(()) => break,
                    Err(back) => {
                        held = back;
                        if thread_stop.load(Ordering::Relaxed) {
                            return;
                        }
                        // The mixer is a block behind; a millisecond is shorter than one block and
                        // long enough not to spin a core waiting for it.
                        thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            }
            if end {
                return;
            }
        })
        .expect("a decode thread");
    (Ringed::new(ready_rx, free_tx, stop, underruns), handle)
}

#[cfg(test)]
#[path = "../test/stream.rs"]
mod tests;
