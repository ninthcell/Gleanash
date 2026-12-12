//! The swap of the exe's names, the watcher's rollback and the start-up clean-up on real files in a
//! temporary folder (the whole chain with real processes is `desktop-tauri/tools/update-swap.mjs`).
//! Nothing here touches the real profile or the running exe.

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join("gleanash-swap-tests").join(format!("{name}-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(d.join("app")).unwrap();
        std::fs::create_dir_all(d.join("bin")).unwrap();
        Dir(d)
    }
    fn app(&self) -> PathBuf {
        self.0.join("app")
    }
    fn exe(&self) -> PathBuf {
        self.0.join("bin").join("gleanash.exe")
    }
    fn state(&self) -> StateFile {
        StateFile::read(&self.app().join(STATE_FILE)).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn swap_record(phase: SwapPhase) -> Swap {
    Swap { seq: 12, to_version: "0.12.0".into(), notes: Default::default(), from_seq: 11, from_version: "0.11.0".into(), phase, at: 1, reason: None }
}

fn write_state(d: &Dir, phase: SwapPhase) {
    let mut sf = StateFile::new();
    sf.swap = Some(swap_record(phase));
    sf.save(&d.app().join(STATE_FILE)).unwrap();
}

#[test]
fn the_names_are_swapped_in_the_order_old_then_new() {
    let d = Dir::new("names");
    let (exe, new) = (d.exe(), suffixed(&d.exe(), ".new"));
    std::fs::write(&exe, b"old").unwrap();
    std::fs::write(&new, b"new").unwrap();
    // An earlier `.old` (already cleaned up as far as the person is concerned) makes way.
    std::fs::write(old_path(&exe), b"older").unwrap();
    swap_files(&exe, Held::open(&new).unwrap()).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"old");
    assert!(!new.exists());
    // Undone: the file waits again under its name.
    undo_swap(&exe, &new).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"old");
    assert_eq!(std::fs::read(&new).unwrap(), b"new");
    assert!(!old_path(&exe).exists());
}

#[cfg(windows)]
#[test]
fn the_held_new_file_cannot_be_changed_or_replaced_before_its_rename() {
    let d = Dir::new("held");
    let (exe, new) = (d.exe(), suffixed(&d.exe(), ".new"));
    let other = suffixed(&d.exe(), ".other");
    std::fs::write(&exe, b"old").unwrap();
    std::fs::write(&new, b"new").unwrap();
    std::fs::write(&other, b"evil").unwrap();
    let mut held = Held::open(&new).unwrap();
    assert!(held.matches(3, "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437"));
    // Writing, deleting, renaming away and renaming over it are all refused; reading is not.
    assert!(std::fs::write(&new, b"evil").is_err());
    assert!(std::fs::remove_file(&new).is_err());
    assert!(std::fs::rename(&new, suffixed(&exe, ".moved")).is_err());
    assert!(std::fs::rename(&other, &new).is_err());
    assert_eq!(std::fs::read(&new).unwrap(), b"new");
    swap_files(&exe, held).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    assert!(!new.exists());
}

#[test]
fn a_missing_new_file_cannot_be_held() {
    let d = Dir::new("nonew");
    let e = Held::open(&suffixed(&d.exe(), ".new")).map(|_| ()).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
}

#[cfg(windows)]
#[test]
fn a_second_rename_that_fails_changes_nothing() {
    let d = Dir::new("norename");
    let (exe, new) = (d.exe(), suffixed(&d.exe(), ".new"));
    std::fs::write(&exe, b"old").unwrap();
    std::fs::write(&new, b"new").unwrap();
    // A handle without the right to rename stands in for whatever makes the second step fail.
    let e = swap_files(&exe, Held { file: std::fs::File::open(&new).unwrap() }).unwrap_err();
    assert!(e.contains("undone: true"), "{e}");
    assert_eq!(std::fs::read(&exe).unwrap(), b"old");
    assert!(!old_path(&exe).exists());
}

#[test]
fn the_time_the_new_process_has_can_be_shortened_for_tests() {
    // One test sets the variable, so no other test of this file may read it at the same time.
    std::env::remove_var(WATCH_ENV);
    assert_eq!(watch_secs(), 90);
    std::env::set_var(WATCH_ENV, "3");
    assert_eq!(watch_secs(), 3);
    for bad in ["0", "-1", "x", "99999", ""] {
        std::env::set_var(WATCH_ENV, bad);
        assert_eq!(watch_secs(), 90, "{bad:?}");
    }
    std::env::remove_var(WATCH_ENV);
}

