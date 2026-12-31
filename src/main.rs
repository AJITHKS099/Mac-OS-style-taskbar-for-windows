#![windows_subsystem = "windows"]
//! macdock: a macOS-style dock, a top bar, and a 3D ring for switching virtual desktops.
mod apps; mod bar; mod capture; mod desktops; mod dock; mod geom; mod gfx; mod overlay; mod panel; mod power; mod prefs; mod shots; mod sys; mod tray; mod update;

use apps::hwnd;
use bar::Spot;
use overlay::Mode;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Time a block; prints only in builds with the `trace` feature.
#[macro_export]
macro_rules! timed { ($n:expr, $e:expr) => {{
    let t = std::time::Instant::now(); let r = $e;
    if cfg!(feature = "trace") { println!("{} {:.2}", $n, t.elapsed().as_secs_f64() * 1e3); }
    r
}} }

pub enum Ev { Tray(tray::Msg), Msg(isize, u32, usize, isize), /// Turn the ring, opening it first: of windows (Alt+Tab) or desktops (Ctrl+Alt+Tab).
    Next { back: bool, wins: bool }, /// Alt was let go, or Escape pressed: take the window in front or none.
    Pick { cancel: bool } }
thread_local! { static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) }; }
/// Window procedures only queue; everything is handled from the main loop, so nothing re-enters.
pub fn push(e: Ev) { EVENTS.with(|q| q.borrow_mut().push_back(e)); }

/// Unassigned key code: counts as input but means nothing to any app.
const NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
const WM_NEXT: u32 = WM_APP + 2;
const WM_SETTINGS: u32 = WM_APP + 3;
const WM_PICK: u32 = WM_APP + 4;
/// Off while a game or film fills the screen or a menu is open: then Alt+Tab stays with Windows.
static OUR_TABS: AtomicBool = AtomicBool::new(false);
static SWITCHING: AtomicBool = AtomicBool::new(false);
/// Nudge the main loop from another thread.
pub fn wake() { unsafe { let _ = PostThreadMessageW(MAIN.load(Ordering::Relaxed), WM_NULL, WPARAM(0), LPARAM(0)); } }

/// Set when a window appears, goes, or takes focus, so the window list is only rebuilt when needed.
static STIRRED: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn stirred(_: HWINEVENTHOOK, _: u32, h: HWND, obj: i32, _: i32, _: u32, _: u32) {
    if obj == 0 && !h.is_invalid() && GetAncestor(h, GA_ROOT) == h || h.is_invalid() { STIRRED.store(true, Ordering::Relaxed); }
}
static MAIN: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_MOUSEWHEEL
        | WM_KEYDOWN | WM_SYSKEYDOWN | WM_KILLFOCUS | WM_CLOSE | WM_DISPLAYCHANGE | WM_SETTINGS => { push(Ev::Msg(h.0 as isize, m, w.0, l.0)); LRESULT(0) }
        WM_SYSKEYUP | WM_SYSCHAR => LRESULT(0), // no menu here for Alt to open
        // The settings window has no title bar; its top strip moves it, apart from the close button.
        WM_NCHITTEST if apps::class(h) == "MacDockSettings" => {
            let mut p = POINT { x: (l.0 & 0xffff) as i16 as i32, y: (l.0 >> 16 & 0xffff) as i16 as i32 };
            let _ = ScreenToClient(h, &mut p);
            let k = GetDpiForWindow(h) as f32 / 96.0;
            LRESULT(if (p.y as f32) < panel::HEAD * k && (p.x as f32) < (panel::W - 50.0) * k { HTCAPTION } else { HTCLIENT } as isize)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_MOUSEACTIVATE if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, m, w, l),
    }
}

/// Windows keeps Alt+Tab and Ctrl+Alt+Tab for itself, so they have to be picked out here. Every other key is
/// passed straight on; nothing is stored.
unsafe extern "system" fn keyhook(c: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if c == 0 {
        let press = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let tell = |m: u32, v: usize| { let _ = PostThreadMessageW(MAIN.load(Ordering::Relaxed), m, WPARAM(v), LPARAM(0)); };
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        let down = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
        let key = VIRTUAL_KEY(k.vkCode as u16);
        if press && key == VK_TAB && down(VK_MENU) {
            let back = down(VK_SHIFT) as usize;
            if down(VK_CONTROL) { tell(WM_NEXT, back); return LRESULT(1); }
            if OUR_TABS.load(Ordering::Relaxed) && !down(VK_LWIN) && !down(VK_RWIN) {
                SWITCHING.store(true, Ordering::Relaxed);
                tell(WM_NEXT, back | 2);
                return LRESULT(1);
            }
        }
        if SWITCHING.load(Ordering::Relaxed) {
            // Alt+Escape means something else to Windows, so it must not get through.
            if press && key == VK_ESCAPE { SWITCHING.store(false, Ordering::Relaxed); tell(WM_PICK, 1); return LRESULT(1); }
            if !press && matches!(key, VK_MENU | VK_LMENU | VK_RMENU) { SWITCHING.store(false, Ordering::Relaxed); tell(WM_PICK, 0); }
        }
    }
    CallNextHookEx(None, c, w, l)
}

struct App {
    g: gfx::Gfx, sw: i32, sh: i32, scale: f32,
    dock: dock::Dock, dock_s: gfx::Surface, bar: bar::Bar, bar_s: gfx::Surface, over: overlay::Overlay, over_h: HWND, over_s: Option<gfx::Surface>,
    tray: tray::Tray, tray_h: HWND, edges: Option<std::thread::JoinHandle<()>>, mem: desktops::Membership, apps: apps::Apps, meter: (Sender<()>, Receiver<sys::Status>), status: sys::Status,
    shots: shots::Shots, poured: HashMap<isize, (capture::Img, [f32; 4])>, animated: bool,
    dock_dirty: bool, bar_dirty: bool, region: [i32; 4], hidden: bool, minute: String,
    label: Option<(gfx::Surface, usize)>, label_font: windows::Win32::Graphics::DirectWrite::IDWriteTextFormat, snaps: Option<Receiver<(isize, capture::Img)>>, power: Option<power::Menu>, wall: (String, Option<Receiver<(String, f32)>>, HashMap<String, f32>),
    prefs: prefs::Prefs, updater: update::Updater, update_seen: update::State, by_hand: bool, panel: Option<panel::Panel>,
    scan: Instant, slow: Instant, quit: bool,
}

