// The audio path, measured rather than argued about.
//
// `cargo test --lib --release -- --ignored --nocapture audio_bench`
//
// This is an `#[ignore]`d test and not a `benches/` file for one reason: a bench is a separate
// crate and can only reach the public API, while everything worth timing here — `Mixer::live`,
// `assign_source`, `render_into`, the private `PcmSource` — is inside `audio::out` on purpose. The
// alternative was widening the public surface of the audio module to let a measurement in, which is
// the tail wagging the dog. The tree already measures interpreter throughput this way (the ignored
// assertions under `src/test/cpu/`).
//
// What each number is for:
//
// - **pcm 1x** — eight voices whose source rate equals the mixer's. This is what almost every pack
//   does, and the number a "copy the block instead of interpolating it" fast path has to improve.
// - **pcm resampled** — the same eight voices at 8 kHz, so every sample goes through the fractional
//   read. The gap between this and `pcm 1x` is exactly what pre-resampling to the mixer rate at load
//   time would remove (plan item 3).
// - **speed 2x** — the tape path: render the source, then interpolate the whole block again. It is
//   the most expensive branch in `render_into`, and the one a `--speed` run pays for.
// - **command drain** — one `mpsc::Sender::send` plus one `try_recv`, which is what every `Play`,
//   `Pcm` and `Volume` costs the audio callback today: an allocation on the calling thread and a
//   free inside the callback. Plan item 1 is to make that number zero allocations, so this is its
//   baseline.
//
// Nothing here asserts a threshold. A number that fails on a slow machine is a flaky test, and this
// file exists to be read, not to gate a merge.

use super::*;
use std::time::Instant;

const RATE: i32 = 44_100;
const SECS: usize = 10;
const FRAMES: usize = RATE as usize * SECS;
const CHUNK: usize = 1024;

fn built_in_font() -> Arc<SoundFont> {
    Arc::new(
        SoundFont::new(&mut Cursor::new(crate::audio::soundbank::image()))
            .expect("the built-in bank parses"),
    )
}

fn mixer() -> Mixer {
    // The receiver is dropped on the spot: `drain` finds a closed channel and stops, which is the
    // offline shape. Nothing below sends a command.
    let (_tx, rx) = crate::audio::ring::channel(crate::audio::ring::CAPACITY);
    Mixer::live_reference(rx, RATE, &built_in_font()).expect("a mixer")
}

fn buffer(rate: u32, seconds: f64) -> PcmSource {
    let len = (f64::from(rate) * seconds) as usize + 1;
    // A quiet sine rather than zeros: a zero buffer is the one case where a resampler can be right
    // by accident (every read returns the same value), and this is a measurement of arithmetic.
    let samples: Vec<f32> = (0..len)
        .map(|i| (i as f32 * 0.01).sin() * 0.1)
        .collect();
    PcmSource::Buffer {
        samples: Arc::new(samples),
        at: 0.0,
        rate,
        stop: -1.0,
        reverse: false,
    }
}

/// Render `SECS` seconds with `voices` sources, and report nanoseconds per sample per voice.
///
/// Best of three. A single pass on a machine that is also running an editor and a browser moves by
/// tens of percent between runs, which is wider than most of the differences this file is here to
/// show; the minimum is the number the code costs when nothing else is happening.
fn time_path(name: &str, source_rate: u32, speed: f64, voices: u32) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..3 {
        best = best.min(time_path_once(source_rate, speed, voices));
    }
    let ns = best;
    let elapsed = ns * FRAMES as f64 * f64::from(voices) / 1e9;
    println!(
        "  {name:<26} {:>9.1?} for {SECS}s of audio  ->  {ns:6.1} ns/sample/voice   (x{:.0} realtime)",
        std::time::Duration::from_secs_f64(elapsed),
        SECS as f64 / elapsed
    );
    ns
}

fn time_path_once(source_rate: u32, speed: f64, voices: u32) -> f64 {
    let mut mixer = mixer();
    mixer.speed = speed;
    for voice in 1..=voices {
        mixer.assign_source(voice, buffer(source_rate, 12.0));
    }
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];

    // A warm-up pass so the first render's page faults and branch-predictor cold start are not
    // part of the number. It runs the same code once through from the top.
    for voice in 1..=voices {
        mixer.assign_source(voice, buffer(source_rate, 1.0));
    }
    mixer.render_into(&mut left, &mut right);

    for voice in 1..=voices {
        mixer.assign_source(voice, buffer(source_rate, 12.0));
    }

    let start = Instant::now();
    let mut done = 0;
    while done < FRAMES {
        let n = (FRAMES - done).min(CHUNK);
        mixer.render_into(&mut left[..n], &mut right[..n]);
        done += n;
    }
    let elapsed = start.elapsed();
    elapsed.as_secs_f64() * 1e9 / FRAMES as f64 / f64::from(voices)
}

