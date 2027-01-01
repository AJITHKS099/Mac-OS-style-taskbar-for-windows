//! Which apps are open, what they are called, what they look like, and which ones are pinned.
use crate::{capture::Img, desktops::Membership};
use std::collections::HashMap;
use std::path::PathBuf;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::*;
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{PropertiesSystem::*, *};
use windows::Win32::UI::WindowsAndMessaging::*;

/// `key` is what launches the app: a lowercase exe path or shell:AppsFolder\<id>.
pub const BIN: &str = "shell:RecycleBinFolder";
/// The dock's own icons.
pub const START: &str = "macdock:start"; pub const FIND: &str = "macdock:find";
#[derive(Clone)]
pub struct Win { pub h: isize, pub key: String }

pub fn hwnd(h: isize) -> HWND { HWND(h as *mut _) }
pub fn class(h: HWND) -> String {
    let mut b = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut b) };
    String::from_utf16_lossy(&b[..n as usize])
}
pub fn title(h: HWND) -> String {
    let mut b = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut b) };
    String::from_utf16_lossy(&b[..n as usize])
}
pub fn pid(h: HWND) -> u32 { let mut p = 0; unsafe { GetWindowThreadProcessId(h, Some(&mut p)); } p }

/// Every top-level window, front to back.
pub fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn f(h: HWND, l: LPARAM) -> BOOL { (*(l.0 as *mut Vec<HWND>)).push(h); true.into() }
    let mut v: Vec<HWND> = vec![];
    unsafe { let _ = EnumWindows(Some(f), LPARAM(&mut v as *mut _ as isize)); }
    v
}

/// Would Windows give this window a taskbar button?
pub fn is_app_window(h: HWND, mem: &Membership) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() || pid(h) == GetCurrentProcessId() { return false; }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let app = ex & WS_EX_APPWINDOW.0 != 0;
        if !app && (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid())) { return false; }
        if GetWindowTextLengthW(h) == 0 { return false; }
        let mut cloak = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloak as *mut _ as _, 4);
        // Cloaked is normal on another desktop; otherwise it is a suspended Store app.
        if cloak != 0 && (cloak != DWM_CLOAKED_SHELL || mem.of(h).is_none() || mem.on_current(h)) { return false; }
        !matches!(class(h).as_str(), "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow")
    }
}

/// Full path of the program a window belongs to, in lower case.
pub fn exe(h: HWND) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid(h)).ok()?;
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let path = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).ok().map(|_| String::from_utf16_lossy(&b[..n as usize]).to_lowercase());
        let _ = CloseHandle(p);
        path
    }
}

fn key_of(h: HWND) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid(h)).ok()?;
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let path = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).ok().map(|_| String::from_utf16_lossy(&b[..n as usize]).to_lowercase());
        let (mut a, mut m) = ([0u16; 256], 256u32);
        let mut id = (GetApplicationUserModelId(p, &mut m, Some(PWSTR(a.as_mut_ptr()))).is_ok() && m > 1).then(|| String::from_utf16_lossy(&a[..m as usize - 1]));
        let _ = CloseHandle(p);
        let path = path?;
        if path.ends_with("applicationframehost.exe") {
            let s: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
            id = Some(s.GetValue(&PKEY_AppUserModel_ID).ok()?.to_string()).filter(|s| s.contains('!'));
        }
        Some(id.map(|i| format!("shell:AppsFolder\\{i}")).unwrap_or(path))
    }
}

#[derive(Default)]
pub struct Apps { keys: HashMap<isize, Option<String>> }
impl Apps {
    /// Open app windows, front to back.
    pub fn windows(&mut self, mem: &Membership) -> Vec<Win> {
        let all = top_level();
        self.keys.retain(|k, _| all.iter().any(|h| h.0 as isize == *k));
        all.into_iter().filter(|h| is_app_window(*h, mem)).filter_map(|h| {
            let k = self.keys.entry(h.0 as isize).or_insert_with(|| key_of(h)).clone()?;
            Some(Win { h: h.0 as isize, key: k })
        }).collect()
    }
}

/// Good enough to show until the real name has been looked up.
pub fn stem(key: &str) -> String { key.rsplit('\\').next().unwrap_or(key).trim_end_matches(".exe").to_string() }

fn name(key: &str) -> String {
    if key.ends_with("\\explorer.exe") { return "File Explorer".into(); } // it calls itself "Windows Explorer"
    unsafe {
        let stem = || stem(key);
        let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(key), None) else { return stem() };
        let r = if key.starts_with("shell:") { i.GetDisplayName(SIGDN_NORMALDISPLAY) } else { i.GetString(&PKEY_FileDescription) };
        r.ok().and_then(|p| { let s = p.to_string().ok(); CoTaskMemFree(Some(p.0 as _)); s }).filter(|s| !s.trim().is_empty()).unwrap_or_else(stem)
    }
}

pub fn launch(key: &str) {
    let k = HSTRING::from(key);
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(None, w!("open"), &k, None, None, SW_SHOWNORMAL);
    });
}