fn window(name: PCWSTR, ex: WINDOW_EX_STYLE, x: i32, y: i32, w: i32, h: i32) -> Result<HWND> {
    unsafe {
        let i = Some(GetModuleHandleW(None)?.into());
        let c = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: i.unwrap(), lpszClassName: name, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
        RegisterClassW(&c);
        CreateWindowExW(ex | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST, name, name, WS_POPUP, x, y, w, h, None, None, i, None)
    }
}

impl App {
    fn new() -> Result<App> {
        unsafe {
            let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            let scale = GetDpiForSystem() as f32 / 96.0;
            let (bh, dh, dr) = ((bar::height() * scale).round() as i32, (180.0 * scale) as i32, (dock::HEIGHT * scale) as i32);
            let over = window(w!("MacDockOverlay"), WINDOW_EX_STYLE(0), 0, 0, sw, sh)?;
            let bar_h = window(w!("MacDockBar"), WS_EX_NOACTIVATE, 0, 0, sw, bh)?;
            let dock_h = window(w!("MacDockWnd"), WS_EX_NOACTIVATE, 0, sh - dh, sw, dh)?;
            // Three slow, unrelated jobs overlap here: icons, screen edges, graphics driver.
            let early = dock::early(scale);
            let (b, d) = (bar_h.0 as isize, dock_h.0 as isize);
            let edges = std::thread::spawn(move || timed!("n-reserve", {
                sys::reserve(hwnd(b), 1, RECT { left: 0, top: 0, right: sw, bottom: bh });
                // The Windows taskbar may already hold part of the bottom edge; ask only for the rest.
                let have = sh - sys::work_area().bottom;
                if dr > have { sys::reserve(hwnd(d), 3, RECT { left: 0, top: sh - dr, right: sw, bottom: sh - have }); }
            }));
            let g = timed!("gfx", gfx::Gfx::new()?);
            let now = Instant::now();
            Ok(App {
                dock: timed!("n-dock", dock::Dock::new(&g, early, sw as f32, dh as f32, scale)?), dock_s: timed!("n-surface", g.surface(dock_h, sw, dh, gfx::Kind::Draw)?),
                bar: bar::Bar::new(&g, sw as f32, bh as f32, scale)?, bar_s: g.surface(bar_h, sw, bh, gfx::Kind::Draw)?,
                over: overlay::Overlay::new(sw, sh), over_h: over, over_s: None,
                tray: Default::default(), tray_h: HWND::default(), edges: Some(edges), mem: desktops::Membership::new()?, apps: Default::default(),
                meter: sys::watch_status(), status: Default::default(), shots: shots::Shots::start(sw, sh, scale), poured: HashMap::new(),
                animated: true, dock_dirty: true, bar_dirty: true, region: [0; 4], hidden: false, minute: String::new(),
                label: None, label_font: g.font(w!("Segoe UI Variable Text"), 15.0 * scale, false)?, snaps: None, power: None, wall: (String::new(), None, HashMap::new()),
                scan: now - Duration::from_secs(9), slow: now - Duration::from_secs(9), quit: false,
                prefs: prefs::load().unwrap_or_default(), updater: update::Updater::start(std::env::current_exe().unwrap_or_default()), update_seen: update::State::Idle, by_hand: false, panel: None,
                g, sw, sh, scale,
            })
        }
    }

    fn start(&mut self) {
        unsafe {
            self.animated = sys::minimise_animation(true);
            sys::minimise_animation(self.animated);
            sys::show_taskbar(false);
            self.refresh();
            // Icons load side by side; show the dock once they are in rather than popping them up.
            timed!("s-icons", self.dock.gather(&self.g, Duration::from_millis(1200)));
            for h in [self.bar_s.hwnd, self.dock_s.hwnd] { let _ = ShowWindow(h, SW_SHOWNOACTIVATE); }
            timed!("s-shown", self.render(0.0));
            // Edge requests go to whichever tray window is found first, so settle them before ours exists.
            timed!("s-join", if let Some(e) = self.edges.take() { settle(&e); });
            if let Ok(h) = timed!("s-tray", tray::host()) { self.tray_h = h; }
            let (ids, cur) = desktops::list();
            self.shots.request(order(&ids, cur));
        }
    }

    fn stop(&mut self) {
        unsafe {
            if !self.tray_h.is_invalid() { let _ = DestroyWindow(self.tray_h); }
            sys::minimise_animation(self.animated);
            for h in [self.dock_s.hwnd, self.bar_s.hwnd] { sys::release(h); let _ = ShowWindow(h, SW_HIDE); }
            let _ = ShowWindow(self.over_h, SW_HIDE);
            self.close_settings();
            self.close_power();
            self.label = None;
            OUR_TABS.store(false, Ordering::Relaxed);
            for h in [self.dock_s.hwnd, self.bar_s.hwnd, self.over_h] { let _ = DestroyWindow(h); }
            sys::show_taskbar(true);
        }
    }

    fn show_settings(&mut self) {
        if let Some(p) = &self.panel { return activate(p.surface.hwnd); }
        let (w, h) = ((panel::W * self.scale) as i32, (panel::H * self.scale) as i32);
        let Ok(hw) = window(w!("MacDockSettings"), WINDOW_EX_STYLE(0), (self.sw - w) / 2, (self.sh - h) / 2, w, h) else { return };
        self.panel = self.g.surface(hw, w, h, gfx::Kind::Draw).and_then(|s| panel::Panel::new(&self.g, s, self.scale)).ok();
        self.draw_settings();
        unsafe { let _ = ShowWindow(hw, SW_SHOW); }
        activate(hw);
    }
    fn draw_settings(&self) { if let Some(p) = &self.panel { p.draw(&self.g, &self.prefs, &self.update_seen); } }
    fn close_settings(&mut self) { if let Some(p) = self.panel.take() { let h = p.surface.hwnd; drop(p); unsafe { let _ = DestroyWindow(h); } } }

