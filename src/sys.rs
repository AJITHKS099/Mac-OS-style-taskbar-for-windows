//! Windows integration: hiding (and always restoring) the taskbar, reserving screen edges,
//! status readings, start-with-Windows.
use crate::apps::{class, pid, top_level};
use std::ffi::c_void;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::{Endpoints::IAudioEndpointVolume, *};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The real Windows taskbar (never our stand-in tray window).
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
        if FindWindowW(w!("MacDockWnd"), None).is_err() { show_taskbar(true); }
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

pub fn reserve(h: HWND, edge: u32, rc: RECT) {
    unsafe {
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, uCallbackMessage: WM_APP + 9, uEdge: edge, rc, ..Default::default() };
        SHAppBarMessage(ABM_NEW, &mut d);
        SHAppBarMessage(ABM_SETPOS, &mut d);
    }
}
pub fn release(h: HWND) {
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, ..Default::default() }); }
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

/// Ask Dynamic Notch to open (or close) its controls. False if it is missing or too old to answer.
pub fn notch_controls() -> bool {
    unsafe {
        let Ok(h) = FindWindowW(w!("DynamicIsland"), None) else { return false };
        let mut r = 0usize;
        SendMessageTimeoutW(h, RegisterWindowMessageW(w!("DynamicNotch.ShowControls")), WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 300, Some(&mut r));
        r == 1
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

#[derive(Default, Clone, PartialEq)]
pub struct Status { pub cpu: u32, pub net: u64, pub link: Link, pub volume: u32, pub muted: bool, pub battery: Option<(u32, bool)>, /// Something is in the Recycle Bin.
    pub bin: bool }
#[derive(Default, Clone, Copy, PartialEq)]
pub enum Link { #[default] None, Wifi, Wired }

#[derive(Default)]
pub struct Meter { cpu: Option<(u64, u64)>, net: Option<(u64, std::time::Instant)> }

impl Meter {
    pub fn read(&mut self) -> Status {
        let mut s = Status::default();
        unsafe {
            let ft = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
            let (mut i, mut k, mut u) = Default::default();
            if GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).is_ok() {
                let (idle, all) = (ft(i), ft(k) + ft(u));
                if let Some((i0, a0)) = self.cpu.replace((idle, all)) {
                    let d = all.saturating_sub(a0).max(1);
                    s.cpu = (100 * d.saturating_sub(idle.saturating_sub(i0)) / d) as u32;
                }
            }
            let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            if GetIfTable2(&mut t).is_ok() {
                let mut sum = 0;
                for r in std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize) {
                    // Real adapters only: filters and virtual switches would count traffic twice.
                    if r.InterfaceAndOperStatusFlags._bitfield & 1 == 0 || r.OperStatus != IfOperStatusUp || r.MediaConnectState != MediaConnectStateConnected { continue; }
                    match r.Type { 71 => s.link = Link::Wifi, 6 => if s.link == Link::None { s.link = Link::Wired }, _ => continue }
                    sum += r.InOctets + r.OutOctets;
                }
                FreeMibTable(t as _);
                let now = std::time::Instant::now();
                if let Some((b, at)) = self.net.replace((sum, now)) {
                    s.net = (sum.saturating_sub(b) as f64 / now.duration_since(at).as_secs_f64().max(0.1)) as u64;
                }
            }
            if let Ok(v) = volume() {
                s.volume = (v.GetMasterVolumeLevelScalar().unwrap_or(0.0) * 100.0).round() as u32;
                s.muted = v.GetMute().is_ok_and(|m| m.as_bool());
            }
            let mut p = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut p).is_ok() && p.BatteryLifePercent <= 100 && p.BatteryFlag & 128 == 0 { s.battery = Some((p.BatteryLifePercent as u32, p.ACLineStatus == 1)); }
        }
        s
    }
}

/// Read the status regularly on a background thread: some of these calls take 10 ms or more.
pub fn watch_status() -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<Status>) {
    let ((poke, poked), (out, got)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
    std::thread::spawn(move || {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let (mut m, mut last) = (Meter::default(), None);
        let (mut bin, mut n) = (false, 0u32);
        loop {
            let mut s = m.read();
            // Counting a big bin takes a while, so look less often.
            if n % 4 == 0 { bin = bin_filled().unwrap_or(bin); }
            n += 1;
            s.bin = bin;
            if last.as_ref() != Some(&s) {
                if out.send(s.clone()).is_err() { return; }
                last = Some(s);
                crate::wake();
            }
            if poked.recv_timeout(std::time::Duration::from_secs(2)) == Err(std::sync::mpsc::RecvTimeoutError::Disconnected) { return; }
        }
    });
    (poke, got)
}

fn bin_filled() -> Option<bool> {
    unsafe {
        let mut i = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        SHQueryRecycleBinW(None, &mut i).ok().map(|_| i.i64NumItems > 0)
    }
}

pub fn power(p: crate::power::Power) {
    use crate::power::Power::*;
    use std::os::windows::process::CommandExt;
    let run = |how: &str| { let _ = std::process::Command::new("shutdown.exe").args([how, "/t", "0"]).creation_flags(0x0800_0000).spawn(); };
    match p {
        Lock => unsafe { let _ = windows::Win32::System::Shutdown::LockWorkStation(); },
        Sleep => unsafe {
            let mut c = SYSTEM_POWER_CAPABILITIES::default();
            // Newer laptops have no classic sleep; for them switching the screen off is what starts it.
            if GetPwrCapabilities(&mut c) && !c.SystemS3 && c.AoAc {
                if let Ok(h) = FindWindowW(w!("MacDockWnd"), None) { let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2)); }
            } else { SetSuspendState(false, false, false); }
        },
        // Not forced, so apps can still ask to save.
        Restart => run("/r"),
        ShutDown => run("/s"),
    }
}

/// How bright the top of a wallpaper is, 0 to 1.
pub fn brightness(path: &str, sw: i32, sh: i32) -> Option<f32> {
    let i = crate::capture::cover(path, 96, (96 * sh / sw).max(24)).ok()?;
    let px = &i.px[..(i.w * 3 * 4) as usize];
    Some(px.chunks_exact(4).map(|p| (p[0] as f32 * 0.07 + p[1] as f32 * 0.72 + p[2] as f32 * 0.21) / 255.0).sum::<f32>() / (px.len() / 4) as f32)
}

fn volume() -> Result<IAudioEndpointVolume> {
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        e.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)
    }
}
pub fn nudge_volume(up: bool) {
    unsafe { if let Ok(v) = volume() { let _ = if up { v.VolumeStepUp(std::ptr::null()) } else { v.VolumeStepDown(std::ptr::null()) }; } }
}

pub fn speed(b: u64) -> String {
    match b { 0..=999 => format!("{b} B/s"), 1000..=999_949 => format!("{:.1} KB/s", b as f64 / 1e3), _ => format!("{:.1} MB/s", b as f64 / 1e6) }
}

/// Front-most window that belongs to the given desktop.
pub fn first_on(mem: &crate::desktops::Membership, id: &GUID) -> Option<HWND> {
    top_level().into_iter().find(|h| crate::apps::is_app_window(*h, mem) && unsafe { !IsIconic(*h).as_bool() } && mem.of(*h) == Some(*id))
}

#[cfg(test)]
mod tests {
    #[test] fn speeds_read_naturally() {
        assert_eq!(super::speed(74), "74 B/s"); assert_eq!(super::speed(1500), "1.5 KB/s");
        assert_eq!(super::speed(999_949), "999.9 KB/s"); assert_eq!(super::speed(2_340_000), "2.3 MB/s");
    }
}
