//! Windows pieces of the shell: start with Windows, session end (log off, shut down), the
//! process tree (WebView2 children, memory) and dragging files out.

pub use imp::*;

/// The window's own OLE drop target. Elsewhere the window takes no drops of its own yet.
#[cfg(windows)]
pub mod drop_target;

/// What lies under the pointer when a drag was dropped somewhere other than this window: the shell (Explorer's
/// folder windows and the desktop: it copies the file) or any other program (which may keep a reference to it).
/// Anything unknown counts as an app: leaving the file is safer than losing it.
pub fn classify_drop_target(exe_name: Option<&str>) -> gleanash::control::DragTarget {
    use gleanash::control::DragTarget;
    match exe_name {
        Some(name) if name.rsplit(['\\', '/']).next().unwrap_or(name).eq_ignore_ascii_case("explorer.exe") => DragTarget::Shell,
        _ => DragTarget::App,
    }
}

pub const RUN_VALUE: &str = "Gleanash";
#[cfg(windows)]
const LEGACY_BETA_RUN_VALUE: &str = "Gleanash Beta";

/// The Run value this process may write: the real one, or with a separate
/// profile only a test's own (`GLEANASH_TEST_RUN_VALUE=GleanashTest…`, not read by a release build), never the person's.
pub fn run_value() -> Option<String> {
    if crate::profile().is_some() {
        if !gleanash::TEST_HOOKS {
            return None;
        }
        return std::env::var("GLEANASH_TEST_RUN_VALUE").ok().filter(|v| v.starts_with("GleanashTest"));
    }
    Some(RUN_VALUE.into())
}

/// An address the shell may hand to the default browser: `https://` only, one line, no spaces or quotes.
/// (The update's download page; the page asks through `shell open_url`.)
pub fn check_url(url: &str) -> Result<&str, String> {
    let ok = url.len() > "https://x".len() && url.len() <= 2000 && url.starts_with("https://") && !url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"' || c == '<' || c == '>');
    if ok { Ok(url) } else { Err("not an https address".into()) }
}

/// The command Windows runs at sign-in: this program, in the tray.
pub fn run_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // A program that was just swapped out (running as `<exe>.old` for a moment) must not write its temporary name.
    let name = exe.to_string_lossy();
    let exe = [".old", ".bad", ".new"].iter().find_map(|s| name.strip_suffix(s)).map(std::path::PathBuf::from).unwrap_or(exe);
    Ok(format!("\"{}\" --background", exe.display()))
}