/// Fetch an app's name and icon in the background; results arrive on the channel.
pub fn look_up(key: &str, side: i32, out: std::sync::mpsc::Sender<(String, String, Option<Img>)>) {
    let k = key.to_string();
    std::thread::spawn(move || {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        let _ = out.send((k.clone(), name(&k), icon(&k, side)));
        crate::wake();
    });
}

/// The large icon is sometimes not ready and Windows sends a small one inside a big empty frame.
/// Ask again a few times; if the app has nothing better, take the small one without its frame.
fn icon(key: &str, side: i32) -> Option<Img> {
    if key == START || key == FIND { return Some(tile(&emblem(key == START), side, false)); }
    for wait in [0, 250, 700, 1500] {
        std::thread::sleep(std::time::Duration::from_millis(wait));
        match fetch(key, 256) { Some(i) if framed(&i) => {} Some(i) => return Some(tile(&i, side, key == BIN)), None => return None }
    }
    fetch(key, 48).map(|i| tile(&i, side, key == BIN))
}
/// A file's icon as it is, without a tile.
pub fn file_icon(path: &str, side: i32) -> Option<Img> { fetch(path, 64).map(|i| tile(&i, side, true)) }

/// Draw the four Windows squares or a magnifying glass.
fn emblem(start: bool) -> Img {
    const N: i32 = 256;
    let mut px = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N { for x in 0..N {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        // How far inside the shape this pixel is.
        let d = if start {
            let near = |v: f32| (v - 128.0).abs();
            let (a, b) = (near(x), near(y));
            (a - 9.0).min(b - 9.0).min(118.0 - a).min(118.0 - b)
        } else {
            let ring = 13.0 - ((x - 106.0).hypot(y - 106.0) - 80.0).abs();
            let t = ((x + y - 332.0) / 2.0).clamp(0.0, 64.0);
            ring.max(16.0 - (x - 166.0 - t).hypot(y - 166.0 - t))
        };
        let a = (d + 0.5).clamp(0.0, 1.0);
        let c = if start { [212.0, 120.0, 0.0] } else { [74.0, 66.0, 62.0] };
        for v in c { px.push((v * a) as u8); }
        px.push((255.0 * a) as u8);
    } }
    Img { w: N, h: N, px }
}

/// Stand-in for a window that cannot be photographed: its icon on a dark card.
pub fn card(key: &str) -> Img {
    let mut c = Img::solid(1200, 750, [38, 36, 36, 255]);
    if let Some(i) = icon(key, 220) {
        for y in 0..i.h { for x in 0..i.w {
            let (s, d) = (((y * i.w + x) * 4) as usize, (((y + 265) * 1200 + x + 490) * 4) as usize);
            for k in 0..3 { c.px[d + k] = (i.px[s + k] as u32 + c.px[d + k] as u32 * (255 - i.px[s + 3] as u32) / 255).min(255) as u8; }
        } }
    }
    c
}
fn framed(i: &Img) -> bool {
    if i.w < 128 || i.h < 128 { return false; }
    let near = |v: i32, m: i32| (v - m / 2).abs() <= m / 7;
    let out = (0..i.h).flat_map(|y| (0..i.w).map(move |x| (x, y))).filter(|(x, y)| !(near(*x, i.w) && near(*y, i.h)) && i.px[((y * i.w + x) * 4 + 3) as usize] > 40).count();
    out * 100 < (i.w * i.h * 5) as usize
}

fn fetch(key: &str, size: i32) -> Option<Img> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(key), None).ok()?;
        let b = f.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut m = BITMAP::default();
        GetObjectW(b.into(), size_of::<BITMAP>() as i32, Some(&mut m as *mut _ as _));
        let (w, h) = (m.bmWidth, m.bmHeight.abs());
        let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let n = GetDIBits(dc, b, 0, h as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(b.into());
        (n > 0).then_some(Img { w, h, px })
    }
}

