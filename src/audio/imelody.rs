//! iMelody (`.imy`): the ringtone text format, turned into samples.
//!
//! The grammar here is IrDA's *iMelody* specification, version 1.2, and every rule that is not
//! obvious is quoted beside the line that implements it — this file is the one place in the tree
//! where the format had no device sample to measure against, so the document is the evidence.
//!
//! What the specification fixes, and what this file therefore does not choose:
//!
//! - **Octave is a prefix, not a suffix.** `*n` sets the octave for every note after it, `n` in
//!   0..=8, and the default is `*4`, where an `a` is 880 Hz. The prefix scales the frequency by
//!   `2^n` from that base, so `*0` is 55 Hz and `*8` is 14080 Hz.
//! - **Duration is a digit after the note**, 0..=5, and the values are full, 1/2, 1/4, 1/8, 1/16
//!   and 1/32 of a note. The specification's own worked example — "a bpm of 63 gives a length of a
//!   1/4 note as 0.95 sec" — is what makes a 1/4 note exactly `60 / BEAT` seconds, and every other
//!   value a power of two from it. A note with no digit is a 1/4 note.
//! - **A dot lengthens**: `.` is a dotted note (×3/2), `;` a double-dotted one (×7/4) and `:`
//!   two-thirds length. Those are the three symbols the grammar table lists.
//! - **`BEAT` is 25..=900 bpm, default 120; `VOLUME` is `V0`..`V15`, default `V7`; `STYLE` is `S0`
//!   (a 20:1 note-to-rest ratio, the default), `S1` (continuous) or `S2` (staccato, 1:1).**
//! - **`vibeon`, `vibeoff`, `ledon`, `ledoff`, `backon` and `backoff` are commands to the handset,
//!   not to its tone generator.** They are parsed and dropped: this host has no vibrator and no
//!   backlight on the audio path, and pretending one of them is a note would be a sound the melody
//!   never asked for.
//! - **A repeat block is `( … @n )`, `n` = 0 meaning forever.** Forevery is what a *ringer* does
//!   with the melody, not what the file says about its length, so `@0` decodes as one pass — the
//!   only reading that gives the caller a finite clip to play and loop itself.
//!
//! `CLASS2.0` is refused by name: the specification defines a grammar for CLASS1.0 and this host
//! has no description of the other one, so a CLASS2.0 file is "I cannot read this", not a melody
//! guessed at.
//!
//! The samples are sine tones with the same five-millisecond fade [`super::tone`] puts on a tone,
//! at 8 kHz: a handset's tone path, and the rate the mixer would have been resampling from anyway.

use std::f64::consts::TAU;

/// The rate the melody is rendered at. iMelody is a tone list, not a recording, so this is the tone
/// path's rate rather than anything the file states.
pub const SAMPLE_RATE: u32 = 8_000;

/// Two minutes. A melody block with `@0` outside a repeat, or a large count, can ask for an hour of
/// samples from a hundred bytes of text; a ringtone that long is a runaway, and refusing it by
/// length is better than allocating it.
const MAX_SAMPLES: usize = 120 * SAMPLE_RATE as usize;

/// How long a note takes to fade in and out, in seconds. The same five milliseconds
/// [`super::tone::ToneGen`] uses, so a melody and a `ISound::PlayTone` beep have one edge sound.
const FADE_SECS: f64 = 0.005;

/// Whether these bytes are an iMelody document: the begin marker, past any byte-order mark or
/// leading whitespace, case-insensitively.
///
/// Only the head is read. `unsniffed` callers hand this a whole clip, and a media clip can be
/// megabytes of something else — copying it through `String` to look at thirteen bytes would be
/// work paid on every play of every unrelated sound.
pub fn looks_like(bytes: &[u8]) -> bool {
    const MARKER: &[u8] = b"BEGIN:IMELODY";
    let head = &bytes[..bytes.len().min(64)];
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let start = head.iter().position(|b| !b.is_ascii_whitespace());
    let Some(start) = start else {
        return false;
    };
    head[start..]
        .get(..MARKER.len())
        .is_some_and(|found| found.eq_ignore_ascii_case(MARKER))
}

/// Decode one document to mono samples and their rate.
pub fn decode(bytes: &[u8]) -> Result<(u32, Vec<f32>), String> {
    let text = decoded(bytes);
    let (beat, style, volume, melody) = header(&text)?;
    let items = parse(&melody, beat)?;
    let mut samples = Vec::new();
    render(&items, style, volume, &mut samples)?;
    if samples.is_empty() {
        return Err("the melody holds no note this host can render".to_string());
    }
    Ok((SAMPLE_RATE, samples))
}

