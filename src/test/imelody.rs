// The iMelody grammar is the IrDA document, not a device sample: nothing in the sample set carries
// a `.imy`, so these tests pin the rules the specification states (durations as powers of two from
// the beat, the octave prefix, the three styles) rather than a recording. Where a test could be
// about an absolute pitch it asks about a *ratio* instead, so a later correction of the octave base
// changes one constant here and not the whole file.

use super::*;

/// A document with the four fields a parser needs, and whatever melody is handed in.
fn document(melody: &str) -> Vec<u8> {
    format!(
        "BEGIN:IMELODY\r\nVERSION:1.2\r\nFORMAT:CLASS1.0\r\nBEAT:120\r\nMELODY:{melody}\r\nEND:IMELODY\r\n"
    )
    .into_bytes()
}

/// Sign changes, which for a sine over `secs` at `hz` is `2 * hz * secs`.
fn crossings(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|pair| (pair[0] >= 0.0) != (pair[1] >= 0.0))
        .count()
}

/// The estimate of `hz` a run of samples supports, from its zero crossings.
fn pitch_of(samples: &[f32], rate: u32) -> f64 {
    crossings(samples) as f64 * rate as f64 / (2.0 * samples.len() as f64)
}

#[test]
fn a_note_is_a_quarter_of_a_beat_by_default_and_the_beat_sets_its_length() {
    // BEAT 120 is two beats a second, so a 1/4 note is half a second, 4000 samples at 8 kHz.
    let (rate, samples) = decode(&document("c2c2")).expect("a two-note melody");
    assert_eq!(rate, SAMPLE_RATE);
    assert!(
        (samples.len() as i64 - 8000).abs() <= 4,
        "two 0.5s notes: {} samples",
        samples.len()
    );
    // A duration of 1 is twice as long, 4 half as long — the table's powers of two, measured.
    let (_, longer) = decode(&document("c1")).expect("a half note");
    let (_, shorter) = decode(&document("c3")).expect("an eighth note");
    assert!((longer.len() as i64 - 8000).abs() <= 4, "{}", longer.len());
    assert!((shorter.len() as i64 - 2000).abs() <= 4, "{}", shorter.len());
}

#[test]
fn the_octave_is_a_prefix_and_one_step_up_doubles_the_pitch() {
    let (_, low) = decode(&document("*4a2")).expect("A in octave 4");
    let (_, high) = decode(&document("*5a2")).expect("A in octave 5");
    // Skip the fades at both ends: they are 5 ms of a 500 ms note, but a crossing count is a
    // count and the edges should not be part of it.
    let middle = |s: &Vec<f32>| s[200..s.len() - 200].to_vec();
    let low_hz = pitch_of(&middle(&low), SAMPLE_RATE);
    let high_hz = pitch_of(&middle(&high), SAMPLE_RATE);
    assert!(
        (high_hz / low_hz - 2.0).abs() < 0.05,
        "octave 5 over octave 4: {low_hz} -> {high_hz}"
    );
    // The specification's own anchor: `*4` puts `a` at 880 Hz, so the ratio to that number is the
    // one thing here that is allowed to be absolute.
    assert!(
        (low_hz / 880.0 - 1.0).abs() < 0.05,
        "octave 4 a is the 880 Hz the document names, not {low_hz}"
    );
}

#[test]
fn the_three_styles_differ_in_the_gap_after_each_note() {
    let silent = |bytes: &[u8]| {
        let (_, samples) = decode(bytes).expect("a melody");
        samples.iter().filter(|s| **s == 0.0).count()
    };
    // 20:1 leaves a 5% gap, 1:1 leaves half the note silent, and S1 leaves only the fades.
    let natural = silent(&b"BEGIN:IMELODY\r\nBEAT:120\r\nSTYLE:S0\r\nMELODY:c2\r\nEND:IMELODY\r\n"[..]);
    let staccato = silent(&b"BEGIN:IMELODY\r\nBEAT:120\r\nSTYLE:S2\r\nMELODY:c2\r\nEND:IMELODY\r\n"[..]);
    let continuous =
        silent(&b"BEGIN:IMELODY\r\nBEAT:120\r\nSTYLE:S1\r\nMELODY:c2\r\nEND:IMELODY\r\n"[..]);
    assert!(natural > 0, "S0 leaves a gap");
    assert!(
        staccato > natural * 4,
        "S2's gap is a fifth of S0's: {staccato} vs {natural}"
    );
    assert!(
        continuous < natural / 4,
        "S1 has no gap to speak of: {continuous} vs {natural}"
    );
}

