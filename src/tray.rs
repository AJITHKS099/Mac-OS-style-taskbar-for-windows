//! Tray icons. Apps send their icons to whichever window is called "Shell_TrayWnd", so we put a
//! hidden one in front of Windows' own, note each icon, and pass every message on unchanged.
//! Windows' tray therefore stays complete and is simply shown again when we quit.
use crate::{apps::pid, capture::Img, sys, Ev};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Msg { pub kind: u32, pub hwnd: isize, pub uid: u32, pub flags: u32, pub callback: u32, pub icon: Option<Img>, pub state: u32, pub mask: u32, pub version: u32, pub guid: [u8; 16] }

#[derive(Clone)]
pub struct Icon { pub hwnd: isize, pub uid: u32, guid: Option<[u8; 16]>, callback: u32, version: u32, pub hidden: bool, pub img: Option<Img>, pub serial: u32 }

#[derive(Default)]
pub struct Tray { pub icons: Vec<Icon>, serial: u32 }

fn u(b: &[u8], o: usize) -> u32 { b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap())) }

/// Layout is the 32-bit NOTIFYICONDATA after an 8 byte header, whatever the sender's bitness.
pub fn parse(b: &[u8]) -> Option<Msg> {
    if b.len() < 32 || u(b, 0) != 0x34753423 { return None; }
    Some(Msg { kind: u(b, 4), hwnd: u(b, 12) as i32 as isize, uid: u(b, 16), flags: u(b, 20), callback: u(b, 24), icon: None,
        state: u(b, 288), mask: u(b, 292), version: u(b, 808), guid: b.get(944..960).map_or([0; 16], |s| s.try_into().unwrap()) })
}

impl Tray {
    /// Returns true when what is shown changed.
    pub fn apply(&mut self, m: Msg) -> bool {
        let guid = (m.flags & 0x20 != 0).then_some(m.guid);
        // Windows' own volume, network and battery icons; the bar draws those itself.
        if guid.is_some_and(|g| u(&g, 0) >> 4 == 0x7820AE7) { return false; }
        let at = self.icons.iter().position(|i| match guid { Some(g) => i.guid == Some(g), None => i.hwnd == m.hwnd && i.uid == m.uid });
        match m.kind {
            2 => { if let Some(i) = at { self.icons.remove(i); } at.is_some() }
            4 => { if let Some(i) = at { self.icons[i].version = m.version; } false }
            0 | 1 => {
                let i = match at { Some(i) => i, None if m.kind == 0 => {
                    self.icons.push(Icon { hwnd: m.hwnd, uid: m.uid, guid, callback: 0, version: 0, hidden: false, img: None, serial: 0 });
                    self.icons.len() - 1
                } None => return false };
                self.serial += 1;
                let c = &mut self.icons[i];
                c.hwnd = m.hwnd; c.uid = m.uid;
                if m.flags & 1 != 0 { c.callback = m.callback; }
                if m.flags & 2 != 0 { c.img = m.icon; c.serial = self.serial; }
                if m.flags & 8 != 0 && m.mask & 1 != 0 { c.hidden = m.state & 1 != 0; }
                true
            }
            _ => false,
        }
    }
    /// Drop icons whose app has gone.
    pub fn sweep(&mut self) -> bool {
        let n = self.icons.len();
        self.icons.retain(|i| unsafe { IsWindow(Some(crate::apps::hwnd(i.hwnd))).as_bool() });
        n != self.icons.len()
    }
}

impl Icon {
    pub fn click(&self, right: bool, x: i32, y: i32) {
        unsafe {
            let h = crate::apps::hwnd(self.hwnd);
            let _ = AllowSetForegroundWindow(pid(h));
            let send = |m: u32| {
                let (w, l) = if self.version >= 4 { ((y as u32) << 16 | (x as u32 & 0xffff), self.uid << 16 | m) } else { (self.uid, m) };
                let _ = PostMessageW(Some(h), self.callback, WPARAM(w as usize), LPARAM(l as isize));
            };
            if right {
                send(WM_RBUTTONDOWN); send(WM_RBUTTONUP);
                if self.version >= 3 { send(WM_CONTEXTMENU); }
            } else {
                send(WM_LBUTTONDOWN); send(WM_LBUTTONUP);
                if self.version >= 3 { send(0x400); } // NIN_SELECT
            }
        }
    }
}