    fn on_settings(&mut self, m: u32, w: usize, x: f32, y: f32) {
        use panel::Hit;
        let hwnd = self.panel.as_ref().map(|p| p.surface.hwnd).unwrap_or_default();
        let Some(p) = &mut self.panel else { return };
        let mut press = None;
        match m {
            WM_CLOSE => return self.close_settings(),
            WM_MOUSEMOVE => { track(hwnd); let h = p.at(x, y); if h == p.hover { return; } p.hover = h; }
            WM_MOUSELEAVE => p.hover = None,
            WM_LBUTTONUP => { p.focus = None; press = p.at(x, y); }
            WM_KEYDOWN => match VIRTUAL_KEY(w as u16) {
                VK_ESCAPE => return self.close_settings(),
                VK_TAB => p.step(unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0),
                VK_RETURN | VK_SPACE => press = p.focus,
                _ => return,
            },
            _ => return,
        }
        match press {
            Some(Hit::Close) => return self.close_settings(),
            Some(Hit::Autostart) => sys::set_autostart(!sys::autostart()),
            Some(Hit::AutoUpdate) => { self.prefs.auto_update = !self.prefs.auto_update; prefs::save(&self.prefs); if self.prefs.auto_update { self.updater.ask(update::Ask::Auto); } }
            Some(Hit::Stats) => { self.prefs.stats = !self.prefs.stats; prefs::save(&self.prefs); self.bar_dirty = true; }
            Some(Hit::Button) => match self.updater.now() {
                update::State::Ready(_) => self.restart_updated(),
                update::State::Found(_) => { self.by_hand = true; self.updater.ask(update::Ask::Install); }
                update::State::Checking | update::State::Loading(_) => {}
                _ => self.updater.ask(update::Ask::Check),
            },
            None => {}
        }
        self.draw_settings();
    }
    fn restart_updated(&mut self) { RESTART.store(2, Ordering::Relaxed); self.quit = true; }

    fn refresh(&mut self) {
        self.scan = Instant::now();
        let w = self.apps.windows(&self.mem);
        if self.dock.update(&w) { self.dock_dirty = true; }
        self.poured.retain(|h, _| w.iter().any(|x| x.h == *h));
        if !self.tray_h.is_invalid() { tray::front(self.tray_h); }
    }

    /// Match the bar to the wallpaper behind it. Reading a picture takes a moment, so a thread does it.
    fn tone(&mut self) {
        while let Some(Ok((p, l))) = self.wall.1.as_ref().map(|r| r.try_recv()) { self.wall.2.insert(p, l); self.wall.1 = None; }
        let (ids, cur) = desktops::list();
        let path = ids.get(cur).and_then(desktops::wallpaper).unwrap_or_default();
        if !self.wall.2.contains_key(&path) && self.wall.1.is_none() {
            let (out, got) = std::sync::mpsc::channel();
            let (p, w, h) = (path.clone(), self.sw, self.sh);
            std::thread::spawn(move || {
                unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
                let l = sys::brightness(&p, w, h).unwrap_or(0.2);
                let _ = out.send((p, l));
                wake();
            });
            self.wall.1 = Some(got);
        }
        if let Some(l) = self.wall.2.get(&path) {
            if self.wall.0 != path || self.bar.light != (*l > 0.42) { self.bar.light = *l > 0.42; self.bar_dirty = true; self.wall.0 = path; }
        }
    }

    /// Cheap checks that no notification exists for.
    fn glance(&mut self) {
        // An update that installed itself takes effect while nobody is at the computer.
        if self.prefs.auto_update && matches!(self.update_seen, update::State::Ready(_)) && sys::away() > 300 && self.over.off() && !self.hidden { self.restart_updated(); }
        let full = self.over.off() && sys::fullscreen(self.sw, self.sh);
        OUR_TABS.store(!full, Ordering::Relaxed);
        if full != self.hidden {
            self.hidden = full;
            for h in [self.bar_s.hwnd, self.dock_s.hwnd] { unsafe { let _ = ShowWindow(h, if full { SW_HIDE } else { SW_SHOWNOACTIVATE }); } }
        }
        sys::show_taskbar(false);
    }

    fn tick(&mut self) {
        let age = self.scan.elapsed();
        if age > Duration::from_secs(4) || age > Duration::from_millis(120) && STIRRED.swap(false, Ordering::Relaxed) { timed!("refresh", self.refresh()); }
        if self.slow.elapsed() > Duration::from_millis(500) {
            self.slow = Instant::now();
            self.glance();
            let t = bar::clock();
            if t != self.minute { self.minute = t; self.bar_dirty = true; }
            if self.tray.sweep() { self.bar_dirty = true; }
            let notch = sys::notch(self.sw, self.sh).map(|h| unsafe { let mut r = RECT::default(); let _ = GetWindowRect(h, &mut r); (r.left as f32, r.right as f32) });
            if notch != self.bar.notch { self.bar.notch = notch; self.bar_dirty = true; }
            self.tone();
        }
        let u = self.updater.now();
        if u != self.update_seen {
            // Installing by hand means "now", so carry on into the new version.
            let by_hand = self.by_hand && matches!(u, update::State::Ready(_));
            if matches!(u, update::State::Failed(_)) { self.by_hand = false; }
            self.update_seen = u;
            self.draw_settings();
            if by_hand { self.restart_updated(); }
        }
        while let Ok(s) = self.meter.1.try_recv() {
            if s.bin != self.status.bin { self.dock.renew_bin(); }
            // The two busy readings only matter while they are shown.
            if self.prefs.stats || (sys::Status { cpu: 0, net: 0, ..s.clone() }) != (sys::Status { cpu: 0, net: 0, ..self.status.clone() }) { self.bar_dirty = true; }
            self.status = s;
        }
        if self.dock.gather(&self.g, Duration::ZERO) { self.dock_dirty = true; STIRRED.store(true, Ordering::Relaxed); }
        while let Ok((id, i)) = self.shots.got.try_recv() { timed!("store", self.store(id, &i)); }
        while let Some(Ok((h, i))) = self.snaps.as_ref().map(|r| r.try_recv()) {
            if let Mode::Ring(r) = &mut self.over.mode { if let Some(p) = r.panes.iter_mut().find(|p| p.win == h) { p.tex = self.g.texture(&i).ok(); p.size = (i.w as f32, i.h as f32); } }
        }
        if self.over.hide_at.is_some_and(|t| t <= Instant::now()) {
            self.over.hide_at = None;
            self.over.mode = Mode::Off;
            unsafe { let _ = ShowWindow(self.over_h, SW_HIDE); }
            self.over_s = None;
            sys::minimise_animation(self.animated);
        }
    }
    fn store(&mut self, id: GUID, i: &capture::Img) {
        let (ids, cur) = desktops::list();
        self.over.store(&self.g, id, i, ids[cur] == id && self.over.off());
    }