/// The document as text. iMelody's default character set is UTF-8; a byte that is not valid is
/// replaced rather than refused, because every one of them is a name or a comment and none of them
/// changes what a note is.
fn decoded(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// Beat, style, volume and the melody text, out of the document's header block.
fn header(text: &str) -> Result<(f64, Style, u8, String), String> {
    let upper = text.to_ascii_uppercase();
    let begin = upper
        .find("BEGIN:IMELODY")
        .ok_or("no BEGIN:IMELODY line")?;
    let body_start = begin + "BEGIN:IMELODY".len();
    let end = upper[body_start..]
        .find("END:IMELODY")
        .map(|at| at + body_start)
        .ok_or("no END:IMELODY line")?;
    let body = &upper[body_start..end];
    let melody_at = body
        .find("MELODY:")
        .map(|at| at + body_start)
        .ok_or("no MELODY: field")?;
    let headers = &text[body_start..melody_at];
    // Everything after `MELODY:` to the end marker is the melody, including the line breaks a
    // long melody is folded across. The parser skips whitespace, so folding needs no rule here.
    let melody = text[melody_at + "MELODY:".len()..end].to_string();

    let mut beat = 120.0;
    let mut style = Style::Natural;
    let mut volume = 7u8;
    for line in headers.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_uppercase();
        let value = value.trim();
        match key.as_str() {
            "BEAT" => {
                let bpm: f64 = value
                    .parse()
                    .map_err(|_| format!("BEAT is not a number: {value:?}"))?;
                if !(25.0..=900.0).contains(&bpm) {
                    return Err(format!("BEAT {bpm} is outside the format's 25..900"));
                }
                beat = bpm;
            }
            "STYLE" => {
                style = match value.to_ascii_uppercase().as_str() {
                    "S0" => Style::Natural,
                    "S1" => Style::Continuous,
                    "S2" => Style::Staccato,
                    other => return Err(format!("STYLE {other:?} is not S0, S1 or S2")),
                };
            }
            "VOLUME" => {
                let digits = value
                    .strip_prefix('V')
                    .or_else(|| value.strip_prefix('v'))
                    .ok_or_else(|| format!("VOLUME {value:?} is not V0..V15"))?;
                let v: u8 = digits
                    .parse()
                    .map_err(|_| format!("VOLUME {value:?} is not V0..V15"))?;
                if v > 15 {
                    return Err(format!("VOLUME V{v} is outside the format's V0..V15"));
                }
                volume = v;
            }
            "FORMAT" => {
                if value.eq_ignore_ascii_case("CLASS2.0") {
                    return Err(
                        "FORMAT CLASS2.0 is not a grammar this host has a description of"
                            .to_string(),
                    );
                }
            }
            _ => {}
        }
    }
    Ok((beat, style, volume, melody))
}

/// How much of a note is sound and how much is the gap after it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// `S0`: note to rest is 20:1.
    Natural,
    /// `S1`: no gap at all.
    Continuous,
    /// `S2`: 1:1.
    Staccato,
}

impl Style {
    /// The sounding fraction of one note's total length.
    fn sounding(self) -> f64 {
        match self {
            Style::Natural => 20.0 / 21.0,
            Style::Continuous => 1.0,
            Style::Staccato => 0.5,
        }
    }
}

/// One parsed instruction.
enum Item {
    /// A tone at `freq` Hz, or a rest when it is `None`, for `secs` seconds.
    Tone { freq: Option<f64>, secs: f64 },
    /// `V0`..`V15` written into the melody itself.
    Volume(u8),
    /// `( … @n )`: the body, repeated `n` times (one, for `@0`).
    Block(Vec<Item>, u32),
}

/// Parse a melody string into instructions.
fn parse(melody: &str, beat: f64) -> Result<Vec<Item>, String> {
    let mut parser = Parser {
        chars: melody.chars().collect(),
        at: 0,
        octave: 4.0,
        beat,
    };
    let items = parser.items(false)?;
    if parser.at != parser.chars.len() {
        return Err(format!(
            "a repeat block is not closed before the melody ends (at character {})",
            parser.at
        ));
    }
    Ok(items)
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    /// The octave prefix in force, `*4` by default — where `a` is 880 Hz.
    octave: f64,
    beat: f64,
}

