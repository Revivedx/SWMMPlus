//! The folders of the person at this PC: every part of SWMM+ that needs one asks here.
//!
//! A test must never reach them, whatever it calls: two did, and one wrote over the settings of the SWMM+ installed on
//! the PC. In a test program these are folders of its own in the system's temporary folder.

use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// Whether this is a test program: this library's own tests, or one Cargo built from any crate that uses it.
pub fn in_tests() -> bool {
    static TESTS: LazyLock<bool> =
        LazyLock::new(|| cfg!(test) || std::env::current_exe().is_ok_and(|exe| is_test_program(&exe)));
    *TESTS
}

/// Cargo names test programs `<crate>-<16 hexadecimal digits>`, which SWMM+ never is. (Their folder isn't always the
/// same: Cargo 1.100 no longer puts them in `deps`.)
fn is_test_program(exe: &Path) -> bool {
    exe.file_stem()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('-'))
        .is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Where a test program's folders are: empty when it starts.
pub fn test_folder() -> &'static Path {
    static FOLDER: LazyLock<PathBuf> = LazyLock::new(|| {
        let dir = std::env::temp_dir().join(format!("swmm-tests-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).unwrap_or(());
        dir
    });
    FOLDER.as_path()
}

fn place(name: &str, real: fn() -> Option<PathBuf>) -> Option<PathBuf> {
    if in_tests() { Some(test_folder().join(name)) } else { real() }
}

pub fn config_dir() -> Option<PathBuf> {
    place("config", dirs2::config_dir)
}

pub fn data_local_dir() -> Option<PathBuf> {
    place("data", dirs2::data_local_dir)
}

pub fn home_dir() -> Option<PathBuf> {
    place("home", dirs2::home_dir)
}

pub fn download_dir() -> Option<PathBuf> {
    place("downloads", dirs2::download_dir)
}

pub fn desktop_dir() -> Option<PathBuf> {
    place("desktop", dirs2::desktop_dir)
}

pub fn document_dir() -> Option<PathBuf> {
    place("documents", dirs2::document_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cargos_test_programs_are_tests() {
        for test in ["target/release/build/swmm-app/0/out/swmm-0123456789abcdef.exe", "target/debug/deps/real_folders-00ff00ff00ff00ff"] {
            assert!(is_test_program(Path::new(test)), "{test}");
        }
        for not in ["SWMM+/swmm.exe", "target/release/swmm.exe", "deps/swmm.exe", "swmm-1.4.3.exe", "swmm-x86_64-windows.exe"] {
            assert!(!is_test_program(Path::new(not)), "{not}");
        }
    }
}
