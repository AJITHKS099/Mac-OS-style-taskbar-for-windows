//! Windows integration: hiding (and always restoring) the taskbar, giving windows its space,
//! Recycle Bin, start-with-Windows.
use crate::apps::{class, pid, top_level};
use std::ffi::c_void;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The Windows taskbar.
pub fn taskbar() -> Option<HWND> {
    unsafe {
        let mut h = None;
        loop {
            h = FindWindowExW(None, h, w!("Shell_TrayWnd"), None).ok().filter(|h| !h.is_invalid());
            match h { None => return None, Some(x) if pid(x) != GetCurrentProcessId() => return Some(x), _ => {} }
        }
    }
}

pub fn show_taskbar(show: bool) {
    unsafe {
        if let Some(t) = taskbar() {
            if IsWindowVisible(t).as_bool() != show { let _ = ShowWindow(t, if show { SW_SHOWNA } else { SW_HIDE }); }
        }
    }
}

/// Wait for the dock to end, however it ends, then bring the taskbar back.
pub fn watchdog(id: u32) {
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) { WaitForSingleObject(p, INFINITE); }
        // After an update or a screen change a new dock is already in charge.
        if FindWindowW(w!("MacDockWnd"), None).is_err() { make_room(false); crate::touch::take_over(false); show_taskbar(true); }
    }
}

/// Seconds since the keyboard or mouse was last used.
pub fn away() -> u32 {
    unsafe {
        let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if !GetLastInputInfo(&mut i).as_bool() { return 0; }
        windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(i.dwTime) / 1000
    }
}

pub fn work_area() -> RECT {
    unsafe {
        let mut r = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut c_void), Default::default());
        r
    }
}

/// Even hidden, the Windows taskbar keeps its strip of the screen unless it is set to hide itself.
/// The choice made in Windows is noted in a file, so it can be put back even after a crash.
pub fn make_room(on: bool) {
    unsafe {
        let note = crate::prefs::folder().join("taskbar.txt");
        let before: Option<u32> = std::fs::read_to_string(&note).ok().and_then(|s| s.trim().parse().ok());
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: taskbar().unwrap_or_default(), ..Default::default() };
        if on {
            let was = before.unwrap_or_else(|| SHAppBarMessage(ABM_GETSTATE, &mut d) as u32);
            let _ = std::fs::create_dir_all(crate::prefs::folder());
            // Without the note it could not be undone, so then leave it alone.
            if was & ABS_AUTOHIDE != 0 || std::fs::write(&note, was.to_string()).is_err() { return; }
            d.lParam = LPARAM((was | ABS_AUTOHIDE) as isize);
            SHAppBarMessage(ABM_SETSTATE, &mut d);
        } else if let Some(was) = before {
            d.lParam = LPARAM(was as isize);
            SHAppBarMessage(ABM_SETSTATE, &mut d);
            let _ = std::fs::remove_file(note);
        }
    }
}

/// Windows announces "Desktop 3" at the bottom after a switch, right on top of the dock. Hide that one label
/// for a moment; it is a small Explorer window at the middle of the bottom edge.
pub fn hush_label(sw: i32, sh: i32) {
    let shell = taskbar().map(pid);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(1300);
    while std::time::Instant::now() < until {
        let mut h = None;
        // This kind of window is left out of the usual list, but can be looked up by its class.
        while let Some(x) = unsafe { FindWindowExW(None, h, w!("XamlExplorerHostIslandWindow"), None) }.ok().filter(|h| !h.is_invalid()) {
            let mut r = RECT::default();
            let _ = unsafe { GetWindowRect(x, &mut r) };
            let small = r.right - r.left < sw / 4 && r.bottom - r.top < sh / 6 && r.right > r.left;
            if small && r.bottom >= sh - 4 && ((r.left + r.right) / 2 - sw / 2).abs() < 8 && Some(pid(x)) == shell && unsafe { IsWindowVisible(x) }.as_bool() { unsafe { let _ = ShowWindowAsync(x, SW_HIDE); } }
            h = Some(x);
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
}

/// Ask Dynamic Notch to be a slit (1) or closed (2) for this many milliseconds. Older versions ignore it.
pub fn tell_notch(how: usize, ms: isize) {
    unsafe { if let Ok(h) = FindWindowW(w!("DynamicIsland"), None) { let _ = PostMessageW(Some(h), RegisterWindowMessageW(w!("DynamicNotch.Slit")), WPARAM(how), LPARAM(ms)); } }
}

/// Has a game or similar taken the pointer, by hiding it or keeping it inside its window?
pub fn pointer_taken(sw: i32, sh: i32) -> bool {
    unsafe {
        let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        GetCursorInfo(&mut c).is_err() || c.flags.0 & CURSOR_SHOWING.0 == 0
            || GetClipCursor(&mut r).is_ok() && (r.left > 0 || r.top > 0 || r.right < sw || r.bottom < sh)
    }
}

/// Start or stop hearing how the mouse itself moves: at the screen's edge the pointer cannot show it.
pub fn feel_mouse(h: HWND, on: bool) {
    let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: if on { h } else { HWND::default() } };
    unsafe { let _ = RegisterRawInputDevices(&[d], size_of::<RAWINPUTDEVICE>() as u32); }
}
/// The movement in a WM_INPUT message.
pub fn felt(l: LPARAM) -> Option<(i32, i32)> {
    unsafe {
        let (mut r, mut n) = (RAWINPUT::default(), size_of::<RAWINPUT>() as u32);
        let got = GetRawInputData(HRAWINPUT(l.0 as _), RID_INPUT, Some(&mut r as *mut _ as _), &mut n, size_of::<RAWINPUTHEADER>() as u32);
        if got == 0 || got == u32::MAX || r.header.dwType != 0 { return None; } // 0 = mouse
        let m = r.data.mouse;
        (m.usFlags.0 & 1 == 0).then_some((m.lLastX, m.lLastY)) // 1 = a position, not a movement
    }
}

/// Text on the clipboard.
pub fn pasted() -> Option<String> {
    use windows::Win32::System::{DataExchange::*, Memory::*};
    unsafe {
        OpenClipboard(None).ok()?;
        let s = GetClipboardData(13).ok().and_then(|h| { // 13 = Unicode text
            let (g, n) = (HGLOBAL(h.0), GlobalSize(HGLOBAL(h.0)) / 2);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() { return None; }
            // Enough for a search; the text ends at the first zero.
            let t = std::slice::from_raw_parts(p, n.min(1000));
            let s = String::from_utf16_lossy(&t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())]);
            let _ = GlobalUnlock(g);
            Some(s)
        });
        let _ = CloseClipboard();
        s
    }
}

