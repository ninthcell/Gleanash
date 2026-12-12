//! The WebView2 Runtime the window needs.
//!
//! Gleanash ships as one exe with no installer, so nothing installs Microsoft Edge WebView2 for it. Windows 11 always
//! has the Runtime; Windows 10 usually does (Microsoft pushed it out with Edge and Microsoft 365), but not always:
//! LTSC/IoT editions, PCs kept offline or off Windows Update, a Runtime someone removed. Without it the window cannot
//! be made, and before this check the app then sat in the tray with no window and no word (the error went to a
//! console a windowed exe does not have). Now a start that wants a window asks first and, if the Runtime is missing,
//! says so in a Windows message box and offers Microsoft's own download.
//!
//! A start in the background (sign-in) does not ask: the tray and sync work without a webview. Opening the window
//! later from the tray asks then ([`crate::app::show_window`]).

/// Microsoft's Evergreen Bootstrapper (`MicrosoftEdgeWebview2Setup.exe`, ~2 MB, signed by Microsoft): it fetches and
/// installs the Runtime for this PC's architecture. Microsoft's link (developer.microsoft.com/microsoft-edge/webview2,
/// "Evergreen Bootstrapper"), so the file is always the current one.
pub const DOWNLOAD_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// What a start does about the Runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The Runtime is there, or no window is wanted now: go on.
    Go,
    /// No Runtime and a window is wanted: tell the person and end.
    TellAndExit,
}

/// The decision, kept apart from Windows for the tests. `version`: what WebView2's loader reports (`None`: nothing
/// installed). `window_wanted`: false for `--background` and `--quit`.
pub fn at_start(version: Option<&str>, window_wanted: bool) -> Start {
    if !window_wanted || version.is_some_and(|v| !v.trim().is_empty()) {
        Start::Go
    } else {
        Start::TellAndExit
    }
}

/// The installed Runtime's version ("131.0.2903.70"), `None` when there is none. In test mode
/// `GLEANASH_TEST_NO_WEBVIEW2=1` pretends there is none, to see the message box on a PC that has it.
pub fn webview2_version() -> Option<String> {
    if crate::test_mode() && std::env::var("GLEANASH_TEST_NO_WEBVIEW2").as_deref() == Ok("1") {
        return None;
    }
    tauri::webview_version().ok().filter(|v| !v.trim().is_empty())
}

/// The message box's text in the current language.
pub fn message() -> String {
    use gleanash::i18n::tr;
    format!("{}\n\n{}", tr("Gleanash 창을 열려면 Microsoft Edge WebView2 런타임이 필요한데, 이 PC에는 설치되어 있지 않습니다."), tr("Microsoft의 설치 파일을 지금 내려받을까요? 내려받은 파일을 실행해 설치한 뒤 Gleanash를 다시 실행하세요."))
}

/// Tell the person the Runtime is missing and, on "Yes", open Microsoft's download in the default browser. Blocks
/// until the box is closed (a modal box pumps its own messages, so the tray stays alive meanwhile).
pub fn tell_missing() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, SW_SHOWNORMAL};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(&message()), wide("Gleanash"));
        let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND) };
        if answer == IDYES {
            // Synchronously, on this thread: the caller may end the process right after.
            let (verb, url) = (wide("open"), wide(DOWNLOAD_URL));
            unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
        }
    }
    #[cfg(not(windows))]
    eprintln!("{}\n{DOWNLOAD_URL}", message());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_without_the_runtime_tells_only_when_a_window_is_wanted() {
        assert_eq!(at_start(Some("131.0.2903.70"), true), Start::Go);
        assert_eq!(at_start(None, true), Start::TellAndExit);
        assert_eq!(at_start(Some(" "), true), Start::TellAndExit);
        // Sign-in start: the tray and sync work without a webview.
        assert_eq!(at_start(None, false), Start::Go);
    }

    #[test]
    fn the_download_is_microsofts_https_link() {
        assert!(DOWNLOAD_URL.starts_with("https://go.microsoft.com/"));
    }
    // The message's translations: `i18n::tests::every_text_is_translated_with_the_same_values` reads this folder too.
}
