//! Where the installed program and the user's data live.

pub(crate) mod storage;

use std::path::PathBuf;

pub use crate::sys::{data, install};

pub fn word_list() -> Option<PathBuf> {
    if crate::preview::ACTIVE {
        return std::env::current_exe().ok()?.parent().map(|p| p.join("phrases.txt")).filter(|p| p.is_file());
    }
    install().map(|folder| folder.join("phrases.txt")).filter(|file| file.is_file())
}

/// A tool shipped beside the word list, such as the keyboard switcher.
pub fn tool(name: &str) -> Option<PathBuf> {
    install().map(|folder| folder.join(name)).filter(|file| file.is_file())
}
