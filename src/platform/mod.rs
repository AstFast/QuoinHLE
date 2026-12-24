//! Host settings an entry installs before it opens its window.
//!
//! Desktop builds leave these unset: [`crate::library::program_data_dir`] falls back to
//! `QUOIN_DATA_DIR` and then `data/` beside the executable, the language comes from the OS or the
//! environment, A mobile bundle has no
//! `current_exe` layout it can rely on, so its entry calls [`set_data_dir`] (and usually
//! [`set_ui_lang`]) before it starts a run.
//!
//! Each setter keeps the first value. An entry that has already chosen a directory must not have it
//! replaced by a later library call.

pub mod console;
pub mod data;
pub mod lang;
pub mod window;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static UI_LANG: OnceLock<&'static str> = OnceLock::new();

/// Name the app's persistent data directory (the `data/` root). Paths are host-native.
pub fn set_data_dir(dir: impl Into<PathBuf>) {
    let _ = DATA_DIR.set(dir.into());
}

/// The entry's data directory, if it installed one.
pub fn data_dir() -> Option<&'static Path> {
    DATA_DIR.get().map(PathBuf::as_path)
}

/// Set the interface language explicitly: `"en"` or `"zh"`.
pub fn set_ui_lang(tag: &'static str) {
    let _ = UI_LANG.set(tag);
}

/// The entry's language tag, if it installed one.
pub fn ui_lang() -> Option<&'static str> {
    UI_LANG.get().copied()
}
