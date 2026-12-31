//! Gleanash desktop backend: the open library, worker, sync, pairing,
//! membership, DPAPI and the command dispatcher used by the Tauri app.

/// Does this build read the test runs' environment variables (`GLEANASH_TEST_*`) at all? Debug
/// builds and builds with the `test-hooks` feature (the release-profile shell of the window suites,
/// tools/sweep.mjs); never a release (packaging/build-release.ps1 checks the exe).
pub const TEST_HOOKS: bool = cfg!(any(debug_assertions, feature = "test-hooks"));

/// A test run: [`TEST_HOOKS`], `GLEANASH_TEST_CONTROL=1` and a separate profile (`GLEANASH_APPDATA`).
pub fn test_mode() -> bool {
    TEST_HOOKS && std::env::var("GLEANASH_TEST_CONTROL").as_deref() == Ok("1") && std::env::var_os("GLEANASH_APPDATA").is_some_and(|v| !v.is_empty())
}

#[macro_use]
pub mod i18n;
pub mod listing;
mod names;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod apple;
#[cfg(target_os = "ios")]
pub mod ios;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod macbookmark;
#[cfg(target_os = "macos")]
pub mod macclip;
#[cfg(target_os = "macos")]
pub mod macshell;
pub mod archive;
pub mod backend;
pub mod backup;
pub mod clip;
pub mod config;
pub mod control;
pub mod crypto;
pub mod demo;
pub mod dpapi;
pub mod dragimage;
pub mod eagle;
pub use gleanash_core::embedlink;
pub mod erase;
pub mod export;
pub mod folder_import;
pub mod fetch;
pub mod hostid;
pub mod member;
pub mod moov;
pub mod newlib;
pub mod open;
pub mod pairing;
pub mod paper;
pub mod plaincopies;
pub mod recentlinks;
pub mod relaymove;
pub mod restore;
pub mod safety;
pub mod session;
pub mod shellthumb;
pub mod sync;
pub mod update;
pub mod update_swap;
pub mod wic;

#[cfg(test)]
mod session_bench;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod backup_tests;
#[cfg(test)]
mod newlib_tests;
#[cfg(test)]
mod restore_tests;