    /// How long the main loop may sleep when nothing is moving.
    fn nap(&self) -> u32 {
        let due = self.over.hide_at.map_or(500, |t| t.saturating_duration_since(Instant::now()).as_millis() as u32 + 1);
        due.min(if STIRRED.load(Ordering::Relaxed) { 60 } else { 500 })
    }

    fn busy(&self) -> bool { !self.over.off() && self.over.hide_at.is_none() }

    fn render(&mut self, dt: f32) -> bool {
        let moving = self.dock.tick(dt);
        let over = self.busy();
        if moving || self.dock_dirty {
            self.dock_dirty = false;
            let r = self.dock.region();
            if r != self.region { self.region = r; unsafe { SetWindowRgn(self.dock_s.hwnd, Some(CreateRectRgn(r[0], r[1], r[2], r[3])), false); } }
            let d = &mut self.dock;
            let _ = timed!("dockframe", self.g.draw(&self.dock_s, !over, |g| timed!("dockdraw", d.draw(g))));
        }
        if self.bar_dirty {
            self.bar_dirty = false;
            let (b, s, t, stats) = (&mut self.bar, &self.status, &self.tray, self.prefs.stats);
            let _ = self.g.draw(&self.bar_s, false, |g| b.draw(g, s, t, stats));
        }
        if over && timed!("overframe", self.effect(dt)) { self.landed(); }
        self.caption();
        moving || self.busy()
    }

    /// Draw one frame of the running effect. Its big surface only exists while an effect runs.
    fn effect(&mut self, dt: f32) -> bool {
        if self.over_s.is_none() {
            let kind = if matches!(self.over.mode, Mode::Ring(_)) { gfx::Kind::Solid } else { gfx::Kind::Clear };
            self.over_s = timed!("oversurface", self.g.surface(self.over_h, self.sw, self.sh, kind).ok());
        }
        // Without a surface there is nothing to show; end the effect so its result still happens.
        let Some(s) = &self.over_s else { return true };
        self.over.frame(&self.g, s, dt)
    }

    /// An effect finished: do the real thing underneath, then uncover it.
    fn landed(&mut self) {
        let mut wait = 60;
        match &self.over.mode {
            Mode::Ring(r) if !r.panes.is_empty() => {
                let h = hwnd(if r.dropped { r.before } else { r.panes[r.closing.map_or(r.home, |c| c.3)].win });
                if !r.dropped && unsafe { IsIconic(h).as_bool() } { sys::minimise_animation(false); restore(h); wait = 180; } else { activate(h); wait = 90; }
                self.snaps = None;
            }
            Mode::Ring(r) => {
                let to = r.closing.map_or(r.home, |c| c.3);
                let id = r.ids[to];
                if to != r.home { wait = if desktops::switch(to) { 140 } else { 900 }; }
                match sys::first_on(&self.mem, &id) { Some(h) => activate(h), None => unsafe { if let Ok(p) = FindWindowW(w!("Progman"), None) { activate(p); } } }
            }
            Mode::Pour(p) if p.open => { restore(hwnd(p.win)); wait = 110; }
            Mode::Pour(_) => { sys::minimise_animation(self.animated); wait = 0; }
            Mode::Off => {}
        }
        self.over.hide_at = Some(Instant::now() + Duration::from_millis(wait));
    }

    fn show_overlay(&mut self, focus: bool) {
        unsafe {
            let h = self.over_h;
            let _ = SetWindowPos(h, Some(self.dock_s.hwnd), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            if focus { activate(h); let _ = SetFocus(Some(h)); }
            // Taking focus lifts the ring to the very top; the dock and bar belong above it.
            // The notch goes last: it sits in front of the bar.
            for h in [Some(self.dock_s.hwnd), Some(self.bar_s.hwnd), sys::notch(self.sw, self.sh)].into_iter().flatten() { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS); }
        }
    }

