//! Windows: drop the title bar, cut the window to the panel's shape, drag it.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn hwnd(window: &impl HasWindowHandle) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// Gives the whole window to the app, even if the title-bar style gets restored.
unsafe extern "system" fn frameless(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    match msg {
        WM_NCCALCSIZE if w != 0 => 0, // no non-client area
        WM_NCACTIVATE => 1,           // never paint a caption
        WM_NCPAINT => 0,
        _ => unsafe { DefSubclassProc(h, msg, w, l) },
    }
}

/// Safe to call every frame: it only acts when the style or size changed.
pub fn shape(window: &impl HasWindowHandle, last: &mut (i32, i32)) {
    let Some(h) = hwnd(window) else { return };
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        if GetClientRect(h, &mut r) == 0 || r.right == 0 || (r.right, r.bottom) == *last { return; }
        if *last == (0, 0) { SetWindowSubclass(h, Some(frameless), 1, 0); }
        *last = (r.right, r.bottom);
        SetWindowLongPtrW(h, GWL_STYLE, (WS_POPUP | WS_VISIBLE | WS_MINIMIZEBOX | WS_CLIPSIBLINGS) as isize);
        SetWindowPos(h, std::ptr::null_mut(), 0, 0, r.right, r.bottom, SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED);
        let diameter = r.right * 132 / 1710; // 66px corner radius in the mockup
        SetWindowRgn(h, CreateRoundRectRgn(0, 0, r.right + 1, r.bottom + 1, diameter, diameter), 1);
    }
}

pub fn drag(window: &impl HasWindowHandle) {
    let Some(h) = hwnd(window) else { return };
    unsafe {
        ReleaseCapture();
        PostMessageW(h, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
    }
}
