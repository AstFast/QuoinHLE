// The version the ABI carries: one string, NUL-terminated, at a symbol a C host can name.

use crate::{QUOIN_VERSION, VERSION, VERSION_LEN};

#[test]
fn the_version_a_host_reads_is_whole_and_terminated_once() {
    assert_eq!(
        &QUOIN_VERSION[..VERSION.len()],
        VERSION.as_bytes(),
        "the bytes at the symbol must be the version this build answers with"
    );
    assert_eq!(
        QUOIN_VERSION[VERSION.len()],
        0,
        "a C reader stops at the terminator, so it has to be there"
    );
    assert_eq!(QUOIN_VERSION.len(), VERSION_LEN, "the symbol holds the whole string");
    assert!(
        !QUOIN_VERSION[..VERSION.len()].contains(&0),
        "an interior terminator would cut the version short for a C reader"
    );
}

#[test]
fn the_manifest_and_the_version_file_carry_the_same_version() {
    let filed = include_str!("../../VERSION");
    assert_eq!(
        VERSION,
        filed.trim(),
        "the manifest is what a build stamps into the binary, and `VERSION` is what the release \
         tooling reads; the two are written from each other and must not drift"
    );
}

#[test]
fn the_numeric_fields_the_runtime_answers_agree_with_the_string() {
    let text = std::str::from_utf8(&QUOIN_VERSION[..VERSION.len()]).expect("a version is ASCII");
    let numeric = text
        .split(['-', '+'])
        .next()
        .expect("the version has a numeric part");
    let fields: Vec<u32> = numeric
        .split('.')
        .map(|part| part.parse().expect("a numeric field"))
        .collect();
    let answered = [
        env!("CARGO_PKG_VERSION_MAJOR").parse::<u32>().expect("major"),
        env!("CARGO_PKG_VERSION_MINOR").parse::<u32>().expect("minor"),
        env!("CARGO_PKG_VERSION_PATCH").parse::<u32>().expect("patch"),
    ];
    assert_eq!(
        &fields[..3],
        &answered[..],
        "`IVersion::GetVersion` splits the same manifest, so a string that disagrees with it \
         would be a second version wearing the first one's name"
    );
}
