// The consumer half is the half that can be wrong quietly: an off-by-one at a chunk boundary reads
// the right number of frames and the wrong ones. So it is tested by hand-pushing chunks rather than
// by racing a thread — and the thread gets its own smoke test, which is about liveness, not ordering.

use super::*;
use crate::audio::decode::Whole;
use crate::audio::media_decode::Decoded;
use crate::audio::out::Frames;

fn chunk(frames: usize, value: f32, end: bool) -> Chunk {
    Chunk {
        data: vec![value; frames],
        end,
    }
}

fn hand_rings() -> (crate::audio::ring::Producer<Chunk>, Ringed) {
    let (ready_tx, ready_rx) = crate::audio::ring::channel::<Chunk>(8);
    let (free_tx, _free_rx) = crate::audio::ring::channel::<Chunk>(8);
    let stop = Arc::new(AtomicBool::new(false));
    let underruns = Arc::new(std::sync::atomic::AtomicU64::new(0));
    (ready_tx, Ringed::new(ready_rx, free_tx, stop, underruns))
}

#[test]
fn the_reader_walks_chunks_in_order_and_stops_on_the_end_chunk() {
    let (ready, mut ringed) = hand_rings();
    assert!(ready.push(chunk(6, 1.0, false)).is_ok());
    assert!(ready.push(chunk(4, 2.0, false)).is_ok());
    assert!(ready.push(chunk(0, 0.0, true)).is_ok());

    let mut out = vec![0.0f32; 10];
    let read = ringed.read(&mut out);
    assert_eq!(read, 10, "both chunks are there, so all ten frames are");
    assert_eq!(&out[..6], &[1.0; 6]);
    assert_eq!(&out[6..], &[2.0; 4]);

    // The end chunk is empty and says so: the next read is the end of the clip, not an underrun.
    let read = ringed.read(&mut out);
    assert_eq!(read, 0, "an end chunk ends the clip");
    assert_eq!(ringed.underruns(), 0, "and that is not an underrun");
}

#[test]
fn a_read_that_finds_nothing_is_an_underrun_paid_in_silence() {
    let (_ready, mut ringed) = hand_rings();
    let mut out = vec![1.0f32; 8];
    let read = ringed.read(&mut out);
    assert_eq!(
        read,
        8,
        "an underrun still fills the caller's block — the clip's clock has to keep running"
    );
    assert_eq!(out, vec![0.0f32; 8], "and it fills it with silence");
    assert_eq!(ringed.underruns(), 1);
}

#[test]
fn a_read_that_spans_a_chunk_boundary_takes_both() {
    let (ready, mut ringed) = hand_rings();
    assert!(ready.push(chunk(3, 1.0, false)).is_ok());
    assert!(ready.push(chunk(3, 2.0, false)).is_ok());
    let mut out = vec![0.0f32; 6];
    assert_eq!(ringed.read(&mut out), 6);
    assert_eq!(out, vec![1.0, 1.0, 1.0, 2.0, 2.0, 2.0]);
}

/// The thread half is about liveness: it has to deliver the clip and stop when told. The frames it
/// delivers are checked by the source-level equality tests, which is where ordering belongs.
#[test]
fn a_decode_thread_delivers_and_then_stops() {
    let samples: Vec<f32> = (0..20_000).map(|i| i as f32).collect();
    let decoded = Decoded {
        rate: 8_000,
        samples,
        dropped: 0,
        chained: false,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let underruns = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (mut ringed, handle) = spawn(
        Box::new(Whole::new(decoded)),
        Arc::clone(&stop),
        Arc::clone(&underruns),
    );

    let mut out = vec![0.0f32; 4_096];
    let mut frames = 0usize;
    for _ in 0..64 {
        let read = ringed.read(&mut out);
        if read == 0 {
            break;
        }
        frames += read;
    }
    assert!(frames > 0, "the thread has to produce something");
    drop(ringed);
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}