/// What plan item 2 is aiming at: the same eight voices, but a block copied instead of read through
/// the interpolator. This is not a path the host has — it is the ceiling the 1x fast path would
/// reach, measured over the same frame count and the same destination buffers so the number is
/// comparable with [`time_path`]'s.
fn block_copy_ceiling() {
    // Eight *different* sources, cycled per voice: one shared buffer copied eight times is a thing a
    // compiler may hoist, and a number produced by a loop that stopped running is worse than none.
    let sources: Vec<Vec<f32>> = (0..VOICES)
        .map(|voice| {
            let phase = 0.01 + voice as f32 * 0.001;
            (0..FRAMES + CHUNK).map(|i| (i as f32 * phase).sin()).collect()
        })
        .collect();
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];
    let start = Instant::now();
    let mut done = 0;
    while done < FRAMES {
        let n = (FRAMES - done).min(CHUNK);
        for voice in 0..VOICES {
            let src = &sources[voice][done..done + n];
            left[..n].copy_from_slice(src);
            right[..n].copy_from_slice(src);
            std::hint::black_box((&left, &right));
        }
        done += n;
    }
    let elapsed = start.elapsed();
    println!(
        "  {:<26} {:>9.1?} for {SECS}s of audio  ->  {:6.1} ns/sample/voice   (the 1x target)",
        "block copy (8 voices)",
        elapsed,
        elapsed.as_secs_f64() * 1e9 / FRAMES as f64 / VOICES as f64
    );
}

/// What a MIDI voice costs, measured on the sequencer the mixer drives rather than through the
/// mixer, because a `Mixer` voice needs a `Runtime` to resolve a clip from and the arithmetic is the
/// same either way.
///
/// This is the number that decides whether the audio path is worth optimising at all: a pack's
/// background music is one of these for minutes at a time, and rustysynth runs a full software
/// synthesizer per voice — oscillators, envelopes and a filter per sample — where the PCM path is a
/// table read and a multiply.
/// The same score through this host's sampler, which is the default engine now.
///
/// Same clip, same block size, same frame count: the only difference is which engine the sequencer
/// holds, so the two numbers are comparable without a caveat.
fn sampler_ceiling() {
    let bank = Arc::new(
        crate::audio::sf2::parse(crate::audio::soundbank::image()).expect("the bank parses"),
    );
    let clip = Arc::new(
        Clip::parse(&crate::audio::one_note_midi()).expect("the one-note score parses"),
    );
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];

    for pass in 0..3 {
        let engine = crate::audio::engine::sampled(Arc::clone(&bank), RATE)
            .expect("a sampler engine");
        let mut sequencer = Sequencer::new(engine);
        sequencer.play(&clip);
        let start = Instant::now();
        let mut done = 0;
        while done < FRAMES {
            let n = (FRAMES - done).min(CHUNK);
            sequencer.render(&mut left[..n], &mut right[..n]);
            done += n;
        }
        let elapsed = start.elapsed();
        if pass == 0 {
            println!(
                "  {:<26} {:>9.1?} for {SECS}s of audio  ->  {:6.1} ns/sample   (x{:.0} realtime, one voice)",
                "midi (sampler, 1 voice)",
                elapsed,
                elapsed.as_secs_f64() * 1e9 / FRAMES as f64,
                SECS as f64 / elapsed.as_secs_f64()
            );
        }
    }
}

/// The streamed path, which is what a long clip uses: the same 1x read, through a window and a
/// decoder instead of a `Vec`, to see what the window costs.
fn streamed_pcm() {
    let samples: Vec<f32> = (0..FRAMES).map(|i| ((i % 256) as f32 - 128.0) / 128.0).collect();
    let decoded = crate::audio::media_decode::Decoded {
        rate: RATE as u32,
        samples,
        dropped: 0,
        chained: false,
    };
    let mut source = PcmSource::stream(
        Box::new(Inline::new(Box::new(crate::audio::decode::Whole::new(decoded)))),
        RATE as u32,
    );
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];
    let start = Instant::now();
    let mut done = 0;
    while done < FRAMES {
        let n = (FRAMES - done).min(CHUNK);
        if !source.copy_run(&mut left[..n]) {
            for i in 0..n {
                left[i] = source.next(1.0);
            }
        }
        right[..n].copy_from_slice(&left[..n]);
        done += n;
    }
    let elapsed = start.elapsed();
    println!(
        "  {:<26} {:>9.1?} for {SECS}s of audio  ->  {:6.2} ns/sample/voice   (x{:.0} realtime)",
        "pcm 1x (streamed)",
        elapsed,
        elapsed.as_secs_f64() * 1e9 / FRAMES as f64,
        SECS as f64 / elapsed.as_secs_f64()
    );
}

