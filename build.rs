//! Build the vendored vgmstream C library for the optional `vgmstream` decode backend.
//!
//! The sources are the unmodified r2168 release under `third_party/vgmstream`. On Windows x86-64 the
//! release's own codec DLLs are wired in (MPEG, Vorbis, FFmpeg, CELT, SPEEX); every other target
//! builds the in-tree codecs only, because those DLLs are the release's Windows build.

use std::path::{Path, PathBuf};
use std::process::Command;

fn stage_regional_fonts() {
    println!("cargo:rustc-check-cfg=cfg(quoin_regional_fonts)");
    let source = Path::new("../QuoinUI/assets/fonts/quoin");
    println!("cargo:rerun-if-changed={}", source.display());
    if !source.is_dir() {
        println!("cargo:warning=Quoin regional font assets are absent; built-in wide fonts are disabled");
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set"))
        .join("fonts/quoin");
    for locale in ["en", "zh", "ja", "ko"] {
        for size in [12, 16, 24, 32] {
            let file = format!("quoin-{locale}-{size}.bbf");
            let from = source.join(locale).join(&file);
            println!("cargo:rerun-if-changed={}", from.display());
            if !from.is_file() {
                println!("cargo:warning=missing regional font {}; bundled fonts are disabled", from.display());
                return;
            }
            let to = out.join(locale).join(file);
            std::fs::create_dir_all(to.parent().expect("font has a parent"))
                .expect("create staged font directory");
            std::fs::copy(from, to).expect("stage regional font");
        }
    }
    println!("cargo:rustc-cfg=quoin_regional_fonts");
}

/// Release codec libraries: the `.def` name and the DLL/import-library stem.
const EXTERNAL: &[(&str, &str)] = &[
    ("avcodec-vgmstream-63.def", "avcodec-vgmstream-63"),
    ("avformat-vgmstream-63.def", "avformat-vgmstream-63"),
    ("avutil-vgmstream-61.def", "avutil-vgmstream-61"),
    ("swresample-vgmstream-7.def", "swresample-vgmstream-7"),
    ("libmpg123-0.def", "libmpg123-0"),
    ("libvorbis.def", "libvorbis"),
    ("libcelt-0061.def", "libcelt-0061"),
    ("libcelt-0110.def", "libcelt-0110"),
    ("libspeex-1.def", "libspeex-1"),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=third_party/vgmstream/src");
    println!("cargo:rerun-if-changed=third_party/vgmstream/ext_includes");

    stage_regional_fonts();

    if std::env::var_os("CARGO_FEATURE_VGMSTREAM").is_none() {
        return;
    }

    let root = Path::new("third_party/vgmstream");
    let windows_x64 = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64");

    let mut build = cc::Build::new();
    for dir in [
        "src",
        "src/base",
        "src/coding",
        "src/coding/libs",
        "src/layout",
        "src/meta",
        "src/util",
    ] {
        let path = root.join(dir);
        let entries = std::fs::read_dir(&path)
            .unwrap_or_else(|e| panic!("vgmstream: cannot list {}: {e}", path.display()));
        for entry in entries {
            let file = entry.expect("vgmstream: unreadable directory entry").path();
            if file.extension().is_some_and(|extension| extension == "c") {
                build.file(file);
            }
        }
    }
    for include in [
        "src",
        "ext_includes",
        "src/base",
        "src/coding",
        "src/layout",
        "src/meta",
        "src/util",
    ] {
        build.include(root.join(include));
    }
    // Keep upstream's logging compiled in; the library only writes when a callback is installed,
    // and this host installs none, so a malformed stream is silent rather than printed.
    build
        .define("VGM_LOG_OUTPUT", None)
        .define("VGM_USE_G7221", None)
        .define("VGM_USE_G719", None)
        .define("VGM_USE_ATRAC9", None)
        .warnings(false)
        .opt_level(2);
    if windows_x64 {
        build
            .define("VGM_USE_MPEG", None)
            .define("VGM_USE_VORBIS", None)
            .define("VGM_USE_FFMPEG", None)
            .define("VGM_USE_CELT", None)
            .define("VGM_USE_SPEEX", None)
            .include(root.join("ext_includes/ffmpeg"));
        for (def, _) in EXTERNAL {
            println!("cargo:rerun-if-changed=third_party/vgmstream/ext_libs/{def}");
        }
        println!("cargo:rerun-if-changed=third_party/vgmstream/ext_libs/dll-x64");
    } else {
        println!(
            "cargo:warning=vgmstream external codecs are wired only for windows-x86_64; \
             this target builds the in-tree codecs only"
        );
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build
            .define("_WIN32_WINNT", "0x501")
            .define("_CRT_SECURE_NO_WARNINGS", None);
    } else {
        println!("cargo:rustc-link-lib=m");
    }
    build.compile("vgmstream");

    if windows_x64 {
        link_external(EXTERNAL);
        copy_codec_dlls();
    }
}

/// Generate one MinGW import library per release DLL and link it after the vgmstream archive.
fn link_external(libraries: &[(&str, &str)]) {
    let root = Path::new("third_party/vgmstream/ext_libs");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    for (def, name) in libraries {
        let library = out.join(format!("lib{name}.dll.a"));
        let status = Command::new("dlltool")
            .args(["-m", "i386:x86-64", "-d"])
            .arg(root.join(def))
            .args(["-D", &format!("{name}.dll"), "-l"])
            .arg(&library)
            .status()
            .unwrap_or_else(|e| panic!("vgmstream: cannot run dlltool (it ships with MinGW): {e}"));
        if !status.success() {
            panic!("vgmstream: dlltool failed for {def}");
        }
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    for (_, name) in libraries {
        println!("cargo:rustc-link-lib=dylib={name}");
    }
}

/// Put the release DLLs beside every binary this build script serves: `cargo test` runs from
/// `deps/`, `cargo run` and the release binary from the profile directory, and Windows resolves an
/// executable's imports next to it first.
fn copy_codec_dlls() {
    let root = Path::new("third_party/vgmstream/ext_libs/dll-x64");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let profile = out
        .ancestors()
        .nth(3)
        .unwrap_or_else(|| panic!("vgmstream: unexpected OUT_DIR {}", out.display()))
        .to_path_buf();
    for destination in [profile.clone(), profile.join("deps")] {
        std::fs::create_dir_all(&destination)
            .unwrap_or_else(|e| panic!("vgmstream: cannot create {}: {e}", destination.display()));
        for (_, name) in EXTERNAL {
            let file = format!("{name}.dll");
            std::fs::copy(root.join(&file), destination.join(&file)).unwrap_or_else(|e| {
                panic!(
                    "vgmstream: cannot copy {file} to {}: {e}",
                    destination.display()
                )
            });
        }
    }
}
