//! A top-level window that is never shown, for `GetForWindow` (SMTC). The event loop of the
//! main thread, which creates it, pumps its messages.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW,
    WS_OVERLAPPED,
};
use windows::core::w;

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: forwards a message of our own window unchanged.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

pub fn create() -> windows::core::Result<isize> {
    // SAFETY: a static class name and procedure; the window lives as long as the process.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: w!("MixtapeEngineSmtc"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class.lpszClassName,
            w!("Mixtape"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        debug_assert!(!IsWindowVisible(hwnd).as_bool());
        Ok(hwnd.0 as isize)
    }
}