fn midi_ceiling() {
    let font = built_in_font();
    let settings = SynthesizerSettings::new(RATE);
    let clip = Arc::new(
        Clip::parse(&crate::audio::one_note_midi()).expect("the one-note score parses"),
    );
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];

    for pass in 0..3 {
        let mut sequencer =
            Sequencer::new(Box::new(crate::audio::engine::Rustysynth::adopt(
                Synthesizer::new(&font, &settings).expect("a synthesizer"),
            )));
        sequencer.play(&clip);
        let start = Instant::now();
        let mut done = 0;
        while done < FRAMES {
            let n = (FRAMES - done).min(CHUNK);
            sequencer.render(&mut left[..n], &mut right[..n]);
            done += n;
        }
        let elapsed = start.elapsed();
        if pass == 0 {
            println!(
                "  {:<26} {:>9.1?} for {SECS}s of audio  ->  {:6.1} ns/sample   (x{:.0} realtime, one voice)",
                "midi (rustysynth, 1 voice)",
                elapsed,
                elapsed.as_secs_f64() * 1e9 / FRAMES as f64,
                SECS as f64 / elapsed.as_secs_f64()
            );
        }
    }
}

/// What moving the resample out of the mixer costs: one pass over the clip, at play time.
///
/// Worth having next to the seven nanoseconds it saves per sample, because the two are paid at
/// different times: this is a loop over a whole clip when a sound starts, that is a per-sample tax
/// for as long as it plays.
fn conversion_cost() {
    let speaker = Speaker::without_device(RATE, None).expect("an offline speaker");
    let source: Arc<Vec<f32>> = Arc::new((0..(8_000 * SECS)).map(|i| (i as f32 * 0.01).sin()).collect());
    let start = Instant::now();
    let (converted, rate) = speaker.at_mixer_rate(Arc::clone(&source), 8_000);
    let elapsed = start.elapsed();
    println!(
        "  {:<26} {:>9.2?} for {SECS}s of 8 kHz audio  ->  {} samples at {rate} Hz",
        "conversion (one pass)",
        elapsed,
        converted.len()
    );
}

#[test]
#[ignore = "a measurement: run with --ignored --nocapture --release"]
fn audio_bench() {
    println!("\naudio path, {RATE} Hz, {SECS}s per scenario, {VOICES} slots");
    let same = time_path("pcm 1x (44.1k -> 44.1k)", 44_100, 1.0, 8);
    let resampled = time_path("pcm resampled (8k -> 44.1k)", 8_000, 1.0, 8);
    let tape = time_path("pcm 1x, speed 2.0", 44_100, 2.0, 8);
    println!(
        "  -> resampling costs {:.1}x the 1x path; speed 2.0 costs {:.1}x",
        resampled / same,
        tape / same
    );
    block_copy_ceiling();
    conversion_cost();
    streamed_pcm();
    midi_ceiling();
    sampler_ceiling();

    // The callback's command path, both halves: the queue the mixer uses now (a slot write and a
    // slot read, no allocator) and the std `mpsc` pair it replaced, where `send` allocates a node
    // and `try_recv` frees it *inside* the callback. The second number is here to be compared
    // against, not used.
    const COMMANDS: usize = 200_000;
    let (tx, rx) = crate::audio::ring::channel::<Command>(crate::audio::ring::CAPACITY);
    let start = Instant::now();
    for _ in 0..COMMANDS {
        let _ = tx.push(Command::Volume { voice: 1, volume: 100 });
        if let Some(command) = rx.pop() {
            std::hint::black_box(&command);
        }
    }
    let elapsed = start.elapsed();
    println!(
        "  {:<26} {:>9.1?} for {COMMANDS} commands  ->  {:.0} ns/command (no allocation)",
        "command drain (ring)",
        elapsed,
        elapsed.as_secs_f64() * 1e9 / COMMANDS as f64
    );

    let (tx, rx) = mpsc::channel::<Command>();
    let start = Instant::now();
    for _ in 0..COMMANDS {
        let _ = tx.send(Command::Volume { voice: 1, volume: 100 });
        if let Ok(command) = rx.try_recv() {
            std::hint::black_box(&command);
        }
    }
    let elapsed = start.elapsed();
    println!(
        "  {:<26} {:>9.1?} for {COMMANDS} commands  ->  {:.0} ns/command (one alloc + one free)",
        "command drain (mpsc, was)",
        elapsed,
        elapsed.as_secs_f64() * 1e9 / COMMANDS as f64
    );
}
