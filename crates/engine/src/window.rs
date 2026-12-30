//! A top-level window that is never shown, for `GetForWindow` (SMTC). The event loop of the
//! main thread, which creates it, pumps its messages.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::w;

/// The id Windows files the engine's media entry and windows under; the island registers
/// its name and icon.
const AUMID: windows::core::PCWSTR = w!("Reva1v.DropletIsland.Mixtape");

/// Before the first window: Windows reads the id when a window appears.
pub fn identify() -> windows::core::Result<()> {
    // SAFETY: a static, terminated string.
    unsafe { SetCurrentProcessExplicitAppUserModelID(AUMID) }
}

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
        Ok(hwnd.0 as isize)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::GetCurrentProcessExplicitAppUserModelID;

    #[test]
    fn the_process_takes_the_island_s_id() {
        super::identify().unwrap();
        // SAFETY: the returned string is ours to free, once.
        unsafe {
            let id = GetCurrentProcessExplicitAppUserModelID().unwrap();
            assert_eq!(id.to_string().unwrap(), "Reva1v.DropletIsland.Mixtape");
            CoTaskMemFree(Some(id.0.cast()));
        }
    }
}