impl Parser {
    /// Instructions until the end of the string, or until the `@n )` that closes a block.
    fn items(&mut self, in_block: bool) -> Result<Vec<Item>, String> {
        let mut out = Vec::new();
        loop {
            self.skip_space();
            let Some(&ch) = self.chars.get(self.at) else {
                if in_block {
                    return Err("a repeat block has no @n ) to close it".to_string());
                }
                return Ok(out);
            };
            // The handset commands are words, and every one of them starts with a letter a note or
            // a volume command also uses (`b` in `backon`, `l` in `ledon`, `v` in `vibeon`). They
            // are tried first, at the front of the loop, so no arm has to know about them.
            if self.eat_handset_command() {
                continue;
            }
            match ch {
                ')' => {
                    if in_block {
                        self.at += 1;
                        return Ok(out);
                    }
                    return Err("a ) with no ( before it".to_string());
                }
                // The count belongs to the block, so the body stops in front of it and the caller
                // reads `@n )` itself.
                '@' if in_block => return Ok(out),
                '(' => {
                    self.at += 1;
                    let body = self.items(true)?;
                    out.push(Item::Block(body, self.repeat_count()?));
                }
                '*' => {
                    self.at += 1;
                    let n = self.digit("an octave prefix * needs a digit 0..8".to_string())?;
                    if n > 8 {
                        return Err(format!("octave *{n} is outside the format's 0..8"));
                    }
                    self.octave = f64::from(n);
                }
                'V' | 'v' => {
                    self.at += 1;
                    match self.chars.get(self.at).copied() {
                        Some('+') => {
                            self.at += 1;
                            out.push(Item::Volume(u8::MAX));
                        }
                        Some('-') => {
                            self.at += 1;
                            out.push(Item::Volume(u8::MAX - 1));
                        }
                        _ => {
                            let mut value = 0u32;
                            let mut digits = 0;
                            while let Some(d) = self.chars.get(self.at).and_then(|c| c.to_digit(10))
                            {
                                value = value * 10 + d;
                                digits += 1;
                                self.at += 1;
                            }
                            if digits == 0 || value > 15 {
                                return Err("V must be followed by 0..15, + or -".to_string());
                            }
                            out.push(Item::Volume(value as u8));
                        }
                    }
                }
                'r' | 'R' => {
                    self.at += 1;
                    let (duration, dots) = self.length();
                    out.push(Item::Tone {
                        freq: None,
                        secs: self.seconds(duration, dots),
                    });
                }
                '#' | '&' | 'a'..='g' | 'A'..='G' => {
                    let accidental = match ch {
                        '#' => 1,
                        '&' => -1,
                        _ => 0,
                    };
                    if accidental != 0 {
                        self.at += 1;
                    }
                    let letter = self
                        .chars
                        .get(self.at)
                        .copied()
                        .ok_or("an accidental with no note after it")?;
                    let base = match letter.to_ascii_lowercase() {
                        'c' => 0,
                        'd' => 2,
                        'e' => 4,
                        'f' => 5,
                        'g' => 7,
                        'a' => 9,
                        'b' => 11,
                        other => {
                            return Err(format!("{other:?} is not a note letter after an accidental"))
                        }
                    };
                    self.at += 1;
                    let (duration, dots) = self.length();
                    out.push(Item::Tone {
                        freq: Some(self.freq(base + accidental)),
                        secs: self.seconds(duration, dots),
                    });
                }
                other => return Err(format!("{other:?} is not part of a melody")),
            }
        }
    }