#[test]
fn volume_zero_is_silence_and_the_rest_of_the_scale_is_not() {
    let (_, quiet) = decode(&b"BEGIN:IMELODY\r\nVOLUME:V0\r\nMELODY:c2\r\nEND:IMELODY\r\n"[..])
        .expect("a silent melody");
    assert!(quiet.iter().all(|s| *s == 0.0), "V0 is tone-off");

    let (_, loud) = decode(&b"BEGIN:IMELODY\r\nVOLUME:V15\r\nMELODY:c2\r\nEND:IMELODY\r\n"[..])
        .expect("a loud melody");
    assert!(loud.iter().any(|s| s.abs() > 0.5), "V15 is not silence");
}

#[test]
fn a_repeat_block_plays_its_body_again_and_zero_repeats_once() {
    let (_, twice) = decode(&document("(c2@2)")).expect("a repeat of two");
    let (_, plain) = decode(&document("c2c2")).expect("two notes");
    assert_eq!(twice.len(), plain.len());
    // `@0` is the ringer's loop, which this host leaves to the caller: one pass.
    let (_, once) = decode(&document("(c2@0)")).expect("a forever repeat");
    let (_, single) = decode(&document("c2")).expect("one note");
    assert_eq!(once.len(), single.len());
}

#[test]
fn the_handset_commands_are_not_notes_and_do_not_eat_the_note_after_them() {
    // Every command starts with a letter a note or a volume also uses (`b` in `backon`, `l` in
    // `ledon`, `v` in `vibeon`). Read as notes, `vibeonc2` would either gain samples or fail on the
    // letters; the test is the length, which is the rest's and the note's alone.
    let (_, commands_around_a_rest) =
        decode(&document("vibeonr2vibeoffledonledoffbackonbackoff")).expect("commands and a rest");
    assert!(
        commands_around_a_rest.iter().all(|s| *s == 0.0),
        "a rest is silent whatever the handset was told to do"
    );
    assert_eq!(
        commands_around_a_rest.len(),
        4_000,
        "and it is still half a second at BEAT 120"
    );

    let (_, commands_around_a_note) = decode(&document("vibeonc2vibeoff")).expect("a note");
    assert_eq!(commands_around_a_note.len(), 4_000);
    assert!(
        commands_around_a_note.iter().any(|s| s.abs() > 0.1),
        "the note between the commands is still a note"
    );
}

#[test]
fn a_document_this_host_cannot_read_says_why() {
    let cases: &[(&str, &str)] = &[
        (
            "BEGIN:IMELODY\r\nMELODY:c2\r\n",
            "no END:IMELODY line",
        ),
        (
            "BEGIN:IMELODY\r\nFORMAT:CLASS2.0\r\nMELODY:c2\r\nEND:IMELODY\r\n",
            "CLASS2.0",
        ),
        (
            "BEGIN:IMELODY\r\nMELODY:c2*9c\r\nEND:IMELODY\r\n",
            "octave *9",
        ),
        (
            "BEGIN:IMELODY\r\nMELODY:c2z2\r\nEND:IMELODY\r\n",
            "not part of a melody",
        ),
        (
            "BEGIN:IMELODY\r\nMELODY:(c2@2\r\nEND:IMELODY\r\n",
            "must close with )",
        ),
    ];
    for (text, expected) in cases {
        let error = decode(text.as_bytes()).err().unwrap_or_default();
        assert!(
            error.contains(expected),
            "{text:?} should have said {expected:?}, said {error:?}"
        );
    }
}

#[test]
fn the_sniffer_recognises_the_marker_and_nothing_else() {
    assert!(looks_like(
        b"BEGIN:IMELODY\r\nVERSION:1.2\r\nEND:IMELODY\r\n"
    ));
    // A byte-order mark and leading whitespace are what a file out of a messaging stack looks like.
    assert!(looks_like(b"\xef\xbb\xbf  begin:imelody\r\n"));
    assert!(!looks_like(b"MThd\x00\x00\x00\x06"));
    assert!(!looks_like(b"BEGIN:IMELOD"));
    assert!(!looks_like(b""));
}