    /// Alt+Tab: every window of this desktop lifts into a ring, the previous one in front.
    fn next_window(&mut self, back: bool) {
        let list: Vec<_> = self.apps.windows(&self.mem).into_iter().filter(|w| self.mem.on_current(hwnd(w.h))).take(24).collect();
        if list.is_empty() { return; }
        let before = unsafe { GetForegroundWindow().0 as isize };
        desktops::send_keys(&[NOTHING]);
        let (out, got) = std::sync::mpsc::channel();
        let mut due = 0;
        let mut have: HashMap<isize, std::sync::Arc<capture::Img>> = HashMap::new();
        let mut panes = vec![];
        for w in &list {
            let h = hwnd(w.h);
            let small = unsafe { IsIconic(h).as_bool() };
            let old = self.shots.keep.lock().unwrap().last.get(&w.h).cloned();
            let kept = small.then(|| self.poured.get(&w.h).map(|p| std::sync::Arc::new(p.0.clone()))).flatten().or(old);
            // Every window is photographed on its own thread, so a slow one holds up nobody else.
            if !small || kept.is_none() {
                due += !small as usize;
                let (out, id, key) = (out.clone(), w.h, w.key.clone());
                std::thread::spawn(move || {
                    let i = if small { None } else { capture::window(hwnd(id)) };
                    let i = i.unwrap_or_else(|| { unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); } apps::card(&key) });
                    let _ = out.send((id, i));
                    wake();
                });
            }
            if let Some(i) = kept { have.insert(w.h, i); }
            let rect = if small {
                let (i, top) = (self.dock.target(&w.key).unwrap_or([self.sw as f32 / 2.0 - 20.0, self.sw as f32 / 2.0 + 20.0, 0.0]), self.sh as f32 - 50.0 * self.scale);
                [i[0], top, i[1], top + (i[1] - i[0]) * 0.7]
            } else { let r = capture::frame_rect(h); [r.left as f32, r.top as f32, r.right as f32, r.bottom as f32] };
            let title = apps::title(h);
            panes.push(overlay::Pane { win: w.h, key: w.key.clone(), title, size: (self.sw as f32 * 0.6, self.sh as f32 * 0.6), rect, tex: None, round: if unsafe { IsZoomed(h).as_bool() } { 0.0 } else { 8.0 * self.scale } });
        }
        // Fresh pictures make the lift-off seamless; whatever is late appears during the flight.
        let until = Instant::now() + Duration::from_millis(130);
        while due > 0 {
            let Ok((h, i)) = got.recv_timeout(until.saturating_duration_since(Instant::now())) else { break };
            due -= 1;
            have.insert(h, std::sync::Arc::new(i));
        }
        for p in &mut panes { if let Some(i) = have.get(&p.win) { p.tex = self.g.texture(i).ok(); p.size = (i.w as f32, i.h as f32); } }
        self.snaps = Some(got);
        let (ids, cur) = desktops::list();
        let wall = desktops::wallpaper(&ids[cur]).and_then(|p| self.shots.keep.lock().unwrap().walls.get(&p).cloned());
        if let Some(w) = &wall { self.over.glass = self.g.texture(&capture::blurred(w)).ok(); }
        let wall = wall.and_then(|w| self.g.texture(&w).ok());
        // Coming from the desktop itself, the window used last is the first choice.
        let home = panes.iter().position(|p| p.win == before);
        let to = match (home, back) { (Some(h), false) => h as f32 + 1.0, (Some(h), true) => h as f32 - 1.0, (None, false) => 0.0, (None, true) => -1.0 };
        self.over_s = None;
        self.over.open_windows(panes, wall, before, home.unwrap_or(0), to);
        self.effect(0.0);
        self.show_overlay(true);
    }

    fn pick(&mut self, cancel: bool) {
        let work = sys::work_area();
        let Mode::Ring(r) = &mut self.over.mode else { return };
        if r.panes.is_empty() || r.closing.is_some() { return; }
        if cancel { return r.drop_it(); }
        let f = r.front();
        r.land(f, work);
    }

    /// Name and icon of the window in front of the ring.
    fn caption(&mut self) {
        let now = match &self.over.mode { Mode::Ring(r) if !r.panes.is_empty() && r.ready() => Some(r.front()), _ => None };
        if now == self.label.as_ref().map(|l| l.1) { return; }
        let Some(n) = now else { if let Some((s, _)) = self.label.take() { let h = s.hwnd; drop(s); unsafe { let _ = DestroyWindow(h); } } return };
        let k = self.scale;
        let (w, h) = ((640.0 * k) as i32, (48.0 * k) as i32);
        if self.label.is_none() {
            let Ok(hw) = window(w!("MacDockLabel"), WS_EX_NOACTIVATE, (self.sw - w) / 2, self.sh - ((dock::HEIGHT + 62.0) * k) as i32, w, h) else { return };
            let Ok(s) = self.g.surface(hw, w, h, gfx::Kind::Draw) else { return };
            unsafe { let _ = ShowWindow(hw, SW_SHOWNOACTIVATE); }
            self.label = Some((s, n));
        }
        let Mode::Ring(r) = &self.over.mode else { return };
        let p = &r.panes[n];
        let mut t = if p.title.is_empty() { self.dock.name(&p.key) } else { p.title.clone() };
        if t.chars().count() > 58 { t = t.chars().take(57).collect::<String>() + "…"; }
        let (icon, font) = (self.dock.icon(&p.key), &self.label_font);
        let Some((s, at)) = &mut self.label else { return };
        *at = n;
        let _ = self.g.draw(s, false, |g| {
            let (w, h) = (w as f32, h as f32);
            let tw = g.text_width(&t, font);
            let all = tw + 60.0 * k;
            let l = (w - all) / 2.0;
            g.round_rect(gfx::rect(l, 0.0, l + all, h), 16.0 * k, gfx::color(0.047, 0.047, 0.047, 0.96), Some(gfx::color(1.0, 1.0, 1.0, 0.10)));
            if let Some(b) = &icon { g.image(b, gfx::rect(l + 11.0 * k, 10.0 * k, l + 39.0 * k, 38.0 * k), 1.0); }
            g.text(&t, font, gfx::rect(l + 46.0 * k, 0.0, l + 47.0 * k + tw, h), gfx::color(1.0, 1.0, 1.0, 1.0));
        });
    }

    fn next(&mut self, back: bool, wins: bool) {
        // Alt+Tab again while the last switch is still landing: finish that one first.
        if wins && matches!(&self.over.mode, Mode::Ring(r) if r.closing.is_some() && !r.panes.is_empty()) {
            if self.over.hide_at.is_none() { self.landed(); }
            self.over.hide_at = None;
            self.over.mode = Mode::Off;
        }
        if let Mode::Ring(r) = &mut self.over.mode { r.turn(if back { -1.0 } else { 1.0 }); return; }
        if self.busy() || self.hidden { return; }
        self.close_power();
        if wins { return timed!("windows", self.next_window(back)); }
        // The app in front saw Alt go down but not Tab; without another key it would open its menu.
        desktops::send_keys(&[NOTHING]);
        let (ids, cur) = desktops::list();
        self.shots.request(order(&ids, cur));
        // Start from an up-to-date picture so the desktop seems to lift off the screen.
        let until = Instant::now() + Duration::from_millis(300);
        while let Ok((id, i)) = self.shots.got.recv_timeout(until.saturating_duration_since(Instant::now())) {
            self.store(id, &i);
            if id == ids[cur] { break; }
        }
        if !self.over.pics.contains_key(&ids[cur]) { return; }
        self.over_s = None;
        self.over.open_ring(ids, cur);
        self.effect(0.0);
        self.show_overlay(true);
    }

    fn minimise(&mut self, h: isize, key: &str) {
        unsafe {
            let w = hwnd(h);
            let r = capture::frame_rect(w);
            let (pic, icon) = (capture::window(w), self.dock.target(key));
            if let (Some(p), Some(i), true) = (pic, icon, self.over.off()) {
                let rc = [r.left as f32, r.top as f32, r.right as f32, r.bottom as f32];
                let top = self.sh as f32 - self.dock.h;
                if self.over.pour(&self.g, h, &p, rc, [i[0], i[1], i[2] + top], false) {
                    self.effect(0.0);
                    self.show_overlay(false);
                    sys::minimise_animation(false);
                    // Full-size pictures are big; past a handful, let one go.
                    if self.poured.len() >= 5 { let old = *self.poured.keys().next().unwrap(); self.poured.remove(&old); }
                    self.poured.insert(h, (p, rc));
                }
            }
            let _ = ShowWindowAsync(w, SW_MINIMIZE);
        }
    }

    fn open(&mut self, h: isize, key: &str) {
        let min = unsafe { IsIconic(hwnd(h)).as_bool() };
        if !min { return activate(hwnd(h)); }
        let top = self.sh as f32 - self.dock.h;
        if let (Some((p, rc)), Some(i), true) = (self.poured.remove(&h), self.dock.target(key), self.over.off() && self.mem.on_current(hwnd(h))) {
            if self.over.pour(&self.g, h, &p, rc, [i[0], i[1], i[2] + top], true) {
                self.effect(0.0);
                self.show_overlay(false);
                sys::minimise_animation(false);
                return;
            }
        }
        restore(hwnd(h));
    }

    fn click(&mut self, n: usize, fresh: bool) {
        let Some(it) = self.dock.items.get(n) else { return apps::launch(apps::BIN) };
        let key = it.key.clone();
        let front = unsafe { GetForegroundWindow().0 as isize };
        if fresh || it.wins.is_empty() { self.dock.bounce(&key); self.dock_dirty = true; apps::launch(&key); return; }
        if it.wins.contains(&front) { return self.minimise(front, &key); }
        // `wins` runs front to back, so this is the one used last.
        let h = *it.wins.iter().find(|h| unsafe { !IsIconic(hwnd(**h)).as_bool() }).unwrap_or(&it.wins[0]);
        self.open(h, &key);
    }

    fn menu(&mut self, n: Option<usize>) {
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let add = |id: usize, t: &str, on: bool| { let _ = AppendMenuW(m, MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED }, id, &HSTRING::from(t.replace('&', "&&"))); };
            let line = || { let _ = AppendMenuW(m, MF_SEPARATOR, 0, None); };
            let it = n.and_then(|n| self.dock.items.get(n)).map(|i| (i.key.clone(), i.wins.clone(), i.pinned));
            if let Some((_, wins, pinned)) = &it {
                for (i, w) in wins.iter().enumerate().take(20) { let mut t: String = apps::title(hwnd(*w)).chars().take(60).collect(); if t.is_empty() { t = "Window".into(); } add(100 + i, &t, false); }
                if !wins.is_empty() { line(); }
                add(1, if wins.is_empty() { "Open" } else { "New window" }, false);
                add(2, "Keep in Dock", *pinned);
                if !wins.is_empty() { add(3, if wins.len() > 1 { "Close all windows" } else { "Close" }, false); }
            } else if n == Some(self.dock.items.len()) {
                add(6, "Open", false);
                let _ = AppendMenuW(m, if self.status.bin { MF_STRING } else { MF_GRAYED }, 7, w!("Empty Recycle Bin…"));
            } else {
                add(4, "Settings…", false);
                add(5, "Quit and bring back the Windows taskbar", false);
            }
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let h = self.dock_s.hwnd;
            let _ = SetForegroundWindow(h);
            OUR_TABS.store(false, Ordering::Relaxed);
            let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_CENTERALIGN | TPM_NONOTIFY, p.x, self.sh - ((dock::HEIGHT + 4.0) * self.scale) as i32, None, h, None).0 as usize;
            let _ = DestroyMenu(m);
            OUR_TABS.store(true, Ordering::Relaxed);
            self.dock.mouse = None;
            match (r, it) {
                (1, Some((k, ..))) => { self.dock.bounce(&k); apps::launch(&k); }
                (2, Some((k, ..))) => { if let Some(i) = self.dock.items.iter_mut().find(|i| i.key == k) { i.pinned = !i.pinned; } dock::group(&mut self.dock.items); self.dock.save(); self.scan -= Duration::from_secs(5); }
                (3, Some((_, w, _))) => for h in w { let _ = PostMessageW(Some(hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0)); },
                (4, _) => self.show_settings(),
                (5, _) => self.quit = true,
                (6, _) => apps::launch(apps::BIN),
                // Windows asks for confirmation itself.
                (7, _) => { std::thread::spawn(|| { let _ = windows::Win32::UI::Shell::SHEmptyRecycleBinW(None, None, 0); }); }
                (100.., Some((k, w, _))) => self.open(w[r - 100], &k),
                _ => {}
            }
            self.dock_dirty = true;
        }
    }

    fn show_power(&mut self) {
        if self.power.is_some() { return self.close_power(); }
        let k = self.scale;
        let (w, h) = ((power::W * k) as i32, (power::H * k) as i32);
        let Ok(hw) = window(w!("MacDockPower"), WINDOW_EX_STYLE(0), self.sw - w - (8.0 * k) as i32, self.bar.h as i32 + (6.0 * k) as i32, w, h) else { return };
        self.power = self.g.surface(hw, w, h, gfx::Kind::Draw).and_then(|s| power::Menu::new(&self.g, s, k)).ok();
        if let Some(p) = &self.power { p.draw(&self.g); }
        unsafe { let _ = ShowWindow(hw, SW_SHOW); }
        activate(hw);
    }
    fn close_power(&mut self) { if let Some(p) = self.power.take() { let h = p.surface.hwnd; drop(p); unsafe { let _ = DestroyWindow(h); } } }
    fn on_power(&mut self, m: u32, w: usize, y: f32) {
        let Some(p) = &mut self.power else { return };
        let mut press = None;
        match m {
            WM_KILLFOCUS | WM_CLOSE => return self.close_power(),
            WM_MOUSEMOVE => { track(p.surface.hwnd); let at = p.at(y); if !p.point(at) { return; } }
            WM_MOUSELEAVE => { p.point(None); }
            WM_LBUTTONUP => press = p.at(y),
            WM_KEYDOWN => match VIRTUAL_KEY(w as u16) {
                VK_ESCAPE => return self.close_power(),
                VK_DOWN | VK_TAB => p.step(1),
                VK_UP => p.step(3),
                VK_RETURN | VK_SPACE => press = p.hover,
                _ => return,
            },
            _ => return,
        }
        if let Some(a) = press.and_then(|n| p.press(n)) { self.close_power(); std::thread::spawn(move || sys::power(a)); return; }
        p.draw(&self.g);
    }

    fn handle(&mut self, e: Ev) {
        let (h, m, w, l) = match e {
            Ev::Tray(t) => { if self.tray.apply(t) { self.bar_dirty = true; } return; }
            Ev::Next { back, wins } => return timed!("next", self.next(back, wins)),
            Ev::Pick { cancel } => return self.pick(cancel),
            Ev::Msg(h, m, w, l) => (h, m, w, l),
        };
        let (x, y) = ((l & 0xffff) as i16 as f32, (l >> 16 & 0xffff) as i16 as f32);
        if self.panel.as_ref().is_some_and(|p| p.surface.hwnd.0 as isize == h) { return self.on_settings(m, w, x, y); }
        if self.power.as_ref().is_some_and(|p| p.surface.hwnd.0 as isize == h) { return self.on_power(m, w, y); }
        if m == WM_SETTINGS { return self.show_settings(); }
        if m == WM_CLOSE { self.quit = true; return; }
        // A different screen size changes everything; the simplest correct answer is a fresh start.
        if m == WM_DISPLAYCHANGE { if (x as i32, y as i32) != (self.sw, self.sh) && w != 0 { self.quit = true; RESTART.store(1, Ordering::Relaxed); } return; }
        if h == self.dock_s.hwnd.0 as isize { self.on_dock(m, w, x, y) }
        else if h == self.bar_s.hwnd.0 as isize { self.on_bar(m, w, x) }
        else if h == self.over_h.0 as isize { self.on_ring(m, w, x, y) }
    }

    fn on_dock(&mut self, m: u32, w: usize, x: f32, y: f32) {
        match m {
            WM_MOUSEMOVE => {
                if self.dock.mouse.is_none() { track(self.dock_s.hwnd); }
                self.dock.mouse = Some((x, y));
                self.dock_dirty = true;
                let slot = self.dock.slot(x);
                if let Some(d) = &mut self.dock.drag {
                    if (x - d.from).abs() > 10.0 * self.scale { d.moved = true; }
                    if d.moved {
                        let at = self.dock.items.iter().position(|i| i.key == d.key);
                        if let (Some(a), Some(b)) = (at, slot) { if a != b && b < self.dock.items.len() { let i = self.dock.items.remove(a); self.dock.items.insert(b, i); dock::group(&mut self.dock.items); } }
                    }
                }
            }
            // An effect sliding in underneath is not the mouse leaving.
            WM_MOUSELEAVE if self.busy() && self.over_dock() => track(self.dock_s.hwnd),
            WM_MOUSELEAVE => { self.dock.mouse = None; self.dock.drag = None; self.dock_dirty = true; }
            WM_LBUTTONDOWN => if let Some(i) = self.dock.slot(x).and_then(|n| self.dock.items.get(n)) { self.dock.drag = Some(dock::Drag { key: i.key.clone(), from: x, moved: false }); },
            WM_LBUTTONUP => {
                if self.dock.drag.take().is_some_and(|d| d.moved) { self.dock.save(); return; }
                if self.cancel_ring() { return; }
                if let Some(n) = self.dock.slot(x) { self.click(n, w & 8 != 0); } // 8 = Ctrl held
            }
            WM_MBUTTONUP => if let Some(n) = self.dock.slot(x) { if n < self.dock.items.len() { self.click(n, true); } },
            WM_RBUTTONUP => { self.cancel_ring(); let n = self.dock.slot(x); self.menu(n); }
            _ => {}
        }
    }

    fn over_dock(&self) -> bool {
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        let (r, top) = (self.region, self.sh - self.dock.h as i32);
        p.x >= r[0] && p.x < r[2] && p.y >= r[1] + top && p.y < r[3] + top
    }

    fn cancel_ring(&mut self) -> bool { if let Mode::Ring(r) = &mut self.over.mode { r.drop_it(); true } else { false } }

    fn on_bar(&mut self, m: u32, w: usize, x: f32) {
        let spot = self.bar.at(x);
        match m {
            WM_MOUSEMOVE => { track(self.bar_s.hwnd); if self.bar.hover != spot { self.bar.hover = spot; self.bar_dirty = true; } }
            WM_MOUSELEAVE => { self.bar.hover = None; self.bar_dirty = true; }
            WM_MOUSEWHEEL => { sys::nudge_volume((w >> 16) as i16 > 0); let _ = self.meter.0.send(()); }
            WM_LBUTTONUP | WM_RBUTTONUP => match spot {
                Some(Spot::Power) => self.show_power(),
                Some(Spot::Clock) => desktops::send_keys(&[VK_LWIN, VK_N]),
                // The notch has its own controls; Windows' panel is only for PCs without one.
                Some(Spot::Net | Spot::Battery | Spot::Controls | Spot::Volume) => if !sys::notch_controls() { desktops::send_keys(&[VK_LWIN, VK_A]) },
                Some(Spot::Tray(h, id)) => {
                    let mut p = POINT::default();
                    unsafe { let _ = GetCursorPos(&mut p); }
                    if let Some(i) = self.tray.icons.iter().find(|i| i.hwnd == h && i.uid == id) { i.click(m == WM_RBUTTONUP, p.x, p.y); }
                }
                None => if m == WM_RBUTTONUP { self.menu(None) },
            },
            _ => {}
        }
    }

    fn on_ring(&mut self, m: u32, w: usize, x: f32, y: f32) {
        let hit = if m == WM_LBUTTONUP { self.over.pick(x, y) } else { None };
        let (width, work) = (self.sw as f32, sys::work_area());
        let Mode::Ring(r) = &mut self.over.mode else { return };
        if r.closing.is_some() { return; }
        match m {
            WM_KEYDOWN | WM_SYSKEYDOWN => match VIRTUAL_KEY(w as u16) {
                VK_TAB => r.turn(if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 { -1.0 } else { 1.0 }),
                VK_RIGHT | VK_DOWN => r.turn(1.0),
                VK_LEFT | VK_UP => r.turn(-1.0),
                VK_RETURN | VK_SPACE => { let f = r.front(); r.land(f, work); }
                VK_ESCAPE => r.drop_it(),
                k if (VK_1.0..=VK_9.0).contains(&k.0) && ((k.0 - VK_1.0) as usize) < r.len() => r.land((k.0 - VK_1.0) as usize, work),
                _ => {}
            },
            WM_MOUSEWHEEL => r.turn(if (w >> 16) as i16 > 0 { -1.0 } else { 1.0 }),
            WM_LBUTTONDOWN => { r.drag = Some((x, r.target, 0.0)); unsafe { SetCapture(self.over_h); } }
            WM_MOUSEMOVE => if let Some((from, start, far)) = &mut r.drag {
                *far = far.max((x - *from).abs());
                if *far > 8.0 { r.target = *start - (x - *from) / (width * 0.42); }
            },
            WM_LBUTTONUP => {
                unsafe { let _ = ReleaseCapture(); }
                match r.drag.take() {
                    Some((_, _, far)) if far > 8.0 => r.target = r.target.round(),
                    Some(_) => match hit { Some(to) => r.land(to, work), None => r.drop_it() },
                    None => {}
                }
            }
            WM_KILLFOCUS => r.drop_it(),
            _ => {}
        }
    }
}