#[test]
fn a_rollback_puts_the_old_exe_back_and_writes_the_failure_first() {
    let d = Dir::new("rollback");
    let exe = d.exe();
    std::fs::write(&exe, b"the new exe").unwrap();
    std::fs::write(old_path(&exe), b"the old exe").unwrap();
    std::fs::write(bad_path(&exe), b"an earlier failure").unwrap();
    write_state(&d, SwapPhase::Swapped);
    let sw = swap_record(SwapPhase::Swapped);
    // (Starting the previous version fails here, as the file is not a program; the files are what counts.)
    let code = roll_back(&d.app(), &exe, None, &sw, "timeout", true, &mut Log(None));
    assert_eq!(code, 1);
    assert_eq!(std::fs::read(&exe).unwrap(), b"the old exe");
    assert_eq!(std::fs::read(bad_path(&exe)).unwrap(), b"the new exe");
    assert!(!old_path(&exe).exists());
    let sf = d.state();
    assert!(sf.core.has_failed(12));
    assert_eq!(sf.rolled_back, Some(RolledBack { version: "0.12.0".into(), seq: 12, reason: "timeout".into() }));
    let s = sf.swap.unwrap();
    assert_eq!((s.phase, s.reason.as_deref()), (SwapPhase::RolledBack, Some("timeout")));
}

#[test]
fn the_watcher_rolls_back_when_the_new_process_ends_at_once() {
    let d = Dir::new("died");
    let exe = d.exe();
    // The new exe is a program that rejects `--after-update` and ends: this test program.
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    std::fs::write(old_path(&exe), b"the old exe").unwrap();
    write_state(&d, SwapPhase::Swapped);
    // Process id 0 is no process: the wait for the old one ends at once.
    let code = watch(&d.app(), &exe, 0, false, Duration::from_secs(30), &mut Log(None));
    assert_eq!(code, 1);
    assert_eq!(std::fs::read(&exe).unwrap(), b"the old exe");
    assert!(bad_path(&exe).exists() && !old_path(&exe).exists());
    let sf = d.state();
    assert!(sf.core.has_failed(12));
    assert_eq!(sf.rolled_back.unwrap().reason, "died");
}

#[test]
fn the_watcher_has_nothing_to_do_without_a_swap_record() {
    let d = Dir::new("norecord");
    let exe = d.exe();
    std::fs::write(&exe, b"the exe").unwrap();
    std::fs::write(old_path(&exe), b"old").unwrap();
    assert_eq!(watch(&d.app(), &exe, 0, false, Duration::from_secs(1), &mut Log(None)), 0);
    // A record that is already healthy or rolled back is not watched either.
    write_state(&d, SwapPhase::Healthy);
    assert_eq!(watch(&d.app(), &exe, 0, false, Duration::from_secs(1), &mut Log(None)), 0);
    assert_eq!(std::fs::read(&exe).unwrap(), b"the exe");
}

#[test]
fn well_means_healthy_or_taken_over() {
    let d = Dir::new("well");
    let p = d.app().join(STATE_FILE);
    assert!(!well(&p, 12), "no file yet");
    write_state(&d, SwapPhase::Swapped);
    assert!(!well(&p, 12));
    write_state(&d, SwapPhase::Healthy);
    assert!(well(&p, 12));
    // Another release in the record is not this watcher's business any more.
    write_state(&d, SwapPhase::Swapped);
    assert!(well(&p, 13));
    std::fs::write(&p, "{\"format\":1}").unwrap();
    assert!(well(&p, 12), "the record was cleared by a later start");
    // A half-written file is not "well".
    std::fs::write(&p, "{\"format\":").unwrap();
    assert!(!well(&p, 12));
}

#[test]
fn only_a_swapped_exe_may_say_it_is_well() {
    let mut sf = StateFile::new();
    assert!(!healthy_on(&mut sf, 12, Start::AfterUpdate));
    sf.swap = Some(swap_record(SwapPhase::Swapped));
    // Started by the person, and this is the old release: no.
    assert!(!healthy_on(&mut sf, 11, Start::Normal));
    assert!(!healthy_on(&mut sf, 0, Start::Normal));
    assert!(healthy_on(&mut sf, 12, Start::Normal));
    assert_eq!(sf.updated.as_ref().unwrap().to, "0.12.0");
    assert!(!healthy_on(&mut sf, 12, Start::AfterUpdate), "once");
    let mut sf2 = StateFile::new();
    sf2.swap = Some(swap_record(SwapPhase::Swapped));
    assert!(healthy_on(&mut sf2, 0, Start::AfterUpdate));
    sf2.swap = Some(swap_record(SwapPhase::RolledBack));
    assert!(!healthy_on(&mut sf2, 12, Start::AfterUpdate));
}
