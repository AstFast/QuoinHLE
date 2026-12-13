// A house rule, checked rather than described: **comments are written in English**.
//
// The code speaks English — names, doc comments, error text — and a comment in another language is
// a paragraph only part of the next reader can use. One exception is a *sample*: a test that is
// about the character `中` has to be able to name it. So the rule is about prose, not about
// characters: a run of two or more CJK characters is a sentence, a single one is data.
//
// A *quotation* is data too: a pack's title in another script, a test string. So the check strips
// quoted spans and asks whether the prose that remains has a run of CJK characters.
//
// The scan covers every source this repository owns and skips what it does not: build output, the
// vendored trees, and anything named like a corpus.

use std::path::{Path, PathBuf};

/// What counts as source of ours, from the crate root down.
const ROOTS: &[&str] = &["src", "build.rs", "benches", "tests"];

/// Directory names never descended into: build output, vendored code, and the tool caches.
const SKIP: &[&str] = &[
    "target",
    "build",
    "third_party",
    "node_modules",
    "__pycache__",
    ".git",
];

/// Extensions this repository's source is written in.
const EXTENSIONS: &[&str] = &["rs", "qml", "cpp", "h"];

fn is_cjk(ch: char) -> bool {
    matches!(ch,
        '\u{3000}'..='\u{303f}'   // CJK punctuation
        | '\u{3040}'..='\u{30ff}' // kana
        | '\u{3400}'..='\u{4dbf}' // CJK extension A
        | '\u{4e00}'..='\u{9fff}' // CJK unified ideographs
        | '\u{ac00}'..='\u{d7af}' // hangul syllables
        | '\u{f900}'..='\u{faff}' // compatibility ideographs
    )
}

/// The longest run of CJK characters in `text`.
fn longest_cjk_run(text: &str) -> usize {
    let mut best = 0;
    let mut run = 0;
    for ch in text.chars() {
        if is_cjk(ch) {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

/// The comment with its quotations removed: what is quoted is data — a pack's title, a test string
/// — and only what is left is prose, which is the part this rule is about.
fn without_quotations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in text.chars() {
        match quote {
            Some(closes) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == closes || (closes == '「' && ch == '」') {
                    quote = None;
                }
            }
            None => {
                if matches!(ch, '"' | '\'' | '`' | '「') {
                    quote = Some(ch);
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out
}

/// The comment part of a line, when the line is a comment at all.
fn comment_of(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    for prefix in ["//", "/*", "*", "///", "//!", "#"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(rest);
        }
    }
    None
}

fn scan_file(path: &Path, out: &mut Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for (index, line) in text.lines().enumerate() {
        let Some(comment) = comment_of(line) else {
            continue;
        };
        if longest_cjk_run(&without_quotations(comment)) >= 2 {
            out.push(format!("{}:{}: {}", path.display(), index + 1, line.trim()));
        }
    }
}

fn scan(path: &Path, out: &mut Vec<String>) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if path.is_dir() {
        if SKIP.contains(&name) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            scan(&child, out);
        }
        return;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e))
    {
        scan_file(path, out);
    }
}

#[test]
fn comments_are_written_in_english() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut violations = Vec::new();
    for entry in ROOTS {
        let path = root.join(entry);
        if path.exists() {
            scan(&path, &mut violations);
        }
    }
    assert!(
        violations.is_empty(),
        "{} comment(s) are not written in English. A comment is prose, so write it in English; a \
         title, a test string or a sample character is data and belongs in quotes or backticks:\n{}",
        violations.len(),
        violations.join("\n")
    );
}
