//! No test reaches the SWMM+ installed on this PC, whatever it calls. This program uses the library as any other crate
//! does, without its `cfg(test)`.

use swmm_core::{core::Manager, places, savage_wind, settings};

#[test]
fn everything_stays_in_the_test_folder() {
    let real = [dirs2::config_dir(), dirs2::data_local_dir()].map(|dir| dir.unwrap().join("SWMM"));
    let written = || real.clone().map(|dir| ["settings.yml", "pending.yml"].map(|f| dir.join(f).metadata().and_then(|m| m.modified()).ok()));
    let before = written();
    assert!(places::in_tests());
    let paths = [settings::Settings::path(), settings::Settings::config_dir()].map(|p| p.to_path_buf());
    for path in paths.into_iter().chain([settings::default_storage()]) {
        assert!(path.starts_with(places::test_folder()), "{}", path.display());
        assert!(!real.iter().any(|dir| path.starts_with(dir)), "{}", path.display());
    }
    // What the program does: loads the settings, switches to another profile and saves which one.
    let core = Manager::init().unwrap();
    core.change_profile("Other").unwrap();
    core.settings().save().unwrap();
    assert!(settings::Settings::path().is_file());
    assert!(core.settings().profiles_dir().starts_with(places::test_folder()));
    assert!(core.settings().profiles_dir().join("Other/profile.yml").is_file());
    // The PC isn't searched for the game, and nothing is cleaned up on it.
    assert_eq!(savage_wind::detect_executable(), None);
    assert!(savage_wind::cleanup_legacy(&core.settings()).is_empty());
    assert!(before == written());
}