/// `GLEANASH_DRAG_TRACE=1`: each step of a drag out is appended to `%TEMP%\gleanash-drag-trace.log`
/// (times, counts and results only; no names or paths), for finding why a drag out does nothing on
/// a person's PC.
pub fn drag_trace(line: std::fmt::Arguments) {
    use std::io::Write;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("GLEANASH_DRAG_TRACE").is_some_and(|v| v == "1")) {
        return;
    }
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("gleanash-drag-trace.log")) {
        let _ = writeln!(f, "{at} {line}");
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// A notification from the tray icon Tauri made (`hwnd`: its window): the
    /// balloon of NOTIFYICONDATA, which Windows 10/11 show as a notification with
    /// the app's icon. Tauri's tray has no such call; the icon's id is the
    /// `tray-icon` crate's counter (1 for the first icon of the process), so the
    /// first ids are tried until Windows takes one (a wrong id is refused).
    pub fn tray_balloon(hwnd: isize, title: &str, body: &str) -> bool {
        use windows_sys::Win32::UI::Shell::*;
        let copy = |dst: &mut [u16], s: &str| {
            let mut i = 0;
            for c in s.encode_utf16().take(dst.len() - 1) {
                dst[i] = c;
                i += 1;
            }
            dst[i] = 0;
        };
        for id in 1..=16u32 {
            let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            d.hWnd = hwnd as HWND;
            d.uID = id;
            d.uFlags = NIF_INFO;
            copy(&mut d.szInfoTitle, title);
            copy(&mut d.szInfo, body);
            // No big "i": the notification carries the app's icon.
            d.dwInfoFlags = NIIF_NONE | NIIF_RESPECT_QUIET_TIME;
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) } != 0 {
                return true;
            }
        }
        false
    }

    /// The tray icon's callback message (the `tray-icon` crate's `WM_USER_TRAYICON`) and the notification code of a
    /// click on a balloon (`NIN_BALLOONUSERCLICK`; the icon has no `NOTIFYICON_VERSION_4`, so `lparam` is the code).
    const WM_TRAY_CALLBACK: u32 = 6002;
    const NIN_BALLOONUSERCLICK: u32 = 0x0405;
    static BALLOON_CLICK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

    unsafe extern "system" fn balloon_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        use windows_sys::Win32::UI::Shell::DefSubclassProc;
        if msg == WM_TRAY_CALLBACK && (lparam as u32 & 0xffff) == NIN_BALLOONUSERCLICK {
            if let Some(f) = BALLOON_CLICK.get() {
                f();
            }
            return 0;
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// Call `f` when the person clicks a notification of the tray icon (`hwnd`: the icon's window). Must run on the
    /// thread that made the window. The tray crate ignores the click; without this the notice would open nothing.
    pub fn on_balloon_click(hwnd: isize, f: impl Fn() + Send + Sync + 'static) -> bool {
        use windows_sys::Win32::UI::Shell::SetWindowSubclass;
        let _ = BALLOON_CLICK.set(Box::new(f));
        unsafe { SetWindowSubclass(hwnd as HWND, Some(balloon_proc), 1, 0) != 0 }
    }

    /// Tests: what Windows sends when a notification is clicked (an application message to the tray icon's own window).
    pub fn test_balloon_click(hwnd: isize) -> bool {
        unsafe { PostMessageW(hwnd as HWND, WM_TRAY_CALLBACK, 1, NIN_BALLOONUSERCLICK as LPARAM) != 0 }
    }

    // ---- the window's opacity (the board's slider)
    //
    // A layered window drawn with one alpha (`SetLayeredWindowAttributes`, `LWA_ALPHA`); the WebView2 child is drawn
    // with it. tao writes the whole extended style again on every change of its own flags (maximize, always on top,
    // click-through off, ...) and so would drop `WS_EX_LAYERED`, and with it the alpha; the subclass keeps the bit
    // while the window is not opaque, so the alpha stays.

    /// The alpha the window should have (255: opaque, the subclass does nothing).
    static ALPHA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(255);

    unsafe extern "system" fn alpha_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        use windows_sys::Win32::UI::Shell::DefSubclassProc;
        if msg == WM_STYLECHANGING && wparam as i32 == GWL_EXSTYLE && ALPHA.load(std::sync::atomic::Ordering::Relaxed) < 255 {
            let s = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
            s.styleNew |= WS_EX_LAYERED;
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// The window `hwnd` drawn with `alpha` (255: opaque). Must run on the thread that made the window.
    /// Opaque again, the window stays layered only while tao needs it (click-through: `WS_EX_TRANSPARENT`).
    pub fn set_opacity(hwnd: isize, alpha: u8) -> bool {
        use windows_sys::Win32::UI::Shell::SetWindowSubclass;
        let h = hwnd as HWND;
        ALPHA.store(alpha, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            if SetWindowSubclass(h, Some(alpha_proc), 2, 0) == 0 {
                return false;
            }
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if alpha < 255 {
                if ex & WS_EX_LAYERED == 0 {
                    SetWindowLongW(h, GWL_EXSTYLE, (ex | WS_EX_LAYERED) as i32);
                }
                return SetLayeredWindowAttributes(h, 0, alpha, LWA_ALPHA) != 0;
            }
            if ex & WS_EX_LAYERED != 0 {
                SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
                if ex & WS_EX_TRANSPARENT == 0 {
                    SetWindowLongW(h, GWL_EXSTYLE, (ex & !WS_EX_LAYERED) as i32);
                }
            }
            true
        }
    }

    /// An https address in the default browser (`check_url` decides what is allowed).
    pub fn open_url(url: &str) -> Result<(), String> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let url = super::check_url(url)?;
        let r = unsafe { ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
        if (r as isize) > 32 { Ok(()) } else { Err(format!("the browser did not start ({})", r as isize)) }
    }

    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

    /// The value `name` under HKCU\…\Run.
    pub fn run_entry(name: &str) -> Option<String> {
        unsafe {
            let mut k: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, KEY_QUERY_VALUE, &mut k) != 0 {
                return None;
            }
            let mut buf = vec![0u16; 2048];
            let mut len = (buf.len() * 2) as u32;
            let mut ty = 0u32;
            let r = RegQueryValueExW(k, wide(name).as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len);
            RegCloseKey(k);
            if r != 0 || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
                return None;
            }
            let n = (len as usize / 2).min(buf.len());
            Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
        }
    }

    fn set_run_entry(name: &str, cmd: Option<&str>) -> Result<(), String> {
        unsafe {
            let mut k: HKEY = std::ptr::null_mut();
            let r = RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut k);
            if r != 0 {
                return Err(format!("registry error {r}"));
            }
            let n = wide(name);
            let r = match cmd {
                Some(c) => {
                    let w = wide(c);
                    RegSetValueExW(k, n.as_ptr(), 0, REG_SZ, w.as_ptr() as *const u8, (w.len() * 2) as u32)
                }
                None => RegDeleteValueW(k, n.as_ptr()),
            };
            RegCloseKey(k);
            if r != 0 && !(cmd.is_none() && r == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND) {
                return Err(format!("registry error {r}"));
            }
        }
        Ok(())
    }

    /// The app's Run entry, if this process may have one.
    pub fn autostart_entry() -> Option<String> {
        run_entry(&run_value()?)
    }

    /// Make the Run entry follow the setting and this program's
    /// current place (rewritten if the program moved). Whether it changed.
    pub fn autostart_apply(on: bool) -> Result<bool, String> {
        let Some(name) = run_value() else { return Ok(false) };
        let want = if on { Some(run_command()?) } else { None };
        if run_entry(&name) == want {
            return Ok(false);
        }
        set_run_entry(&name, want.as_deref())?;
        Ok(true)
    }

    /// "Erase from this PC": the Run entry goes, with the former beta entry. Only this process's own value
    /// (`run_value`): a test profile never touches the person's. Whether a value was there.
    pub fn autostart_remove_all() -> Result<bool, String> {
        let Some(name) = run_value() else { return Ok(false) };
        let had = run_entry(&name).is_some();
        set_run_entry(&name, None)?;
        if crate::profile().is_none() {
            set_run_entry(LEGACY_BETA_RUN_VALUE, None)?;
        }
        Ok(had)
    }

    /// Adopt either previous registration. Write the canonical value before
    /// deleting the beta value so a failed upgrade can safely retry.
    pub fn migrate_autostart() -> Result<bool, String> {
        if crate::profile().is_some() {
            return Ok(false);
        }
        let legacy = run_entry(LEGACY_BETA_RUN_VALUE).is_some();
        if !legacy && run_entry(RUN_VALUE).is_none() {
            return Ok(false);
        }
        autostart_apply(true)?;
        if legacy {
            set_run_entry(LEGACY_BETA_RUN_VALUE, None)?;
        }
        Ok(true)
    }

    // ---- Windows 11 snap layouts over the page-drawn maximize button
    //
    // The flyout appears when the system's hit test of the point under the
    // pointer answers HTMAXBUTTON. The page's button lies inside the WebView2
    // child (another process; its hit test is always HTCLIENT), so the shell
    // puts a small input-sink window of its own over that button: a child of
    // the app window, layered and almost fully transparent (alpha 1/255, the
    // page's button shows through), on top of the webview. It answers
    // HTMAXBUTTON, tells the page when the pointer is over it (the page draws
    // the hover) and maximizes / restores the app window on a click.

    /// The app icon tauri-build puts in the executable (tauri's `WINDOWS_APP_ICON_RESOURCE_ID`).
    const APP_ICON_RESOURCE: u16 = 32512;
    /// Icons loaded for `set_window_icons`, by pixel size, kept for the process (a few at most).
    static ICONS: std::sync::Mutex<Vec<(i32, isize)>> = std::sync::Mutex::new(Vec::new());

    /// The executable's own icon on `hwnd`, at the sizes Windows draws for its DPI:
    /// the small one (Task Manager's window row, Alt+Tab) and the big one.
    /// tao sets one 32 px icon it builds with `CreateIcon` from an AND mask of one
    /// byte per pixel where Windows reads one bit, so the 16 px drawing of it
    /// showed a broken picture. The icon file's own sizes replace it.
    pub fn set_window_icons(hwnd: isize) {
        unsafe {
            let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd as HWND).max(96);
            for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                let size = windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi(metric, dpi);
                if size <= 0 {
                    continue;
                }
                let icon = {
                    let mut icons = ICONS.lock().unwrap_or_else(|e| e.into_inner());
                    match icons.iter().find(|(s, _)| *s == size) {
                        Some(&(_, h)) => h,
                        None => {
                            let h = LoadImageW(GetModuleHandleW(std::ptr::null()), APP_ICON_RESOURCE as usize as *const u16, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) as isize;
                            if h != 0 {
                                icons.push((size, h));
                            }
                            h
                        }
                    }
                };
                if icon != 0 {
                    SendMessageW(hwnd as HWND, WM_SETICON, kind as WPARAM, icon as LPARAM);
                }
            }
        }
    }

    pub const SNAP_CLASS: &str = "Gleanash.Beta.SnapMax";
    static SNAP_HOVER: OnceLock<Box<dyn Fn(bool) + Send + Sync>> = OnceLock::new();
    static SNAP_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0); // bit 0 hover, bit 1 pressed

    /// Make the sink over `parent`'s maximize button (call on the window's thread). Returns its handle (0: none).
    pub fn snap_overlay(parent: isize, on_hover: impl Fn(bool) + Send + Sync + 'static) -> isize {
        let _ = SNAP_HOVER.set(Box::new(on_hover));
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::*;
            let hinst = GetModuleHandleW(std::ptr::null());
            let class = wide(SNAP_CLASS);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(snap_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: GetStockObject(BLACK_BRUSH) as _,
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc); // a second window: already registered, fine
            let h = CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE, class.as_ptr(), std::ptr::null(), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS, 0, 0, 1, 1, parent as HWND, std::ptr::null_mut(), hinst, std::ptr::null());
            if h.is_null() {
                return 0;
            }
            SetLayeredWindowAttributes(h, 0, 1, LWA_ALPHA);
            snap_place(h as isize, parent);
            h as isize
        }
    }

    /// Put the sink where the page draws the maximize button: 46×32 logical px,
    /// the second from the right at the top (web/style.css `.cap-btn`), above the webview.
    pub fn snap_place(overlay: isize, parent: isize) {
        if overlay == 0 {
            return;
        }
        unsafe {
            let mut r: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            GetClientRect(parent as HWND, &mut r);
            let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(parent as HWND).max(96) as f64 / 96.0;
            let (w, h) = ((46.0 * dpi).round() as i32, (32.0 * dpi).round() as i32);
            SetWindowPos(overlay as HWND, HWND_TOP, r.right - 2 * w, 0, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    unsafe extern "system" fn snap_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        use std::sync::atomic::Ordering::Relaxed;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
        const WM_NCMOUSELEAVE: u32 = 0x02A2;
        let hover = |on: bool| {
            let was = SNAP_STATE.load(Relaxed) & 1 == 1;
            if was != on {
                if on { SNAP_STATE.fetch_or(1, Relaxed); } else { SNAP_STATE.store(0, Relaxed); }
                if let Some(f) = SNAP_HOVER.get() {
                    f(on);
                }
            }
        };
        match msg {
            WM_NCHITTEST => HTMAXBUTTON as LRESULT,
            WM_NCMOUSEMOVE => {
                if SNAP_STATE.load(Relaxed) & 1 == 0 {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
                    TrackMouseEvent(&mut t);
                }
                hover(true);
                0
            }
            WM_NCMOUSELEAVE => {
                hover(false);
                0
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                SNAP_STATE.fetch_or(2, Relaxed);
                0
            }
            WM_NCLBUTTONUP => {
                if SNAP_STATE.fetch_and(!2, Relaxed) & 2 != 0 {
                    let parent = GetParent(hwnd);
                    let cmd = if IsZoomed(parent) != 0 { SC_RESTORE } else { SC_MAXIMIZE };
                    PostMessageW(parent, WM_SYSCOMMAND, cmd as WPARAM, 0);
                }
                0
            }
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP | WM_MOUSEACTIVATE => {
                if msg == WM_MOUSEACTIVATE { MA_NOACTIVATE as LRESULT } else { 0 }
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    // ---- the Windows session ends (log off, restart, shut down)

    /// Class of the hidden window that hears the session end; its title is
    /// `gl-session-<pid>` (tests send it the two messages Windows sends).
    pub const SESSION_CLASS: &str = "Gleanash.Beta.SessionEnd";

    static ON_END: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
    static ON_CLIPBOARD: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
    static HIDDEN_WINDOW: std::sync::Once = std::sync::Once::new();

    /// A hidden top-level window on its own thread (message-only windows do
    /// not get the end-of-session broadcast; the app window may not exist
    /// while the app sits in the tray). On `WM_ENDSESSION` it runs `on_end`
    /// before answering: Windows ends the process right after that answer.
    pub fn watch_session_end(on_end: impl Fn() + Send + Sync + 'static) {
        if ON_END.set(Box::new(on_end)).is_err() {
            return;
        }
        hidden_window();
    }

    /// The same hidden window hears the clipboard change (`AddClipboardFormatListener`, `WM_CLIPBOARDUPDATE`) and
    /// runs `on_update` on its thread, so it must be quick and must not open the clipboard itself
    /// One listener per process.
    pub fn watch_clipboard(on_update: impl Fn() + Send + Sync + 'static) {
        if ON_CLIPBOARD.set(Box::new(on_update)).is_err() {
            return;
        }
        hidden_window();
    }

    /// Start the hidden window once, whichever of the two listeners asks first.
    fn hidden_window() {
        let mut started = false;
        HIDDEN_WINDOW.call_once(|| started = true);
        if !started {
            return;
        }
        let _ = std::thread::Builder::new().name("session-end".into()).spawn(|| unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let class = wide(SESSION_CLASS);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(session_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let title = wide(&format!("gl-session-{}", std::process::id()));
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
            if hwnd.is_null() {
                return;
            }
            // Refused only when the window is not ours to register (it is): then nothing is heard, as before.
            windows_sys::Win32::System::DataExchange::AddClipboardFormatListener(hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }

    unsafe extern "system" fn session_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_CLIPBOARDUPDATE => {
                if let Some(f) = ON_CLIPBOARD.get() {
                    f();
                }
                0
            }
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => {
                if wp != 0 {
                    if let Some(f) = ON_END.get() {
                        let reason = wide("Gleanash is closing its library");
                        windows_sys::Win32::System::Shutdown::ShutdownBlockReasonCreate(hwnd, reason.as_ptr());
                        f();
                        windows_sys::Win32::System::Shutdown::ShutdownBlockReasonDestroy(hwnd);
                    }
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    // ---- processes

    /// (pid, parent, exe name) of every process.
    fn snapshot() -> Vec<(u32, u32, String)> {
        use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
        let mut all = vec![];
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return all;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut e) != 0 {
                loop {
                    let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                    all.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
                    if Process32NextW(snap, &mut e) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        all
    }

    /// `root` and all its descendants: (pid, exe).
    pub fn tree(root: u32) -> Vec<(u32, String)> {
        let all = snapshot();
        let mut set = vec![root];
        let mut i = 0;
        while i < set.len() {
            let p = set[i];
            for (pid, ppid, _) in &all {
                if *ppid == p && *pid != 0 && !set.contains(pid) {
                    set.push(*pid);
                }
            }
            i += 1;
        }
        set.into_iter().filter_map(|p| all.iter().find(|x| x.0 == p).map(|x| (p, x.2.clone()))).collect()
    }

    /// This process's WebView2 processes (browser, renderer, GPU …).
    pub fn webview_children() -> Vec<u32> {
        tree(std::process::id()).into_iter().filter(|(_, n)| n.eq_ignore_ascii_case("msedgewebview2.exe")).map(|(p, _)| p).collect()
    }

    pub fn terminate(pid: u32) -> bool {
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if h.is_null() {
                return false;
            }
            let ok = TerminateProcess(h, 0) != 0;
            CloseHandle(h);
            ok
        }
    }

    /// Memory of this process and its children: private commit (MB), working sets (MB), count.
    pub fn memory() -> serde_json::Value {
        use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let (mut private, mut ws, mut n, mut each) = (0f64, 0f64, 0, vec![]);
        for (pid, name) in tree(std::process::id()) {
            unsafe {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if h.is_null() {
                    continue;
                }
                let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
                c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
                if GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) != 0 {
                    let (w, p) = (c.WorkingSetSize as f64 / 1048576.0, c.PrivateUsage as f64 / 1048576.0);
                    ws += w;
                    private += p;
                    n += 1;
                    each.push(serde_json::json!([name, pid, (p * 10.0).round() / 10.0]));
                }
                CloseHandle(h);
            }
        }
        serde_json::json!({"private_mb": (private * 10.0).round() / 10.0, "ws_mb": (ws * 10.0).round() / 10.0, "procs": n, "each": each})
    }

    // ---- drag out

    /// Drag these files out of the window (Explorer, mail, another app):
    /// the shell's own data object for the files (what Explorer drags) and
    /// `SHDoDragDrop`. Call on the window's (STA, OLE) thread while the mouse
    /// button is down. "copy" if dropped (with the drop target: shell or app),
    /// "none" if not, "released" when the button was already up (the drag is not
    /// started: started without a button, it would drop at once on whatever is
    /// under the pointer).
    ///
    /// The drag picture is set on the data object before the drag starts: `image` (the item's
    /// preview, `gleanash::dragimage`), else the generic icon of the first file's type. Left to
    /// itself the shell would take the picture from the copy, which writes a thumbnail of the
    /// decrypted file into Explorer's thumbnail cache.
    ///
    /// The drop source is ours ([`ButtonSource`]): the pointer was pressed in WebView2's window, which
    /// belongs to another process, so this thread's own view of the button (what the default
    /// source reads) may not have it down (cause D).
    pub fn drag_out(hwnd: isize, files: &[PathBuf], image: Option<&gleanash::dragimage::DragImage>, started: &dyn Fn()) -> Result<(&'static str, gleanash::control::DragTarget), String> {
        use gleanash::control::DragTarget;
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::Foundation::HWND as WHWND;
        use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IDataObject, CLSCTX_INPROC_SERVER};
        use windows::Win32::System::Ole::{IDropSource, DROPEFFECT_COPY, DROPEFFECT_NONE};
        use windows::Win32::UI::Shell::Common::ITEMIDLIST;
        use windows::Win32::UI::Shell::{IDragSourceHelper, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName, BHID_DataObject, CLSID_DragDropHelper};
        if files.is_empty() {
            return Err("nothing to drag".into());
        }
        let (physical, logical) = primary_button();
        super::drag_trace(format_args!("drag_out start: {} files, picture {}, button physical {physical} thread {logical}", files.len(), image.is_some()));
        if !physical && !logical {
            return Ok(("released", DragTarget::None));
        }
        unsafe {
            let mut pidls: Vec<*mut ITEMIDLIST> = vec![];
            let mut err = None;
            for f in files {
                let mut p: *mut ITEMIDLIST = std::ptr::null_mut();
                let name = HSTRING::from(f.as_os_str());
                match SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut p, 0, None) {
                    Ok(()) => pidls.push(p),
                    Err(e) => {
                        super::drag_trace(format_args!("drag_out: SHParseDisplayName failed: {e}"));
                        // No path: the copies' place is not shown to the person.
                        err = Some(e.to_string());
                        break;
                    }
                }
            }
            let result = match err {
                Some(e) => Err(e),
                None => {
                    let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
                    let source: IDropSource = ButtonSource { calls: std::cell::Cell::new(0) }.into();
                    let t0 = std::time::Instant::now();
                    let r = SHCreateShellItemArrayFromIDLists(&list)
                        .and_then(|arr| arr.BindToHandler::<_, IDataObject>(None, &BHID_DataObject))
                        .and_then(|data| {
                            // Best effort: with no picture of ours the shell makes its own (the file's thumbnail).
                            let mut set = false;
                            if let Some(bmp) = drag_bitmap(image, &files[0]) {
                                let helper: Option<IDragSourceHelper> = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
                                set = helper.is_some_and(|h| h.InitializeFromBitmap(&bmp.shdi(), &data).is_ok());
                                // The helper owns the bitmap once it took it.
                                if set {
                                    std::mem::forget(bmp);
                                }
                            }
                            super::drag_trace(format_args!("drag_out: data object ready, picture set {set}; SHDoDragDrop"));
                            started();
                            SHDoDragDrop(Some(WHWND(hwnd as _)), &data, &source, DROPEFFECT_COPY)
                        })
                        .map(|eff| if eff == DROPEFFECT_NONE { ("none", DragTarget::None) } else { ("copy", drop_target_at_cursor()) })
                        .map_err(|e| e.to_string());
                    super::drag_trace(format_args!("drag_out end: {r:?} after {} ms", t0.elapsed().as_millis()));
                    r
                }
            };
            for p in pidls {
                CoTaskMemFree(Some(p as *const _));
            }
            result
        }
    }

    /// The drop target under the cursor now: `WindowFromPoint` -> root window -> its process -> exe name
    /// ([`super::classify_drop_target`]). Anything that cannot be found counts as an app.
    fn drop_target_at_cursor() -> gleanash::control::DragTarget {
        use windows_sys::Win32::Foundation::POINT;
        let name = unsafe {
            let mut p = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut p) == 0 {
                return gleanash::control::DragTarget::App;
            }
            let under = WindowFromPoint(p);
            if under.is_null() {
                return gleanash::control::DragTarget::App;
            }
            let root = GetAncestor(under, GA_ROOT);
            let hwnd = if root.is_null() { under } else { root };
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return gleanash::control::DragTarget::App;
            }
            snapshot().into_iter().find(|(p, _, _)| *p == pid).map(|(_, _, n)| n)
        };
        super::classify_drop_target(name.as_deref())
    }

    /// Whether the primary mouse button is down on the hardware (any thread; `drag_watch`).
    pub fn primary_down() -> bool {
        primary_button().0
    }

    /// Whether the pointer is outside the window `hwnd` (its frame, in screen pixels); `None` when unknown.
    pub fn pointer_outside(hwnd: isize) -> Option<bool> {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        unsafe {
            let mut p = POINT { x: 0, y: 0 };
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if GetCursorPos(&mut p) == 0 || GetWindowRect(hwnd as HWND, &mut r) == 0 {
                return None;
            }
            Some(p.x < r.left || p.x >= r.right || p.y < r.top || p.y >= r.bottom)
        }
    }

    /// Where the pointer is in the window `hwnd` (client pixels) when the window under it is that window or one
    /// of its own (the webview's); `None` over anything else (another program, the desktop, a window above).
    pub fn pointer_in_window(hwnd: isize) -> Option<(i32, i32)> {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
        unsafe {
            let mut p = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut p) == 0 {
                return None;
            }
            let under = WindowFromPoint(p);
            if under.is_null() || GetAncestor(under, GA_ROOT) != hwnd as HWND {
                return None;
            }
            (ScreenToClient(hwnd as HWND, &mut p) != 0).then_some((p.x, p.y))
        }
    }

    /// Whether the primary mouse button is down: as the hardware has it (`GetAsyncKeyState`; the
    /// physical button that is primary, so swapped buttons count), and as this thread's input state has it.
    fn primary_button() -> (bool, bool) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_LBUTTON, VK_RBUTTON};
        unsafe {
            let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
            let physical = GetAsyncKeyState(if swapped { VK_RBUTTON } else { VK_LBUTTON } as i32) as u16 & 0x8000 != 0;
            // GetKeyState is logical: VK_LBUTTON is the primary button whichever physical one it is.
            let logical = GetKeyState(VK_LBUTTON as i32) as u16 & 0x8000 != 0;
            (physical, logical)
        }
    }

    /// The drag's drop source: Esc cancels; the drop happens when the primary button is up both in the
    /// drag loop's key state and on the hardware. The default source reads the key state alone, which this
    /// thread may never have seen go down (the press went to WebView2's window, in another process).
    #[windows_core::implement(windows::Win32::System::Ole::IDropSource)]
    struct ButtonSource {
        calls: std::cell::Cell<u32>,
    }

    impl windows::Win32::System::Ole::IDropSource_Impl for ButtonSource_Impl {
        fn QueryContinueDrag(&self, escape: windows::core::BOOL, keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS) -> windows::core::HRESULT {
            use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, S_OK};
            use windows::Win32::System::SystemServices::MK_LBUTTON;
            let n = self.calls.get() + 1;
            self.calls.set(n);
            let (physical, _) = primary_button();
            let looped = keys.0 & MK_LBUTTON.0 != 0;
            if n == 1 {
                super::drag_trace(format_args!("drag loop: first check, button loop {looped} physical {physical}"));
            }
            if escape.as_bool() {
                super::drag_trace(format_args!("drag loop: Esc after {n} checks"));
                return DRAGDROP_S_CANCEL;
            }
            if !looped && !physical {
                super::drag_trace(format_args!("drag loop: button up after {n} checks"));
                return DRAGDROP_S_DROP;
            }
            S_OK
        }

        fn GiveFeedback(&self, _effect: windows::Win32::System::Ole::DROPEFFECT) -> windows::core::HRESULT {
            windows::Win32::Foundation::DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    /// A 32-bit bitmap with per-pixel alpha for the shell's drag picture; deleted on drop unless
    /// the shell took it.
    struct DragBitmap {
        bmp: windows::Win32::Graphics::Gdi::HBITMAP,
        w: i32,
        h: i32,
    }

    impl DragBitmap {
        fn shdi(&self) -> windows::Win32::UI::Shell::SHDRAGIMAGE {
            use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
            windows::Win32::UI::Shell::SHDRAGIMAGE {
                sizeDragImage: SIZE { cx: self.w, cy: self.h },
                // The pointer holds the picture at its middle.
                ptOffset: POINT { x: self.w / 2, y: self.h / 2 },
                hbmpDragImage: self.bmp,
                // CLR_NONE: the picture carries its own alpha.
                crColorKey: COLORREF(0xFFFF_FFFF),
            }
        }
    }

    impl Drop for DragBitmap {
        fn drop(&mut self) {
            use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            }
        }
    }

    /// The bitmap for `image` (premultiplied BGRA, top row first), or for the generic icon of `first`'s
    /// file type when there is no image.
    fn drag_bitmap(image: Option<&gleanash::dragimage::DragImage>, first: &std::path::Path) -> Option<DragBitmap> {
        let icon;
        let (w, h, bgra): (u32, u32, &[u8]) = match image {
            Some(i) if i.width > 0 && i.height > 0 && i.bgra.len() == (i.width * i.height * 4) as usize => (i.width, i.height, &i.bgra),
            _ => {
                icon = type_icon(first)?;
                (icon.0, icon.1, &icon.2)
            }
        };
        unsafe { bitmap_from_bgra(w, h, bgra) }
    }

    /// The pixels of the system's large icon for the type of `file`, taken from the extension alone
    /// (`SHGFI_USEFILEATTRIBUTES`: the file is never opened, so no thumbnail is asked for).
    fn type_icon(file: &std::path::Path) -> Option<(u32, u32, Vec<u8>)> {
        use windows::core::PCWSTR;
        use windows::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ};
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
        use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES};
        use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};
        let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_else(|| "file".into());
        let name: Vec<u16> = ext.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let mut fi = SHFILEINFOW::default();
            let r = SHGetFileInfoW(PCWSTR(name.as_ptr()), FILE_ATTRIBUTE_NORMAL, Some(&mut fi), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES);
            if r == 0 || fi.hIcon.is_invalid() {
                return None;
            }
            let mut ii = ICONINFO::default();
            let got = GetIconInfo(fi.hIcon, &mut ii).is_ok();
            let mut out = None;
            if got {
                let mut bm = BITMAP::default();
                if !ii.hbmColor.is_invalid() && GetObjectW(HGDIOBJ(ii.hbmColor.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) != 0 {
                    let (w, h) = (bm.bmWidth.max(0) as u32, bm.bmHeight.max(0) as u32);
                    if w > 0 && h > 0 && w <= 256 && h <= 256 {
                        let mut bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
                        let mut px = vec![0u8; (w * h * 4) as usize];
                        let dc = GetDC(None);
                        let lines = GetDIBits(dc, ii.hbmColor, 0, h, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
                        // The mask (1 = transparent), for an icon whose colour bitmap has no alpha.
                        let mut mask = vec![0u8; (w * h * 4) as usize];
                        let mlines = if ii.hbmMask.is_invalid() { 0 } else { GetDIBits(dc, ii.hbmMask, 0, h, Some(mask.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS) };
                        ReleaseDC(None, dc);
                        if lines as u32 == h {
                            if px.chunks_exact(4).all(|p| p[3] == 0) {
                                for (i, p) in px.chunks_exact_mut(4).enumerate() {
                                    let transparent = mlines as u32 == h && mask[i * 4] != 0;
                                    p[3] = if transparent { 0 } else { 255 };
                                    if transparent {
                                        p[..3].fill(0);
                                    }
                                }
                            }
                            out = Some((w, h, px));
                        }
                    }
                }
                if !ii.hbmColor.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
                }
                if !ii.hbmMask.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
                }
            }
            let _ = DestroyIcon(fi.hIcon);
            out
        }
    }

    /// A 32-bit DIB section holding premultiplied BGRA pixels given top row first.
    ///
    /// # Safety
    /// `bgra` must hold `w * h * 4` bytes.
    unsafe fn bitmap_from_bgra(w: u32, h: u32, bgra: &[u8]) -> Option<DragBitmap> {
        use windows::Win32::Graphics::Gdi::{CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
        if w == 0 || h == 0 || bgra.len() != (w * h * 4) as usize {
            return None;
        }
        // Bottom-up (a positive height), as the shell's own drag pictures are.
        let bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: h as i32, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            return None;
        }
        let stride = (w * 4) as usize;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, stride * h as usize);
        for (row, src) in bgra.chunks_exact(stride).enumerate() {
            let at = (h as usize - 1 - row) * stride;
            dst[at..at + stride].copy_from_slice(src);
        }
        Some(DragBitmap { bmp, w: w as i32, h: h as i32 })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::PathBuf;
    pub const SESSION_CLASS: &str = "";
    pub fn run_entry(_name: &str) -> Option<String> {
        None
    }
    pub fn autostart_entry() -> Option<String> {
        None
    }
    /// macOS: the login item (`SMAppService`, src/mac.rs). Whether it changed. Elsewhere there is none.
    pub fn autostart_apply(_on: bool) -> Result<bool, String> {
        #[cfg(target_os = "macos")]
        {
            let was = crate::mac::login_item_status() == crate::mac::LoginItem::On;
            let now = crate::mac::login_item_set(_on)? == crate::mac::LoginItem::On;
            return Ok(was != now);
        }
        #[cfg(not(target_os = "macos"))]
        Ok(false)
    }
    /// "Erase from this Mac": the login item goes (a bundle that is erased must not stay in System Settings). Whether there was one.
    pub fn autostart_remove_all() -> Result<bool, String> {
        #[cfg(target_os = "macos")]
        {
            let had = matches!(crate::mac::login_item_status(), crate::mac::LoginItem::On | crate::mac::LoginItem::NeedsApproval);
            if had {
                crate::mac::login_item_set(false)?;
            }
            return Ok(had);
        }
        #[cfg(not(target_os = "macos"))]
        Ok(false)
    }
    pub fn migrate_autostart() -> Result<bool, String> {
        Ok(false)
    }
    pub fn watch_session_end(_on_end: impl Fn() + Send + Sync + 'static) {}
    /// macOS has no notification for a pasteboard change: a thread reads `changeCount` every second and calls `on_update`
    /// when it moved (`gleanash::clip::watch`). One watch per process.
    pub fn watch_clipboard(on_update: impl Fn() + Send + Sync + 'static) {
        #[cfg(target_os = "macos")]
        {
            static WATCH: std::sync::OnceLock<gleanash::clip::Watch> = std::sync::OnceLock::new();
            WATCH.get_or_init(|| gleanash::clip::watch(gleanash::clip::WATCH_EVERY, gleanash::clip::sequence, on_update));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = on_update;
    }
    pub fn tree(_root: u32) -> Vec<(u32, String)> {
        vec![]
    }
    pub fn webview_children() -> Vec<u32> {
        vec![]
    }
    pub fn terminate(_pid: u32) -> bool {
        false
    }
    pub fn memory() -> serde_json::Value {
        serde_json::json!({})
    }
    pub fn pointer_in_window(_hwnd: isize) -> Option<(i32, i32)> {
        None
    }
    pub fn drag_out(_hwnd: isize, _files: &[PathBuf], _image: Option<&gleanash::dragimage::DragImage>, _started: &dyn Fn()) -> Result<(&'static str, gleanash::control::DragTarget), String> {
        Err("not on this system".into())
    }
    pub fn primary_down() -> bool {
        false
    }
    pub fn pointer_outside(_hwnd: isize) -> Option<bool> {
        None
    }
    pub fn tray_balloon(_hwnd: isize, _title: &str, _body: &str) -> bool {
        false
    }
    pub fn on_balloon_click(_hwnd: isize, _f: impl Fn() + Send + Sync + 'static) -> bool {
        false
    }
    pub fn test_balloon_click(_hwnd: isize) -> bool {
        false
    }
    pub fn open_url(url: &str) -> Result<(), String> {
        let url = super::check_url(url)?;
        // macOS: NSWorkspace (no `open` child process: the sandbox refuses it).
        #[cfg(target_os = "macos")]
        {
            if cfg!(test) || gleanash::macshell::open(url) {
                return Ok(());
            }
            Err("the browser did not start".into())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = url;
            Err("not on this system".into())
        }
    }
    pub fn snap_overlay(_parent: isize, _on_hover: impl Fn(bool) + Send + Sync + 'static) -> isize {
        0
    }
    pub fn snap_place(_overlay: isize, _parent: isize) {}
    pub fn set_window_icons(_hwnd: isize) {}
    pub fn set_opacity(_hwnd: isize, _alpha: u8) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gleanash::control::DragTarget;

    #[test]
    fn a_drop_target_is_shell_only_for_explorer_and_app_for_anything_unknown() {
        assert_eq!(classify_drop_target(Some("explorer.exe")), DragTarget::Shell);
        assert_eq!(classify_drop_target(Some("Explorer.EXE")), DragTarget::Shell);
        assert_eq!(classify_drop_target(Some(r"C:\Windows\explorer.exe")), DragTarget::Shell);
        assert_eq!(classify_drop_target(Some("AfterFX.exe")), DragTarget::App);
        assert_eq!(classify_drop_target(Some("notepad.exe")), DragTarget::App);
        assert_eq!(classify_drop_target(Some("explorer.exe.bak")), DragTarget::App);
        assert_eq!(classify_drop_target(Some("")), DragTarget::App);
        assert_eq!(classify_drop_target(None), DragTarget::App);
    }
}
