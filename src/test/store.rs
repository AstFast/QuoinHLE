// Moved out of `src/store.rs` so that file is implementation only. The `#[path]` attribute on
// the `mod tests;` declaration in it is what keeps this a child module of that file, and
// that is what lets these tests reach its private items with `use super::*`.

use super::*;
use crate::resource::{synthetic_container, RESTYPE_BINARY, RESTYPE_IMAGE};
use std::path::PathBuf;

/// A throwaway fixture directory. Named with this process's id because the suite runs tests in
/// parallel, and a shared name would have one test delete another's files mid-assertion.
fn scratch(tag: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("quoin-store-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp fixture directory");
    dir
}

#[test]
fn a_bare_module_name_uses_the_current_directory() {
    // `Path::new("tank.mod").parent()` is `Some("")`, which is not a directory. Sibling lookup
    // must mean the current directory, or a run started inside a pack's folder mounts nothing.
    let cwd = std::env::current_dir().expect("a current directory");
    assert_eq!(dir_of(std::path::Path::new("tank.mod")), cwd);
    assert_eq!(
        dir_of(std::path::Path::new("pack/tank.mod")),
        std::path::Path::new("pack")
    );
}

#[test]
fn a_flat_layout_adopts_the_manifest_named_for_the_module() {
    // How the system-app collection is laid out — `app.mod` and `app.mif` in the same
    // directory, beside thirteen language `.bar`s, a `.sig`, the app's own saved `.ini` and loose
    // icons. `own` decides what a lookup that names no file reads, so it has to be *chosen by name*:
    // taking the first container in the directory is how an app gets handed another title's strings as
    // its own app-info.
    let root = scratch("flat-own");
    let app = root.join("app");
    std::fs::create_dir_all(&app).unwrap();
    // Without this, a fixture that grew an ancestor `root/app.mif` would quietly be testing
    // the ancestor rule instead of the fallback this is here to pin.
    assert!(
        !root.join("app.mif").exists() && !root.join("app.bar").exists(),
        "the ancestor rule must have nothing to find, or the fallback never runs"
    );
    std::fs::write(
        app.join("app.mod"),
        b"mounting reads no code, so these bytes are never executed",
    )
    .unwrap();
    // The app's own manifest, written the way the collection writes them: the table's final entry one
    // byte past the end of the file. With two records that costs only the last one — the final entry
    // is the *stop* of the last record and of nothing else — so id 7 still answers from here while the
    // neighbour's copy of the same id must not be preferred.
    std::fs::write(
        app.join("app.mif"),
        synthetic_container(
            &[(RESTYPE_IMAGE, 7, b"BMown"), (RESTYPE_IMAGE, 8, b"BMtail")],
            1,
        ),
    )
    .unwrap();
    std::fs::write(
        app.join("someone-else.mif"),
        synthetic_container(
            &[
                (RESTYPE_IMAGE, 7, b"BMneighbour"),
                (RESTYPE_IMAGE, 8, b"BMother8"),
            ],
            0,
        ),
    )
    .unwrap();

    let mut store = Store::default();
    let mounted = store.mount_beside(&app.join("app.mod"));
    assert!(
        mounted.iter().any(|n| n == "app.mif"),
        "a sentinel past the end no longer hides the container: {mounted:?}"
    );
    assert!(mounted.iter().any(|n| n == "someone-else.mif"));
    assert_eq!(
        store.own.as_deref(),
        Some("app.mif"),
        "named for the module, not the first file read_dir happened to give"
    );
    let found = store
        .find(None, RESTYPE_IMAGE, 7)
        .expect("the own container answers an unnamed lookup");
    assert_eq!(
        found.body, b"BMown",
        "this app's picture, not the neighbour's"
    );
    assert_eq!(found.from, "app.mif");
    // The record the sentinel bounds is not served *as a truncated one*, and asking for the file by
    // name says so: the answer is "not here", not the neighbour's bytes under this file's name.
    assert!(
        store.find(Some("app.mif"), RESTYPE_IMAGE, 8).is_none(),
        "the tail record stays unserved"
    );
    // A lookup that names no file still falls through the rest of the mount list — existing policy,
    // and what `own` buys is the order, not exclusivity.
    let fell_through = store
        .find(None, RESTYPE_IMAGE, 8)
        .expect("the neighbour still has an id 8");
    assert_eq!(fell_through.from, "someone-else.mif");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_single_numeric_manifest_is_the_app_own() {
    // Expanded packs are often `<appid>/` with `<appid>.mif` inside, not `app.mif` beside the
    // module. When that is the only manifest mounted, it is this app's — nothing else in the
    // directory carries an `AEEAppInfo`.
    let root = scratch("numeric-own");
    std::fs::write(root.join("app.mod"), b"x").unwrap();
    std::fs::write(
        root.join("18555.mif"),
        synthetic_container(&[(RESTYPE_BINARY, 2, b"............app-info")], 0),
    )
    .unwrap();
    std::fs::write(
        root.join("art.bar"),
        synthetic_container(&[(RESTYPE_IMAGE, 7, b"BMart")], 0),
    )
    .unwrap();
    let mut store = Store::default();
    store.mount_beside(&root.join("app.mod"));
    assert_eq!(store.manifest().as_deref(), Some("18555.mif"));
    assert!(
        store
            .applet_info()
            .is_some_and(|bytes| bytes.ends_with(b"app-info")),
        "the numeric manifest is where the applet class comes from"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_same_stem_art_bar_does_not_outvote_the_numeric_manifest() {
    // The layout `splintercell.mod` ships: `15099.mif` carries the app info, while the art container
    // is named for the module. The old same-stem rule adopted the art, so discovery never saw the
    // class id and said the module claimed none of the ids in its image.
    let root = scratch("numeric-plus-art");
    std::fs::write(root.join("app.mod"), b"x").unwrap();
    std::fs::write(
        root.join("15099.mif"),
        synthetic_container(&[(RESTYPE_BINARY, 2, b"..........info-15099")], 0),
    )
    .unwrap();
    std::fs::write(
        root.join("app.bar"),
        synthetic_container(&[(RESTYPE_IMAGE, 7, b"BMart")], 0),
    )
    .unwrap();
    let mut store = Store::default();
    store.mount_beside(&root.join("app.mod"));
    assert_eq!(store.manifest().as_deref(), Some("15099.mif"));
    assert!(
        store
            .applet_info()
            .is_some_and(|bytes| bytes.ends_with(b"info-15099")),
        "the art container has no app-info to adopt"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_flat_directory_with_no_same_named_manifest_gives_the_app_no_own() {
    // The fallback must not widen into "take whatever container is lying around". Those files are
    // mounted and remain reachable by name; what they must not do is become the app-info manifest.
    let root = scratch("flat-noown");
    std::fs::write(root.join("app.mod"), b"x").unwrap();
    std::fs::write(
        root.join("resource_en.bar"),
        synthetic_container(&[(RESTYPE_IMAGE, 7, b"BMart")], 0),
    )
    .unwrap();
    let mut store = Store::default();
    let mounted = store.mount_beside(&root.join("app.mod"));
    assert!(
        mounted.iter().any(|n| n == "resource_en.bar"),
        "mounted all the same: {mounted:?}"
    );
    assert!(store.own.is_none(), "and nothing adopted");
    std::fs::remove_dir_all(&root).unwrap();
}

/// A string as a manifest stores it: UTF-16 behind the little-endian byte-order mark the reader drops.
fn manifest_string(text: &str) -> Vec<u8> {
    let mut out = vec![0xff, 0xfe];
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

#[test]
fn a_manifest_names_the_pack_and_lists_the_classes_it_needs() {
    // The three strings a handset puts on its app list, and the external-class record beside them.
    // Ids 20/6/7 are what the manifests in the sample set use for name, attribution and version; the
    // classes are `RESTYPE_BINARY` id 3.
    let root = scratch("manifest-meta");
    let dir = root.join("12345");
    std::fs::create_dir_all(&dir).unwrap();
    let mod_path = dir.join("app.mod");
    std::fs::write(&mod_path, [0u8; 4]).unwrap();

    let name = manifest_string("Kettle Quest");
    let vendor = manifest_string("Acme");
    let version = manifest_string("1.2.3");
    // `wIDBase` is 1000 here because that is the value most manifests use; the name sits above it, not
    // at a fixed id.
    let mut app_info = vec![0u8; 20];
    app_info[0..4].copy_from_slice(&0x0113_f579u32.to_le_bytes());
    app_info[8..10].copy_from_slice(&1000u16.to_le_bytes());
    let mut classes = Vec::new();
    for cls in [0x0102_8839u32, 0x0104_31da] {
        classes.extend_from_slice(&cls.to_le_bytes());
    }
    classes.extend_from_slice(&0u32.to_le_bytes());

    let records: Vec<(u16, u16, &[u8])> = vec![
        (RESTYPE_BINARY, 2, &app_info),
        (RESTYPE_STRING, 1000, &name),
        (RESTYPE_STRING, 6, &vendor),
        (RESTYPE_STRING, 8, &version),
        (RESTYPE_BINARY, 3, &classes),
    ];
    std::fs::write(root.join("12345.mif"), synthetic_container(&records, 0)).unwrap();

    let mut store = Store::default();
    store.mount_beside(&mod_path);
    assert_eq!(store.app_name().as_deref(), Some("Kettle Quest"));
    assert_eq!(store.vendor().as_deref(), Some("Acme"));
    assert_eq!(store.version().as_deref(), Some("1.2.3"));
    assert_eq!(
        store.external_classes(),
        vec![0x0102_8839, 0x0104_31da],
        "the class list stops at its zero word"
    );

    // The other common base, with the name above it: the rule is `wIDBase`, not either of the two
    // values the corpus happens to use most.
    let other = scratch("manifest-base20");
    let other_dir = other.join("20");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other_mod = other_dir.join("app.mod");
    std::fs::write(&other_mod, [0u8; 4]).unwrap();
    let mut other_info = vec![0u8; 20];
    other_info[8..10].copy_from_slice(&20u16.to_le_bytes());
    let other_records: Vec<(u16, u16, &[u8])> = vec![
        (RESTYPE_BINARY, 2, &other_info),
        (RESTYPE_STRING, 20, &name),
    ];
    std::fs::write(other.join("20.mif"), synthetic_container(&other_records, 0)).unwrap();
    let mut store = Store::default();
    store.mount_beside(&other_mod);
    assert_eq!(store.app_name().as_deref(), Some("Kettle Quest"));
    let _ = std::fs::remove_dir_all(&other);

    // A manifest with no such records answers nothing rather than an empty-looking string: a caller
    // that showed "" would be claiming the pack declared a blank name.
    let bare = scratch("manifest-bare");
    let bare_dir = bare.join("77");
    std::fs::create_dir_all(&bare_dir).unwrap();
    let bare_mod = bare_dir.join("app.mod");
    std::fs::write(&bare_mod, [0u8; 4]).unwrap();
    std::fs::write(bare.join("77.mif"), synthetic_container(&[(RESTYPE_BINARY, 2, &app_info)], 0))
        .unwrap();
    let mut store = Store::default();
    store.mount_beside(&bare_mod);
    assert_eq!(store.app_name(), None);
    assert_eq!(store.external_classes(), Vec::<u32>::new());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&bare);
}

/// The browser path mounts containers from memory. The manifest is still chosen by name — the
/// app's directory first, then the module's stem — so an imported folder cannot hand the app
/// another title's strings as its own app-info.
#[test]
fn containers_from_memory_choose_the_manifest_by_name() {
    let files = vec![
        ("app.mod".to_string(), b"image".to_vec()),
        (
            "someone-else.mif".to_string(),
            synthetic_container(&[(RESTYPE_IMAGE, 8, b"BMother")], 0),
        ),
        (
            "app.mif".to_string(),
            synthetic_container(&[(RESTYPE_IMAGE, 7, b"BMown"), (RESTYPE_IMAGE, 8, b"BMtail")], 1),
        ),
    ];
    let mut store = Store::default();
    let mounted = store.mount_memory("app", "app.mod", &files);
    assert!(mounted.iter().any(|name| name == "app.mif"), "{mounted:?}");
    assert_eq!(
        store.own.as_deref(),
        Some("app.mif"),
        "the module's own manifest, not the first container offered"
    );
    let found = store
        .find(None, RESTYPE_IMAGE, 7)
        .expect("the own container answers an unnamed lookup");
    assert_eq!(found.body, b"BMown");
    assert_eq!(found.from, "app.mif");
}