/// Give every icon the same rounded-square shape, like the macOS dock: icons that already are a
/// filled square get trimmed to it, anything else sits on a light tile, or a dark one if it is nearly white itself. `bare` icons get no tile.
#[allow(non_snake_case)]
fn tile(i: &Img, N: i32, bare: bool) -> Img {
    let a = |x: i32, y: i32| i.px[((y * i.w + x) * 4 + 3) as usize];
    let (mut l, mut t, mut r, mut b, mut solid) = (i.w, i.h, 0, 0, 0);
    for y in 0..i.h { for x in 0..i.w { if a(x, y) > 40 {
        l = l.min(x); r = r.max(x + 1); t = t.min(y); b = b.max(y + 1);
        if a(x, y) > 230 { solid += 1; }
    } } }
    if r <= l || b <= t { (l, t, r, b) = (0, 0, i.w, i.h); }
    let (w, h) = ((r - l) as f32, (b - t) as f32);
    let full = bare || solid as f32 / (w * h) > 0.90 && (w / h - 1.0).abs() < 0.08;
    let (mut pale, mut seen) = (0, 0);
    for p in i.px.chunks_exact(4).filter(|p| p[3] > 128) { seen += 1; if p[..3].iter().all(|c| *c as u32 * 255 / p[3] as u32 > 205) { pale += 1; } }
    let dark = pale * 100 > seen * 88;
    let side = if full { N as f32 } else { N as f32 * 0.74 };
    let s = side / w.max(h);
    let (ox, oy) = ((N as f32 - w * s) / 2.0, (N as f32 - h * s) / 2.0);
    let mut px = vec![0u8; (N * N * 4) as usize];
    for y in 0..N { for x in 0..N {
        let c = N as f32 / 2.0;
        let q = ((x as f32 + 0.5 - c).abs() / c).powi(5) + ((y as f32 + 0.5 - c).abs() / c).powi(5);
        let mask = if bare { 1.0 } else { ((1.0 - q.powf(0.2)) * c + 0.5).clamp(0.0, 1.0) };
        let g = if full { 0.0 } else if dark { 58.0 - 30.0 * y as f32 / N as f32 } else { 250.0 - 24.0 * y as f32 / N as f32 };
        let mut o = [g, g, g, if full { 0.0 } else { 255.0 }];
        // Average the source pixels that fall under this one.
        let (x0, y0) = ((x as f32 - ox) / s, (y as f32 - oy) / s);
        let (mut acc, mut n) = ([0f32; 4], 0f32);
        let k = (1.0 / s).ceil().max(1.0) as i32 + 1;
        for sy in 0..k { for sx in 0..k {
            let fx = x0 + (sx as f32 + 0.5) / s / k as f32;
            let fy = y0 + (sy as f32 + 0.5) / s / k as f32;
            n += 1.0;
            if fx < 0.0 || fy < 0.0 || fx >= w || fy >= h { continue; }
            let p = (((fy as i32 + t) * i.w + fx as i32 + l) * 4) as usize;
            for j in 0..4 { acc[j] += i.px[p + j] as f32; }
        } }
        let src = acc.map(|v| v / n);
        for j in 0..4 { o[j] = src[j] + o[j] * (1.0 - src[3] / 255.0); }
        let p = ((y * N + x) * 4) as usize;
        for j in 0..4 { px[p + j] = (o[j] * mask).min(255.0) as u8; }
    } }
    Img { w: N, h: N, px }
}

fn pins_file() -> PathBuf { crate::prefs::folder().join("pins.txt") }

pub fn save_pins(keys: &[String]) {
    let p = pins_file();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = std::fs::write(p, keys.join("\n"));
}

/// Saved pins, or on first run: File Explorer, whatever is pinned to the Windows taskbar, Settings.
pub fn load_pins() -> Vec<String> {
    if let Ok(s) = std::fs::read_to_string(pins_file()) { return s.lines().filter(|l| !l.is_empty()).map(String::from).collect(); }
    let mut v = vec![format!("{}\\explorer.exe", std::env::var("WINDIR").unwrap_or("C:\\Windows".into())).to_lowercase()];
    let dir = PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Some(t) = link_target(&e.path()) { if t.ends_with(".exe") && !v.contains(&t) { v.push(t); } }
    }
    v.push("shell:AppsFolder\\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".into());
    v
}

fn link_target(p: &std::path::Path) -> Option<String> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(p.as_os_str()), STGM_READ).ok()?;
        let mut b = [0u16; 1024];
        l.GetPath(&mut b, std::ptr::null_mut::<WIN32_FIND_DATAW>(), 0).ok()?;
        let n = b.iter().position(|c| *c == 0)?;
        Some(String::from_utf16_lossy(&b[..n]).to_lowercase()).filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn square(from: i32, to: i32, c: [u8; 4]) -> Img {
        let mut i = Img::solid(256, 256, [0; 4]);
        for y in from..to { for x in from..to { let o = ((y * 256 + x) * 4) as usize; i.px[o..o + 4].copy_from_slice(&c); } }
        i
    }
    #[test] fn small_icon_in_a_big_frame_is_noticed() {
        let mut i = square(104, 152, [9, 9, 200, 255]);
        for v in 0..256 { for (x, y) in [(v, 0), (v, 255), (0, v), (255, v)] { i.px[((y * 256 + x) * 4 + 3) as usize] = 90; } }
        assert!(framed(&i)); assert!(!framed(&square(20, 236, [9, 9, 200, 255])));
    }
    #[test] fn own_icons_sit_on_a_light_tile() {
        for k in [START, FIND] { let t = icon(k, 64).unwrap(); assert!(t.px[((32 * 64 + 4) * 4) as usize] > 200, "{k}"); assert!(t.px.chunks(4).any(|p| p[3] == 255 && p[2] < 90)); }
    }
    #[test] fn white_icons_get_a_dark_tile_and_others_a_light_one() {
        let edge = |c| { let t = tile(&{ let mut i = square(60, 196, c); for o in (0..i.px.len()).step_by(4 * 3) { i.px[o..o + 4].fill(0); } i }, 64, false); t.px[((32 * 64 + 4) * 4) as usize] };
        assert!(edge([255; 4]) < 70); assert!(edge([20, 60, 220, 255]) > 200);
    }
}