/// Wait for the edge requests while still answering messages: Windows asks every window, ours
/// included, to respond to the new layout before it lets the request finish.
fn settle(t: &std::thread::JoinHandle<()>) {
    let until = Instant::now() + Duration::from_secs(6);
    while !t.is_finished() && Instant::now() < until {
        unsafe {
            MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
        }
    }
}

static RESTART: AtomicU32 = AtomicU32::new(0);

/// Did the new version start and keep running for a few seconds?
fn healthy(c: std::io::Result<std::process::Child>) -> bool {
    let Ok(mut c) = c else { return false };
    for _ in 0..80 {
        if let Ok(Some(s)) = c.try_wait() { return s.success(); }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

fn order(ids: &[GUID], cur: usize) -> Vec<GUID> { let mut v = vec![ids[cur]]; v.extend(ids.iter().enumerate().filter(|i| i.0 != cur).map(|i| *i.1)); v }

fn track(h: HWND) { unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }); } }

/// Windows only lets the app that received the last input change focus; a no-op key press counts.
fn activate(h: HWND) {
    unsafe {
        if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h { return; }
        desktops::send_keys(&[NOTHING]);
        let _ = SetForegroundWindow(h);
    }
}
fn restore(h: HWND) { unsafe { let _ = ShowWindowAsync(h, SW_RESTORE); } activate(h); }

