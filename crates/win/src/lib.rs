//! Windows shell integration: media overlay / media keys (SMTC) and the taskbar
//! thumbnail toolbar, DPAPI for stored secrets and the start-with-Windows entry. On other
//! targets everything compiles to no-ops.

pub mod autostart;
#[cfg(windows)]
pub mod dpapi;
mod glyph;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
mod smtc;
#[cfg(windows)]
mod thumbbar;

#[cfg(windows)]
pub use smtc::Smtc;
#[cfg(windows)]
pub use thumbbar::ThumbBar;

#[cfg(not(windows))]
pub use stub::{Smtc, ThumbBar};

/// A transport command from media keys, the media overlay or the thumbnail toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    Seek { position_ms: u64 },
}

/// The two-letter code of the Windows display language (`ru`, `uk`, `en`…); empty when
/// it is not one the app knows about.
pub fn ui_language() -> &'static str {
    #[cfg(windows)]
    {
        // SAFETY: a plain Win32 query with no arguments.
        let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        // The low 10 bits are the primary language (LANG_RUSSIAN, LANG_UKRAINIAN…).
        match id & 0x3ff {
            0x09 => "en",
            0x19 => "ru",
            0x22 => "uk",
            0x23 => "be",
            _ => "",
        }
    }
    #[cfg(not(windows))]
    ""
}

/// Puts the calling thread in background mode (low CPU, I/O and memory priority) for
/// housekeeping that must not compete with playback or the UI. Use on a thread of its own.
pub fn enter_background_mode() {
    #[cfg(windows)]
    // SAFETY: plain Win32 calls on the current thread's pseudo-handle.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// Shows or hides the child windows of `parent` (an HWND) with the window class `class`.
/// Used for native overlays that a compact window layout must not have on top of it.
pub fn show_child_windows(parent: isize, class: &str, show: bool) {
    #[cfg(windows)]
    // SAFETY: plain Win32 calls; a stale or foreign handle only makes them fail.
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SW_HIDE, SW_SHOWNA, ShowWindow};
        use windows::core::{HSTRING, PCWSTR};
        let parent = HWND(parent as *mut _);
        let class = HSTRING::from(class);
        let mut after = None;
        while let Ok(child) = FindWindowExW(Some(parent), after, &class, PCWSTR::null()) {
            let _ = ShowWindow(child, if show { SW_SHOWNA } else { SW_HIDE });
            after = Some(child);
        }
    }
    #[cfg(not(windows))]
    let _ = (parent, class, show);
}

/// Where a snapped top-level window (`hwnd`) goes back to: its outer rect before Windows
/// Snap, in physical screen pixels (x, y, width, height). `None` when the window is not
/// snapped (sits where its normal rect is, or is maximized or minimized).
pub fn snap_restore_bounds(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    #[cfg(windows)]
    // SAFETY: plain Win32 calls with out-structs on the stack; a stale handle only makes
    // them fail.
    unsafe {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, GetWindowRect, IsIconic, IsZoomed, WINDOWPLACEMENT};
        let hwnd = HWND(hwnd as *mut _);
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut now = RECT::default();
        GetWindowPlacement(hwnd, &mut place).ok()?;
        GetWindowRect(hwnd, &mut now).ok()?;
        // The normal rect is in workspace coordinates: relative to the monitor's work area.
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).ok().ok()?;
        let (dx, dy) = (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top);
        let n = place.rcNormalPosition;
        let normal = (n.left + dx, n.top + dy, n.right - n.left, n.bottom - n.top);
        let current = (now.left, now.top, now.right - now.left, now.bottom - now.top);
        (normal != current && normal.2 > 0 && normal.3 > 0).then_some(normal)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// Whether the shell may be handed `url`: `http://` or `https://`, in any case. Anything else
/// (a file, a program, another app's scheme) Windows would open or run.
fn is_web_link(url: &str) -> bool {
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len()).is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    })
}