    /// `@n` and the `)` that follows it, or one pass when the block repeats forever.
    fn repeat_count(&mut self) -> Result<u32, String> {
        self.skip_space();
        if self.chars.get(self.at) != Some(&'@') {
            return Err("a repeat block has no @n before its )".to_string());
        }
        self.at += 1;
        let mut value = 0u32;
        let mut digits = 0;
        while let Some(d) = self.chars.get(self.at).and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(d);
            digits += 1;
            self.at += 1;
        }
        if digits == 0 {
            return Err("a repeat block's @ needs a count".to_string());
        }
        self.skip_space();
        if self.chars.get(self.at) != Some(&')') {
            return Err("a repeat block must close with ) right after @n".to_string());
        }
        self.at += 1;
        // `@0` is the ringer's own loop; see the module docs.
        Ok(if value == 0 { 1 } else { value })
    }

    /// The optional duration digit (1/4 note when absent) and the dot symbols after it.
    fn length(&mut self) -> (u8, u8) {
        let mut duration = 2u8;
        if let Some(d) = self.chars.get(self.at).and_then(|c| c.to_digit(10)) {
            duration = u8::try_from(d).unwrap_or(5).min(5);
            self.at += 1;
        }
        let mut dots = 0u8;
        while let Some(&ch) = self.chars.get(self.at) {
            match ch {
                '.' => {
                    dots = dots.max(1);
                    self.at += 1;
                }
                ';' => {
                    dots = 2;
                    self.at += 1;
                }
                ':' => {
                    dots = 3;
                    self.at += 1;
                }
                _ => break,
            }
        }
        (duration, dots)
    }

    /// A note's length in seconds: `60 / BEAT` for a 1/4 note, halved for each step after it.
    fn seconds(&self, duration: u8, dots: u8) -> f64 {
        let base = 60.0 / self.beat * 2f64.powi(2 - i32::from(duration));
        match dots {
            0 => base,
            1 => base * 1.5,
            2 => base * 1.75,
            // `:` is "two-thirds length", the one symbol that shortens.
            _ => base * 2.0 / 3.0,
        }
    }

    /// The frequency of a semitone above `c` in the octave in force.
    ///
    /// `*4` puts an `a` at 880 Hz, so the octave is the exponent on a 55 Hz base; `a` is nine
    /// semitones above `c` in the same octave.
    fn freq(&self, semitone: i32) -> f64 {
        55.0 * 2f64.powf(self.octave) * 2f64.powf((f64::from(semitone) - 9.0) / 12.0)
    }

    fn digit(&mut self, complaint: String) -> Result<u8, String> {
        let Some(d) = self.chars.get(self.at).and_then(|c| c.to_digit(10)) else {
            return Err(complaint);
        };
        self.at += 1;
        Ok(u8::try_from(d).unwrap_or(9))
    }

    fn skip_space(&mut self) {
        while matches!(self.chars.get(self.at), Some(ch) if ch.is_whitespace()) {
            self.at += 1;
        }
    }

    /// Whether one of the six handset commands starts here, consuming it if so.
    fn eat_handset_command(&mut self) -> bool {
        [
            "vibeon", "vibeoff", "ledon", "ledoff", "backon", "backoff",
        ]
        .iter()
        .any(|word| self.eat_keyword(word))
    }

    fn eat_keyword(&mut self, word: &str) -> bool {
        let len = word.chars().count();
        let end = self.at + len;
        if end > self.chars.len() {
            return false;
        }
        let candidate: String = self.chars[self.at..end].iter().collect();
        if !candidate.eq_ignore_ascii_case(word) {
            return false;
        }
        self.at = end;
        true
    }
}

/// Flatten the instructions into samples.
fn render(items: &[Item], style: Style, volume: u8, out: &mut Vec<f32>) -> Result<(), String> {
    let mut gain = volume;
    render_into(items, style, &mut gain, out)
}

fn render_into(
    items: &[Item],
    style: Style,
    gain: &mut u8,
    out: &mut Vec<f32>,
) -> Result<(), String> {
    for item in items {
        match item {
            Item::Volume(v) if *v == u8::MAX => *gain = (*gain + 1).min(15),
            Item::Volume(v) if *v == u8::MAX - 1 => *gain = gain.saturating_sub(1),
            Item::Volume(v) => *gain = *v,
            Item::Tone { freq, secs } => {
                let total = (secs * f64::from(SAMPLE_RATE)).round().max(1.0) as usize;
                if out.len() + total > MAX_SAMPLES {
                    return Err(format!(
                        "the melody is longer than the {MAX_SAMPLES} samples this host will render"
                    ));
                }
                let sounding = (total as f64 * style.sounding()).round() as usize;
                match *freq {
                    // The style's ratio splits a *note* into sound and gap. A rest is all gap: the
                    // whole of its length is silence, which is also what it means.
                    Some(mut hz) => {
                        if *gain == 0 {
                            hz = 0.0;
                        }
                        push_tone(hz, sounding, f32::from(*gain) / 15.0, out);
                        out.resize(out.len() + total.saturating_sub(sounding), 0.0);
                    }
                    None => out.resize(out.len() + total, 0.0),
                }
            }
            Item::Block(body, times) => {
                for _ in 0..*times {
                    render_into(body, style, gain, out)?;
                }
            }
        }
    }
    Ok(())
}

/// One sine with a five-millisecond fade on each end, the same shape a tone has.
fn push_tone(hz: f64, samples: usize, amplitude: f32, out: &mut Vec<f32>) {
    if samples == 0 || amplitude <= 0.0 {
        out.resize(out.len() + samples, 0.0);
        return;
    }
    let fade = ((FADE_SECS * f64::from(SAMPLE_RATE)) as usize).min(samples / 2);
    let step = TAU * hz / f64::from(SAMPLE_RATE);
    for n in 0..samples {
        let envelope = if n < fade {
            n as f64 / fade as f64
        } else if n >= samples - fade {
            (samples - n) as f64 / fade as f64
        } else {
            1.0
        };
        out.push(((n as f64 * step).sin() * envelope) as f32 * amplitude);
    }
}

#[cfg(test)]
#[path = "../test/imelody.rs"]
mod tests;