fn main() -> Result<()> {
    unsafe {
        let args: Vec<String> = std::env::args().collect();
        match args.get(1).map(String::as_str) {
            Some("--watch") => { sys::watchdog(args.get(2).and_then(|a| a.parse().ok()).unwrap_or(0)); return Ok(()); }
            Some("--restore") => { sys::show_taskbar(true); return Ok(()); }
            Some("--quit") => { if let Ok(h) = FindWindowW(w!("MacDockWnd"), None) { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); } return Ok(()); }
            _ => {}
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _one = CreateMutexW(None, true, w!("MacDockSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already running: opening the app again is how people look for its settings.
            if let Ok(h) = FindWindowW(w!("MacDockWnd"), None) { let _ = AllowSetForegroundWindow(apps::pid(h)); let _ = PostMessageW(Some(h), WM_SETTINGS, WPARAM(0), LPARAM(0)); }
            return Ok(());
        }
        // First run: start with Windows from now on. It can be turned off in the settings.
        if prefs::load().is_none() { sys::set_autostart(true); prefs::save(&prefs::Prefs::default()); } else { sys::mend_autostart(); }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // Dark right-click menus. Windows only offers this by number (135), so it is optional.
        if let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) {
            if let Some(f) = GetProcAddress(ux, PCSTR(135 as _)) { std::mem::transmute::<_, extern "system" fn(i32) -> i32>(f)(2); }
        }
        MAIN.store(GetCurrentThreadId(), Ordering::Relaxed);
        let me = std::env::current_exe().unwrap_or_default();
        let _ = std::process::Command::new(&me).args(["--watch", &GetCurrentProcessId().to_string()]).spawn();
        std::thread::spawn(|| {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyhook), None, 0);
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {}
            drop(hook);
        });
        let mut app = timed!("new", App::new()?);
        timed!("start", app.start());
        timed!("firstframe", app.render(0.0));
        for (a, b) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE), (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED)] {
            SetWinEventHook(a, b, None, Some(stirred), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        let mut last = Instant::now();
        let mut lively = true;
        while !app.quit {
            if !lively { MsgWaitForMultipleObjectsEx(None, app.nap(), QS_ALLINPUT, MWMO_INPUTAVAILABLE); last = Instant::now() - Duration::from_millis(6); }
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT { app.quit = true; }
                if m.message == WM_NEXT { push(Ev::Next { back: m.wParam.0 & 1 != 0, wins: m.wParam.0 & 2 != 0 }); continue; }
                if m.message == WM_PICK { push(Ev::Pick { cancel: m.wParam.0 != 0 }); continue; }
                DispatchMessageW(&m);
            }
            while let Some(e) = EVENTS.with(|q| q.borrow_mut().pop_front()) { app.handle(e); }
            app.tick();
            let dt = last.elapsed().as_secs_f32().min(0.05);
            last = Instant::now();
            lively = app.render(dt);
        }
        app.stop();
        let why = RESTART.load(Ordering::Relaxed);
        if why > 0 {
            let _ = CloseHandle(_one);
            let child = std::process::Command::new(&me).spawn();
            if why == 2 && !healthy(child) && update::roll_back(&me) {
                // The new version does not run here. Return to this one and do not retry that version.
                if let update::State::Ready(v) = app.updater.now() { let mut p = app.prefs.clone(); p.skip = v; prefs::save(&p); }
                let _ = std::process::Command::new(&me).spawn();
            }
        }
        Ok(())
    }
}