/// Opens an `http(s)://` link in the default browser. Returns whether the shell took it.
pub fn open_url(url: &str) -> bool {
    if !is_web_link(url) {
        return false;
    }
    #[cfg(windows)]
    // SAFETY: both strings outlive the call; no window handle is passed.
    unsafe {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{HSTRING, PCWSTR, w};
        let r = ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        // Values above 32 mean success.
        r.0 as usize > 32
    }
    #[cfg(not(windows))]
    false
}

/// A modal error box with an OK button, for failures before any window exists.
pub fn error_box(title: &str, text: &str) {
    #[cfg(windows)]
    // SAFETY: both strings outlive the call; no owner window.
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::HSTRING;
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONERROR);
    }
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}

/// A modal Yes/No question with a warning icon, for decisions before any window exists. `true`
/// when the user chose Yes; without Windows, or when the box cannot be shown, `false`.
pub fn ask_box(title: &str, text: &str) -> bool {
    #[cfg(windows)]
    // SAFETY: both strings outlive the call; no owner window.
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_YESNO, MessageBoxW};
        use windows::core::HSTRING;
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_YESNO | MB_ICONWARNING) == IDYES
    }
    #[cfg(not(windows))]
    {
        eprintln!("{title}: {text}");
        false
    }
}

/// Posts `WM_CLOSE` to a top-level window, so whatever subclasses it (tauri-plugin-frame's
/// snap overlay) tears itself down before the window goes.
pub fn post_close(hwnd: isize) {
    #[cfg(windows)]
    // SAFETY: a plain Win32 call; a stale handle only makes it fail.
    unsafe {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    #[cfg(not(windows))]
    let _ = hwnd;
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[cfg(windows)]
    #[error("windows: {0}")]
    Windows(#[from] windows::core::Error),
}

#[cfg(not(windows))]
mod stub {
    use super::{Error, MediaCommand};
    use std::path::Path;

    pub struct Smtc;

    impl Smtc {
        pub fn new(
            _hwnd: isize,
            _on_command: impl Fn(MediaCommand) + Send + Sync + 'static,
        ) -> Result<Self, Error> {
            Ok(Self)
        }
        pub fn set_metadata(
            &self,
            _title: &str,
            _artist: &str,
            _album: &str,
            _cover: Option<&Path>,
        ) -> Result<(), Error> {
            Ok(())
        }
        pub fn set_playback(&self, _playing: bool) -> Result<(), Error> {
            Ok(())
        }
        pub fn set_timeline(&self, _position_ms: u64, _duration_ms: u64) -> Result<(), Error> {
            Ok(())
        }
        pub fn clear(&self) -> Result<(), Error> {
            Ok(())
        }
    }

    pub struct ThumbBar;

    impl ThumbBar {
        pub fn install(
            _hwnd: isize,
            _on_command: impl Fn(MediaCommand) + Send + Sync + 'static,
        ) -> Result<Self, Error> {
            Ok(Self)
        }
        pub fn set_playing(&self, _playing: bool) -> Result<(), Error> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the check: `open_url` itself would start a browser.
    #[test]
    fn both_web_schemes_pass_in_any_case() {
        for url in [
            "https://www.last.fm/api/auth/?api_key=k&token=t",
            "http://creativecommons.org/licenses/by-sa/3.0/legalcode",
            "HTTPS://example.com",
            "Http://example.com/a?b=c#d",
        ] {
            assert!(is_web_link(url), "{url}");
        }
    }

    #[test]
    fn nothing_else_reaches_the_shell() {
        for url in [
            "",
            "http",
            "https:/x",
            "file:///C:/Windows/System32/calc.exe",
            r"C:\Windows\System32\calc.exe",
            r"\\server\share\run.exe",
            "calc.exe",
            "javascript:alert(1)",
            "mixtape://open",
            "ftp://example.com",
            " https://example.com",
            "httpx://example.com",
            "ссылка://example.com",
        ] {
            assert!(!is_web_link(url), "{url}");
        }
    }
}