fn picture(i: HICON) -> Option<Img> {
    unsafe {
        const N: i32 = 32;
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: N, biHeight: -N, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let b = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        ReleaseDC(None, screen);
        let Ok(b) = b else { let _ = DeleteDC(dc); return None };
        let old = SelectObject(dc, b.into());
        let ok = DrawIconEx(dc, 0, 0, i, N, N, 0, None, DI_NORMAL).is_ok();
        let _ = GdiFlush();
        let mut px = std::slice::from_raw_parts(bits as *const u8, (N * N * 4) as usize).to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(b.into());
        let _ = DeleteDC(dc);
        // Old icons carry no transparency; treat black as empty.
        if px.chunks_exact(4).all(|c| c[3] == 0) { for c in px.chunks_exact_mut(4) { if c[0] | c[1] | c[2] != 0 { c[3] = 255; } } }
        ok.then_some(Img { w: N, h: N, px })
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_COPYDATA && l.0 != 0 {
        let c = &*(l.0 as *const COPYDATASTRUCT);
        if c.dwData == 1 && !c.lpData.is_null() {
            let b = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize);
            if let Some(mut msg) = parse(b) {
                if msg.flags & 2 != 0 { msg.icon = picture(HICON(u(b, 28) as i32 as isize as _)); }
                crate::push(Ev::Tray(msg));
            }
        }
    }
    if m == WM_COPYDATA || m >= WM_USER {
        if let Some(t) = sys::taskbar() {
            let mut r = 0usize;
            SendMessageTimeoutW(t, m, w, l, SMTO_ABORTIFHUNG, 2000, Some(&mut r));
            return LRESULT(r as isize);
        }
    }
    DefWindowProcW(h, m, w, l)
}

pub fn host() -> Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("Shell_TrayWnd"), ..Default::default() });
        let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("Shell_TrayWnd"), None, WS_POPUP, 0, 0, 0, 0, None, None, Some(inst), None)?;
        let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
        front(h);
        // Ask running apps to announce their icons again.
        let _ = SendNotifyMessageW(HWND_BROADCAST, RegisterWindowMessageW(w!("TaskbarCreated")), WPARAM(0), LPARAM(0));
        Ok(h)
    }
}
/// Stay ahead of the real tray in search order.
pub fn front(h: HWND) { unsafe { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); } }

#[cfg(test)]
mod tests {
    use super::*;
    fn msg(kind: u32, uid: u32, flags: u32) -> Vec<u8> {
        let mut b = vec![0u8; 964];
        for (o, v) in [(0, 0x34753423u32), (4, kind), (12, 77), (16, uid), (20, flags), (24, 1025), (288, 1), (292, 1), (808, 4)] { b[o..o + 4].copy_from_slice(&v.to_le_bytes()); }
        b
    }
    #[test] fn add_hide_version_remove() {
        let mut t = Tray::default();
        assert!(t.apply(parse(&msg(0, 5, 1)).unwrap()));
        assert_eq!((t.icons[0].hwnd, t.icons[0].uid, t.icons[0].callback, t.icons[0].hidden), (77, 5, 1025, false));
        t.apply(parse(&msg(4, 5, 0)).unwrap()); assert_eq!(t.icons[0].version, 4);
        t.apply(parse(&msg(1, 5, 8)).unwrap()); assert!(t.icons[0].hidden);
        assert!(!t.apply(parse(&msg(1, 9, 1)).unwrap()));
        assert!(t.apply(parse(&msg(2, 5, 0)).unwrap())); assert!(t.icons.is_empty());
    }
    #[test] fn junk_is_ignored() { assert!(parse(&[0; 10]).is_none()); assert!(parse(&[0; 964]).is_none()); let mut s = msg(0, 1, 3); s.truncate(40); assert!(parse(&s).is_some()); }
}