/// Is this the Start menu or its search?
pub fn is_start(h: HWND) -> bool {
    class(h) == "Windows.UI.Core.CoreWindow" && crate::apps::exe(h).is_some_and(|p| p.ends_with("\\searchhost.exe") || p.ends_with("\\startmenuexperiencehost.exe"))
}

/// Turn Windows' own minimise animation on or off for this session; returns the previous state.
pub fn minimise_animation(on: bool) -> bool {
    unsafe {
        let mut a = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: 0 };
        let _ = SystemParametersInfoW(SPI_GETANIMATION, a.cbSize, Some(&mut a as *mut _ as _), Default::default());
        let was = a.iMinAnimate != 0;
        a.iMinAnimate = on as i32;
        let _ = SystemParametersInfoW(SPI_SETANIMATION, a.cbSize, Some(&mut a as *mut _ as _), Default::default());
        was
    }
}

/// Another always-on-top window at the middle of the top edge: a "notch" app, say.
pub fn notch(sw: i32, sh: i32) -> Option<HWND> {
    top_level().into_iter().find(|h| unsafe {
        let h = *h;
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        IsWindowVisible(h).as_bool() && pid(h) != GetCurrentProcessId() && GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0
            && r.left < sw / 2 && r.right > sw / 2 && r.top < 8 && r.bottom > 8 && r.bottom < sh * 6 / 10
            && { let mut c = 0u32; let _ = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(h, windows::Win32::Graphics::Dwm::DWMWA_CLOAKED, &mut c as *mut _ as _, 4); c == 0 }
    })
}

/// Where a minimised window will come back.
pub fn restored(h: isize, work: RECT) -> Option<[f32; 4]> {
    unsafe {
        let h = crate::apps::hwnd(h);
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if !IsIconic(h).as_bool() || GetWindowPlacement(h, &mut p).is_err() { return None; }
        // Windows counts this rectangle from the corner of the work area.
        let r = p.rcNormalPosition;
        let r = if p.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 { work } else { RECT { left: r.left + work.left, top: r.top + work.top, right: r.right + work.left, bottom: r.bottom + work.top } };
        Some([r.left as f32, r.top as f32, r.right as f32, r.bottom as f32])
    }
}

/// Is a game, video or slideshow covering the whole screen?
pub fn fullscreen(sw: i32, sh: i32) -> bool {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() || pid(h) == GetCurrentProcessId() { return false; }
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        r.left <= 0 && r.top <= 0 && r.right >= sw && r.bottom >= sh && !IsZoomed(h).as_bool()
            && !matches!(class(h).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow" | "ForegroundStaging" | "MultitaskingViewFrame")
    }
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
pub fn autostart() -> bool { crate::desktops::reg_string(RUN, w!("MacDock")).is_some() }
/// If the app was moved, point the start-up entry at its new place.
pub fn mend_autostart() {
    if let Some(p) = crate::desktops::reg_string(RUN, w!("MacDock")) { if !std::path::Path::new(p.trim_matches('"')).exists() { set_autostart(true); } }
}
pub fn set_autostart(on: bool) {
    unsafe {
        if on {
            let v: Vec<u16> = format!("\"{}\"", std::env::current_exe().unwrap_or_default().display()).encode_utf16().chain([0]).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("MacDock"), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2);
        } else { let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("MacDock")); }
    }
}

/// Watch on a background thread whether the Recycle Bin holds anything: counting a big one takes a while.
pub fn watch_bin() -> std::sync::mpsc::Receiver<bool> {
    let (out, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let mut last = false;
        loop {
            let now = bin_filled().unwrap_or(last);
            if now != last {
                if out.send(now).is_err() { return; }
                last = now;
                crate::wake();
            }
            std::thread::sleep(std::time::Duration::from_secs(8));
        }
    });
    got
}

fn bin_filled() -> Option<bool> {
    unsafe {
        let mut i = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        SHQueryRecycleBinW(None, &mut i).ok().map(|_| i.i64NumItems > 0)
    }
}

/// Front-most window that belongs to the given desktop.
pub fn first_on(mem: &crate::desktops::Membership, id: &GUID) -> Option<HWND> {
    top_level().into_iter().find(|h| crate::apps::is_app_window(*h, mem) && unsafe { !IsIconic(*h).as_bool() } && mem.of(*h) == Some(*id))
}
