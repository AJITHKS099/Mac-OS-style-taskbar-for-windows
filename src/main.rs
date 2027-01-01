#![windows_subsystem = "windows"]
//! macdock: a macOS-style dock, and 3D rings for switching windows and virtual desktops.
mod apps; mod capture; mod desktops; mod dock; mod find; mod geom; mod gfx; mod overlay; mod panel; mod prefs; mod shots; mod sys; mod touch; mod update;

use apps::hwnd;
use dock::Slot;
use overlay::Mode;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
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

pub enum Ev { Msg(isize, u32, usize, isize), /// Turn the ring, opening it first: of windows (Alt+Tab) or desktops (Ctrl+Alt+Tab).
    Next { back: bool, wins: bool }, /// Alt was let go, or Escape pressed: take the window in front or none.
    Pick { cancel: bool }, /// The mouse moved while the pointer is at the bottom edge.
    Pull(i32, i32), /// Four fingers on the touchpad.
    Swipe(touch::Swipe), /// Windows+F.
    Find }
thread_local! { static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) }; }
/// Window procedures only queue; everything is handled from the main loop, so nothing re-enters.
pub fn push(e: Ev) { EVENTS.with(|q| q.borrow_mut().push_back(e)); }

/// Unassigned key code: counts as input but means nothing to any app.
const NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
const WM_NEXT: u32 = WM_APP + 2;
const WM_SETTINGS: u32 = WM_APP + 3;
const WM_PICK: u32 = WM_APP + 4;
const WM_FIND: u32 = WM_APP + 5;
const WM_SWIPE: u32 = WM_APP + 6;
/// Off while a game or film fills the screen or a menu is open: then Alt+Tab stays with Windows.
static OUR_TABS: AtomicBool = AtomicBool::new(false);
static SWITCHING: AtomicBool = AtomicBool::new(false);
static F_HELD: AtomicBool = AtomicBool::new(false);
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
        | WM_KEYDOWN | WM_CHAR | WM_SYSKEYDOWN | WM_KILLFOCUS | WM_CLOSE | WM_DISPLAYCHANGE | WM_SETTINGS => { push(Ev::Msg(h.0 as isize, m, w.0, l.0)); LRESULT(0) }
        WM_INPUT => { if let Some((x, y)) = sys::felt(l) { push(Ev::Pull(x, y)); } DefWindowProcW(h, m, w, l) }
        WM_SYSKEYUP | WM_SYSCHAR => LRESULT(0), // no menu here for Alt to open
        // The settings window has no title bar; its top strip moves it, apart from the close button.
        WM_NCHITTEST if apps::class(h) == "MacDockSettings" => {
            let mut p = POINT { x: (l.0 & 0xffff) as i16 as i32, y: (l.0 >> 16 & 0xffff) as i16 as i32 };
            let _ = ScreenToClient(h, &mut p);
            let k = GetDpiForWindow(h) as f32 / 96.0;
            LRESULT(if (p.y as f32) < panel::HEAD * k && (p.x as f32) < (panel::W - 50.0) * k { HTCAPTION } else { HTCLIENT } as isize)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => { if w.0 != 0 { sys::make_room(false); if !sys::autostart() { touch::take_over(false); } } LRESULT(0) }
        WM_MOUSEACTIVATE if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, m, w, l),
    }
}

/// Windows keeps Alt+Tab, Ctrl+Alt+Tab and Windows+F for itself, so they have to be picked out here. Every other key is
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
        if key == VK_F {
            if !press { F_HELD.store(false, Ordering::Relaxed); }
            else if (down(VK_LWIN) || down(VK_RWIN)) && !down(VK_MENU) && !down(VK_CONTROL) && !down(VK_SHIFT) {
                // Windows does not see the F, and would open Start when the Windows key is let go.
                if !F_HELD.swap(true, Ordering::Relaxed) { desktops::send_keys(&[NOTHING]); tell(WM_FIND, 0); }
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

/// The dock slides away while a window fills the screen, and comes back over it when asked for.
struct Hide { up: bool, /// How far it has slid: 0 in place, 1 gone.
    down: f32, held: Instant, looked: Instant, /// Follows the mouse while the pointer is at the bottom edge.
    pull: Option<geom::Pull>, /// How long the window in front has been there.
    since: Instant, born: Instant, /// When the dock was pulled up.
    pulled: Option<Instant>, /// The window photographed last, and when.
    snap: (isize, Instant), front: (isize, bool), /// Where the slide goes, where it began and when.
    path: (f32, f32, Instant), /// A surface was made for a swipe that may not come.
    ready: Option<Instant>, /// A swipe down cleared the desktop.
    bare: bool, /// The ring is fading to show the desktop.
    veil: bool, /// The desktop being landed on: is the dock's place taken there?
    land: Option<bool>, /// What the notch was told last.
    told: (usize, Instant) }

struct App {
    g: gfx::Gfx, sw: i32, sh: i32, scale: f32,
    dock: dock::Dock, dock_s: gfx::Surface, over: overlay::Overlay, over_h: HWND, over_s: Option<gfx::Surface>,
    mem: desktops::Membership, apps: apps::Apps, bin_watch: Receiver<bool>, bin: bool,
    shots: shots::Shots, poured: HashMap<isize, (capture::Img, [f32; 4])>, animated: bool,
    dock_dirty: bool, region: [i32; 4], /// Something fills the whole screen.
    hidden: bool, hide: Hide,
    label: Option<(gfx::Surface, usize)>, label_font: windows::Win32::Graphics::DirectWrite::IDWriteTextFormat, snaps: Option<Receiver<(isize, capture::Img)>>,
    prefs: prefs::Prefs, updater: update::Updater, update_seen: update::State, by_hand: bool, panel: Option<panel::Panel>, find: Option<find::Find>,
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
            let dh = (180.0 * scale) as i32;
            let over = window(w!("MacDockOverlay"), WINDOW_EX_STYLE(0), 0, 0, sw, sh)?;
            let dock_h = window(w!("MacDockWnd"), WS_EX_NOACTIVATE, 0, sh - dh, sw, dh)?;
            // Two slow, unrelated jobs overlap here: icons and the graphics driver.
            let early = dock::early(scale);
            let g = timed!("gfx", gfx::Gfx::new()?);
            let now = Instant::now();
            Ok(App {
                dock: timed!("n-dock", dock::Dock::new(&g, early, sw as f32, dh as f32, scale)?), dock_s: timed!("n-surface", g.surface(dock_h, sw, dh, gfx::Kind::Draw)?),
                over: overlay::Overlay::new(sw, sh), over_h: over, over_s: None,
                mem: desktops::Membership::new()?, apps: Default::default(),
                bin_watch: sys::watch_bin(), bin: false, shots: shots::Shots::start(sw, sh, scale), poured: HashMap::new(),
                animated: true, dock_dirty: true, region: [0; 4], hidden: false, hide: Hide { up: true, down: 0.0, held: now, looked: now, pull: None, since: now, born: now, pulled: None, snap: (0, now), front: (0, false), path: (0.0, 0.0, now), veil: false, bare: false, ready: None, land: None, told: (0, now) },
                label: None, label_font: g.font(w!("Segoe UI Variable Text"), 15.0 * scale, false)?, snaps: None,
                scan: now - Duration::from_secs(9), slow: now - Duration::from_secs(9), quit: false,
                prefs: prefs::load().unwrap_or_default(), updater: update::Updater::start(std::env::current_exe().unwrap_or_default()), update_seen: update::State::Idle, by_hand: false, panel: None, find: None,
                g, sw, sh, scale,
            })
        }
    }

    fn start(&mut self) {
        unsafe {
            self.animated = sys::minimise_animation(true);
            sys::minimise_animation(self.animated);
            sys::make_room(true);
            touch::take_over(true);
            sys::show_taskbar(false);
            self.refresh();
            // Icons load side by side; show the dock once they are in rather than popping them up.
            timed!("s-icons", self.dock.gather(&self.g, Duration::from_millis(1200)));
            let _ = ShowWindow(self.dock_s.hwnd, SW_SHOWNOACTIVATE);
            timed!("s-shown", self.render(0.0));
            let (ids, cur) = desktops::list();
            self.shots.request(order(&ids, cur));
        }
    }

    fn stop(&mut self) {
        unsafe {
            sys::minimise_animation(self.animated);
            let _ = ShowWindow(self.dock_s.hwnd, SW_HIDE);
            let _ = ShowWindow(self.over_h, SW_HIDE);
            self.close_settings();
            self.close_find(false);
            self.label = None;
            OUR_TABS.store(false, Ordering::Relaxed);
            for h in [self.dock_s.hwnd, self.over_h] { let _ = DestroyWindow(h); }
            sys::make_room(false);
            touch::take_over(false);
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
    /// Open the search window, or close it if it is open.
    fn show_find(&mut self) {
        if self.find.is_some() { return self.close_find(true); }
        if self.busy() { return; }
        let before = unsafe { GetForegroundWindow().0 as isize };
        let (w, h) = ((find::W * self.scale) as i32, (find::H * self.scale) as i32);
        let Ok(hw) = window(w!("MacDockFind"), WINDOW_EX_STYLE(0), (self.sw - w) / 2, (self.sh as f32 * 0.2) as i32, w, h) else { return };
        self.find = self.g.surface(hw, w, h, gfx::Kind::Draw).and_then(|s| find::Find::new(&self.g, s, self.scale, before)).ok();
        self.draw_find();
        unsafe { let _ = ShowWindow(hw, SW_SHOW); }
        activate(hw);
    }
    fn draw_find(&self) {
        let Some(f) = &self.find else { return };
        f.draw(&self.g);
        // Only the part in use takes clicks.
        unsafe { SetWindowRgn(f.surface.hwnd, Some(CreateRectRgn(0, 0, f.surface.w, f.tall())), false); }
    }
    fn close_find(&mut self, back: bool) {
        let Some(f) = self.find.take() else { return };
        let (h, before) = (f.surface.hwnd, hwnd(f.before));
        drop(f);
        unsafe { if back && IsWindow(Some(before)).as_bool() { activate(before); } let _ = DestroyWindow(h); }
    }
    fn open_hit(&mut self, h: find::Hit) { self.close_find(false); apps::launch(&h.key); }

    fn on_find(&mut self, m: u32, w: usize, y: f32) {
        let Some(f) = &mut self.find else { return };
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let was = f.field.string();
        let mut open = None;
        match m {
            WM_KILLFOCUS | WM_CLOSE => return self.close_find(false),
            WM_MOUSEMOVE => match f.at(y).filter(|_| { let mut p = POINT::default(); unsafe { let _ = GetCursorPos(&mut p); } f.moved((p.x, p.y)) }) { Some(n) if n != f.sel => f.sel = n, _ => return },
            WM_LBUTTONUP => open = f.at(y).and_then(|n| { f.sel = n; f.enter() }),
            WM_CHAR => if w >= 32 && w != 127 { f.field.unit(w as u16); },
            WM_KEYDOWN => match VIRTUAL_KEY(w as u16) {
                VK_ESCAPE => return self.close_find(true),
                VK_RETURN => open = f.enter(),
                VK_DOWN => f.step(1), VK_UP => f.step(-1),
                VK_TAB => f.step(if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 { -1 } else { 1 }),
                VK_BACK => f.field.back(ctrl), VK_DELETE => f.field.delete(),
                VK_LEFT => f.field.go(if f.field.all { 0 } else { f.field.at as isize - 1 }),
                VK_RIGHT => f.field.go(if f.field.all { isize::MAX } else { f.field.at as isize + 1 }),
                VK_HOME => f.field.go(0), VK_END => f.field.go(isize::MAX),
                VK_A if ctrl => f.field.all = !f.field.text.is_empty(),
                VK_V if ctrl => if let Some(t) = sys::pasted() { f.field.insert(&t.split_whitespace().collect::<Vec<_>>().join(" ")); },
                _ => return,
            },
            _ => return,
        }
        if let Some(h) = open { return self.open_hit(h); }
        if f.field.string() != was { f.changed(); }
        self.draw_find();
    }
    fn restart_updated(&mut self) { RESTART.store(2, Ordering::Relaxed); self.quit = true; }

    fn refresh(&mut self) {
        self.scan = Instant::now();
        let w = self.apps.windows(&self.mem);
        if self.dock.update(&w) { self.dock_dirty = true; }
        self.poured.retain(|h, _| w.iter().any(|x| x.h == *h));
    }

    /// Does a maximised, snapped or full-screen window reach the bottom edge where the dock is?
    /// On the desktop given, or the one in view.
    fn covered(&self, on: Option<GUID>) -> bool {
        let r = self.region;
        self.dock.items.iter().flat_map(|i| &i.wins).any(|w| unsafe {
            let h = hwnd(*w);
            if IsIconic(h).as_bool() || MonitorFromWindow(h, MONITOR_DEFAULTTONULL) != MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) { return false; }
            let f = capture::frame_rect(h);
            (IsZoomed(h).as_bool() || geom::fills([f.left, f.top, f.right, f.bottom], r[0], r[2], self.sh)) && on.map_or_else(|| self.mem.on_current(h), |d| self.mem.of(h) == Some(d))
        })
    }

    /// Decide whether the dock should be up.
    fn look(&mut self) {
        self.hide.looked = Instant::now();
        // While a ring or a minimise runs, leave it as it is.
        if !self.over.off() { return; }
        if self.hide.ready.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) { self.hide.ready = None; self.over_s = None; }
        self.hidden = sys::fullscreen(self.sw, self.sh);
        OUR_TABS.store(!self.hidden, Ordering::Relaxed);
        let front = unsafe { GetForegroundWindow() };
        if self.hide.front.0 != front.0 as isize { self.hide.front = (front.0 as isize, sys::is_start(front)); self.hide.since = Instant::now(); }
        let mut p = POINT::default();
        let held = unsafe { let _ = GetCursorPos(&mut p); [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|b| GetAsyncKeyState(b.0 as i32) < 0) };
        self.keep_picture(front, p);
        // Never in games, films or anything else that has the whole screen or the pointer to itself.
        let low = !self.hide.up && !self.hidden && p.y >= self.sh - 1 && (0..self.sw).contains(&p.x) && !held && !sys::pointer_taken(self.sw, self.sh);
        if low != self.hide.pull.is_some() { self.hide.pull = low.then(Default::default); sys::feel_mouse(self.dock_s.hwnd, low); }
        if p.y < self.sh - (dock::HEIGHT * self.scale) as i32 { self.hide.pulled = None; }
        let over = self.hidden || self.covered(None);
        // Before it slides in, or while it stays; not while it slides out from under the change.
        if over != self.dock.solid && (self.hide.up || over) { self.dock.solid = over; self.dock_dirty = true; }
        // Pulled up beside its icons, it waits a little for the pointer to get there.
        let hand = self.hide.pulled.is_some_and(|t| t.elapsed() < Duration::from_millis(1200)) || self.hide.up && self.over_dock() || self.dock.drag.is_some();
        // Only a pointer that slips off gets a moment to come back.
        if hand { self.hide.held = Instant::now(); }
        let up = hand || self.hide.front.1 || !over || self.hide.up && self.hide.held.elapsed() < Duration::from_millis(350);
        if up && !self.hide.up {
            // Above whatever fills the screen, without taking its focus or moving it.
            self.lift_dock();
        }
        self.hide.up = up;
    }
    /// A minimised window cannot be photographed, so remember how it looked: once when it comes to the front, and
    /// again when the pointer nears its buttons. It is what pours out of the dock when the window is opened.
    fn keep_picture(&mut self, h: HWND, p: POINT) {
        let id = h.0 as isize;
        if self.hidden || !self.dock.items.iter().any(|i| i.wins.contains(&id)) || unsafe { IsIconic(h).as_bool() } { return; }
        let r = capture::frame_rect(h);
        let near = p.y >= r.top && p.y < r.top + (60.0 * self.scale) as i32 && p.x < r.right && p.x > r.right - (r.right - r.left) * 2 / 5;
        let (last, at) = self.hide.snap;
        if !((last != id || at < self.hide.since) && self.hide.since.elapsed() > Duration::from_millis(700) || near && (last != id || at.elapsed() > Duration::from_millis(1500))) { return; }
        self.hide.snap = (id, Instant::now());
        let keep = self.shots.keep.clone();
        std::thread::spawn(move || if let Some(i) = capture::window(hwnd(id)) {
            let mut k = keep.lock().unwrap();
            // Full-size pictures are big, so only a handful.
            if k.last.len() > 7 { if let Some(o) = k.last.keys().copied().find(|o| *o != id) { k.last.remove(&o); } }
            k.last.insert(id, std::sync::Arc::new(i));
        });
    }
    fn lift_dock(&self) { unsafe { let _ = SetWindowPos(self.dock_s.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW); } }

    /// While desktops are being switched the dock is away and the notch a slit. Both come back during the
    /// landing, unless a window has their place there.
    fn follow(&mut self) {
        let Mode::Ring(r) = &self.over.mode else { self.hide.land = None; return };
        // Switching windows leaves the dock alone; the notch should not pop out in between either.
        if !r.panes.is_empty() { if !self.hide.up { self.tell_notch(1); } return; }
        let Some((at, _, _, to)) = r.closing else { self.hide.up = false; self.hide.land = None; return self.tell_notch(1) };
        let (id, home, quick, sw, sh) = (r.ids[to], r.home, r.quick, self.sw, self.sh);
        let over = match self.hide.land {
            Some(o) => o,
            None => {
                // Windows changes desktops behind the ring, so it is ready by the time the ring goes.
                if to != home || quick { std::thread::spawn(move || {
                    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
                    desktops::switch(to);
                    sys::hush_label(sw, sh);
                }); }
                let o = self.covered(Some(id));
                self.hide.land = Some(o);
                o
            }
        };
        if over { self.tell_notch(1); }
        else if at.elapsed() > Duration::from_millis(240) {
            if !self.hide.up { if self.dock.solid { self.dock.solid = false; self.dock_dirty = true; } self.lift_dock(); self.hide.up = true; }
            self.tell_notch(2);
        }
    }
    /// 1: be a slit, 2: be the closed notch. It holds for a moment after the last word, until the notch has seen for itself.
    fn tell_notch(&mut self, how: usize) {
        if self.hide.told.0 == how && self.hide.told.1.elapsed() < Duration::from_millis(600) { return; }
        self.hide.told = (how, Instant::now());
        sys::tell_notch(how, 1500);
    }

    /// Start a slide when the dock should be elsewhere, and keep track of it.
    fn slide(&mut self) {
        let to = !self.hide.up as u8 as f32;
        const UP: f32 = 0.45; const DOWN: f32 = 0.32;
        if self.hide.path.0 != to {
            self.hide.path = (to, self.hide.down, Instant::now());
            let far = (dock::HEIGHT + 24.0) * self.scale;
            let _ = self.g.slide(&self.dock_s, self.hide.down * far, to * far, if to == 0.0 { UP } else { DOWN }, to == 0.0);
        }
        if self.hide.down == to { return; }
        let (_, from, began) = self.hide.path;
        let t = began.elapsed().as_secs_f32();
        self.hide.down = if to == 0.0 { from * (1.0 - geom::ease_out(t / UP)) } else { from + (1.0 - from) * geom::ease_in_out(t / DOWN) };
        if (self.hide.down - to).abs() < 0.001 { self.hide.down = to; }
        if self.hide.down == 1.0 { self.dock.mouse = None; unsafe { let _ = ShowWindow(self.dock_s.hwnd, SW_HIDE); } }
    }

    /// Cheap checks that no notification exists for.
    fn glance(&mut self) {
        // An update that installed itself takes effect while nobody is at the computer.
        if self.prefs.auto_update && matches!(self.update_seen, update::State::Ready(_)) && sys::away() > 300 && self.over.off() && !self.hidden { self.restart_updated(); }
        sys::show_taskbar(false);
    }

    fn tick(&mut self) {
        let age = self.scan.elapsed();
        // Nothing slow while something glides: a late frame shows.
        let gliding = self.hide.down != self.hide.path.0 || matches!(&self.over.mode, Mode::Ring(r) if r.closing.is_some());
        if !gliding && (age > Duration::from_secs(4) || age > Duration::from_millis(120) && STIRRED.swap(false, Ordering::Relaxed)) { timed!("refresh", self.refresh()); }
        if self.hide.looked.elapsed() > Duration::from_millis(if STIRRED.load(Ordering::Relaxed) { 30 } else { 140 }) { self.look(); }
        if !gliding && self.slow.elapsed() > Duration::from_millis(500) {
            self.slow = Instant::now();
            self.glance();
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
        while let Ok(b) = self.bin_watch.try_recv() { self.bin = b; self.dock.renew_bin(); }
        if let Some((news, open)) = self.find.as_mut().map(|f| f.gather(&self.g)) {
            if let Some(h) = open { self.open_hit(h); } else if news { self.draw_find(); }
        }
        if self.dock.gather(&self.g, Duration::ZERO) { self.dock_dirty = true; STIRRED.store(true, Ordering::Relaxed); }
        while !gliding { let Ok((id, i)) = self.shots.got.try_recv() else { break }; timed!("store", self.store(id, &i)); }
        while let Some(Ok((h, i))) = self.snaps.as_ref().map(|r| r.try_recv()) {
            if let Mode::Ring(r) = &mut self.over.mode { if let Some(p) = r.panes.iter_mut().find(|p| p.win == h) { p.tex = self.g.texture(&i).ok(); p.size = (i.w as f32, i.h as f32); } }
        }
        // Uncover only once Windows really shows the chosen desktop, but do not wait forever.
        let late = match (&self.over.mode, self.over.hide_at) { (Mode::Ring(r), Some(_)) => r.closing.is_some_and(|c| r.panes.is_empty() && (c.3 != r.home || r.quick) && c.0.elapsed() < Duration::from_millis(1800) && desktops::list().1 != c.3), _ => false };
        let due = !late && self.over.hide_at.is_some_and(|t| t <= Instant::now());
        // Fade out over what is real: the picture of a desktop has no icons, and that of a window may be old.
        let soft = match &self.over.mode { Mode::Ring(r) => r.panes.is_empty(), Mode::Pour(p) => p.open, Mode::Off => false };
        if let (true, true, false, Some(s)) = (due, soft, self.hide.veil, &self.over_s) {
            if self.g.fade(s, 1.0, 0.0, 0.16).is_ok() { self.hide.veil = true; self.over.hide_at = Some(Instant::now() + Duration::from_millis(180)); }
        }
        if due && self.over.hide_at.is_some_and(|t| t <= Instant::now()) {
            self.hide.veil = false;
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
        due.min(if STIRRED.load(Ordering::Relaxed) { 60 } else { 150 })
    }

    fn busy(&self) -> bool { !self.over.off() && self.over.hide_at.is_none() }

    fn render(&mut self, dt: f32) -> bool {
        self.follow();
        self.slide();
        let moving = self.dock.tick(dt);
        let over = self.busy();
        if moving || self.dock_dirty {
            self.dock_dirty = false;
            let r = self.dock.region();
            if r != self.region { self.region = r; unsafe { SetWindowRgn(self.dock_s.hwnd, Some(CreateRectRgn(r[0], r[1], r[2], r[3])), false); } }
            let d = &mut self.dock;
            let _ = timed!("dockframe", self.g.draw(&self.dock_s, !over, |g| timed!("dockdraw", d.draw(g))));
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
                if to != r.home { wait = 60; }
                match sys::first_on(&self.mem, &id) { Some(h) => activate(h), None => unsafe { if let Ok(p) = FindWindowW(w!("Progman"), None) { activate(p); } } }
            }
            Mode::Pour(p) if p.open => { restore(hwnd(p.win)); wait = 190; }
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
            // Taking focus lifts the ring to the very top; the dock, and a notch if there is one, belong above it.
            for h in [Some(self.dock_s.hwnd), sys::notch(self.sw, self.sh)].into_iter().flatten() { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS); }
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

    /// Four fingers sideways: the same ring as Ctrl+Alt+Tab, turned by hand. Windows slides the desktops as well,
    /// but the ring covers that.
    fn swipe(&mut self, s: touch::Swipe) {
        use touch::Swipe::*;
        let desks = matches!(&self.over.mode, Mode::Ring(r) if r.panes.is_empty());
        match s {
            Up | Down if self.busy() || self.hidden || !touch::ours() => {}
            // What Windows does with these: up shows all windows, down the desktop, and each undoes the other.
            Up => { let bare = std::mem::take(&mut self.hide.bare) && matches!(apps::class(unsafe { GetForegroundWindow() }).as_str(), "Progman" | "WorkerW"); desktops::send_keys(&[VK_LWIN, if bare { VK_D } else { VK_TAB }]); }
            Down => match apps::class(unsafe { GetForegroundWindow() }).as_str() {
                "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame" => desktops::send_keys(&[VK_LWIN, VK_TAB]),
                "Progman" | "WorkerW" => {}
                _ => { self.hide.bare = true; desktops::send_keys(&[VK_LWIN, VK_D]); }
            },
            Touch => if !self.busy() && !self.hidden && touch::ours() { let (ids, cur) = desktops::list(); if ids.len() > 1 {
                self.shots.request(order(&ids, cur));
                // Its big surface takes a moment to make, so have it ready before the fingers move.
                if self.over.off() && self.over_s.is_none() { self.over_s = self.g.surface(self.over_h, self.sw, self.sh, gfx::Kind::Solid).ok(); self.hide.ready = Some(Instant::now()); }
            } },
            Begin if desks => {
                if let (true, Some(s)) = (self.hide.veil, &self.over_s) { let _ = self.g.fade(s, 0.5, 1.0, 0.08); }
                (self.hide.veil, self.hide.land, self.over.hide_at) = (false, None, None);
                if let Mode::Ring(r) = &mut self.over.mode { r.take(); }
            }
            Begin => {
                if self.busy() || self.hidden || !touch::ours() { return; }
                let (ids, cur) = desktops::list();
                if ids.len() < 2 { return; }
                self.close_find(false);
                // The picture was asked for when the fingers touched. If it comes later, it slips in while the ring opens.
                let until = Instant::now() + Duration::from_millis(if self.over.pics.contains_key(&ids[cur]) { 20 } else { 150 });
                while let Ok((id, i)) = self.shots.got.recv_timeout(until.saturating_duration_since(Instant::now())) { self.store(id, &i); if id == ids[cur] { break; } }
                if !self.over.pics.contains_key(&ids[cur]) { return; }
                if self.hide.ready.take().is_none() { self.over_s = None; }
                self.over.open_ring(ids, cur);
                if let Mode::Ring(r) = &mut self.over.mode { r.take(); }
                self.effect(0.0);
                // Not the keyboard: Windows moves that itself when it changes desktops, which would look like leaving.
                self.show_overlay(false);
            }
            Move(d) => if let Mode::Ring(r) = &mut self.over.mode { if let Some(g) = r.grab { r.target = g + d * touch::GAIN; } },
            End(v) => if let Mode::Ring(r) = &mut self.over.mode { if let Some(g) = r.grab { r.fling(touch::steps((r.target - g) / touch::GAIN, v)); } },
        }
    }

    fn next(&mut self, back: bool, wins: bool) {
        // Alt+Tab again while the last switch is still landing: finish that one first.
        if wins && matches!(&self.over.mode, Mode::Ring(r) if r.closing.is_some() && !r.panes.is_empty()) {
            if self.over.hide_at.is_none() { self.landed(); }
            self.over.hide_at = None;
            self.over.mode = Mode::Off;
        }
        // The same for desktops, once Windows shows the chosen one.
        if matches!(&self.over.mode, Mode::Ring(r) if self.over.hide_at.is_some() && r.panes.is_empty() && r.closing.is_some_and(|c| c.3 == desktops::list().1)) { self.over.hide_at = None; self.hide.land = None; self.over.mode = Mode::Off; }
        self.hide.veil = false;
        if let Mode::Ring(r) = &mut self.over.mode { r.turn(if back { -1.0 } else { 1.0 }); return; }
        if self.busy() || self.hidden { return; }
        self.close_find(true);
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
        if let Some(s) = &self.over_s { let _ = self.g.fade(s, 0.0, 1.0, 0.12); }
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
        // The newest picture there is; without any, a dark card does.
        let last = self.shots.keep.lock().unwrap().last.remove(&h);
        let pic = self.poured.remove(&h).or_else(|| {
            let rc = sys::restored(h, sys::work_area())?;
            Some((last.map_or_else(|| capture::Img::solid(64, 40, [24, 22, 22, 255]), |i| std::sync::Arc::try_unwrap(i).unwrap_or_else(|i| (*i).clone())), rc))
        });
        // The last effect may still be waiting to go.
        if self.over.hide_at.is_some() && matches!(self.over.mode, Mode::Pour(_)) { self.over.hide_at = None; self.over.mode = Mode::Off; self.over_s = None; self.hide.veil = false; }
        if let (Some((p, rc)), Some(i), true) = (pic, self.dock.target(key), self.over.off() && self.mem.on_current(hwnd(h))) {
            if self.over.pour(&self.g, h, &p, rc, [i[0], i[1], i[2] + top], true) {
                self.effect(0.0);
                self.show_overlay(false);
                sys::minimise_animation(false);
                return;
            }
        }
        restore(hwnd(h));
    }

    fn click(&mut self, s: Slot, fresh: bool) {
        let n = match s {
            // Exactly what the Windows key does, so it opens Start and also closes it.
            Slot::Start => return desktops::send_keys(&[VK_LWIN]),
            Slot::Find => return self.show_find(),
            Slot::Bin => return apps::launch(apps::BIN),
            Slot::App(n) => n,
        };
        let Some(it) = self.dock.items.get(n) else { return };
        let key = it.key.clone();
        let front = unsafe { GetForegroundWindow().0 as isize };
        if fresh || it.wins.is_empty() { self.dock.bounce(&key); self.dock_dirty = true; apps::launch(&key); return; }
        if it.wins.contains(&front) { return self.minimise(front, &key); }
        // `wins` runs front to back, so this is the one used last.
        let h = *it.wins.iter().find(|h| unsafe { !IsIconic(hwnd(**h)).as_bool() }).unwrap_or(&it.wins[0]);
        self.open(h, &key);
    }

    fn menu(&mut self, s: Option<Slot>) {
        // The same menu Windows shows for its own Start button.
        if s == Some(Slot::Start) { return desktops::send_keys(&[VK_LWIN, VK_X]); }
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let add = |id: usize, t: &str, on: bool| { let _ = AppendMenuW(m, MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED }, id, &HSTRING::from(t.replace('&', "&&"))); };
            let line = || { let _ = AppendMenuW(m, MF_SEPARATOR, 0, None); };
            let it = match s { Some(Slot::App(n)) => self.dock.items.get(n), _ => None }.map(|i| (i.key.clone(), i.wins.clone(), i.pinned));
            if let Some((_, wins, pinned)) = &it {
                for (i, w) in wins.iter().enumerate().take(20) { let mut t: String = apps::title(hwnd(*w)).chars().take(60).collect(); if t.is_empty() { t = "Window".into(); } add(100 + i, &t, false); }
                if !wins.is_empty() { line(); }
                add(1, if wins.is_empty() { "Open" } else { "New window" }, false);
                add(2, "Keep in Dock", *pinned);
                if !wins.is_empty() { add(3, if wins.len() > 1 { "Close all windows" } else { "Close" }, false); }
            } else if s == Some(Slot::Bin) {
                add(6, "Open", false);
                let _ = AppendMenuW(m, if self.bin { MF_STRING } else { MF_GRAYED }, 7, w!("Empty Recycle Bin…"));
            }
            if it.is_some() || s == Some(Slot::Bin) { line(); }
            add(4, "Dock settings…", false);
            if it.is_none() {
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

    fn handle(&mut self, e: Ev) {
        let (h, m, w, l) = match e {
            Ev::Next { back, wins } => return timed!("next", self.next(back, wins)),
            Ev::Pick { cancel } => return self.pick(cancel),
            Ev::Pull(x, y) => {
                let t = self.hide.born.elapsed().as_secs_f32();
                if self.hide.pull.as_mut().is_some_and(|p| p.add(x, y, t)) { self.hide.pulled = Some(Instant::now()); self.look(); }
                return;
            }
            Ev::Swipe(s) => return self.swipe(s),
            Ev::Find => return self.show_find(),
            Ev::Msg(h, m, w, l) => (h, m, w, l),
        };
        let (x, y) = ((l & 0xffff) as i16 as f32, (l >> 16 & 0xffff) as i16 as f32);
        if self.panel.as_ref().is_some_and(|p| p.surface.hwnd.0 as isize == h) { return self.on_settings(m, w, x, y); }
        if self.find.as_ref().is_some_and(|p| p.surface.hwnd.0 as isize == h) { return self.on_find(m, w, y); }
        if matches!(m, WM_KILLFOCUS | WM_CLOSE) && h != self.dock_s.hwnd.0 as isize && h != self.over_h.0 as isize { return; }
        if m == WM_SETTINGS { return self.show_settings(); }
        if m == WM_CLOSE { self.quit = true; return; }
        // A different screen size changes everything; the simplest correct answer is a fresh start.
        if m == WM_DISPLAYCHANGE { if (x as i32, y as i32) != (self.sw, self.sh) && w != 0 { self.quit = true; RESTART.store(1, Ordering::Relaxed); } return; }
        if h == self.dock_s.hwnd.0 as isize { self.on_dock(m, w, x, y) }
        else if h == self.over_h.0 as isize { self.on_ring(m, w, x, y) }
    }

    fn on_dock(&mut self, m: u32, w: usize, x: f32, y: f32) {
        match m {
            WM_MOUSEMOVE => {
                if self.dock.mouse.is_none() { track(self.dock_s.hwnd); }
                // The window is wider than the dock so that grown icons fit; beside them nothing should react.
                if self.dock.drag.is_none() && !self.dock.on(x, y) { self.dock.mouse = None; self.dock_dirty = true; return; }
                self.dock.mouse = Some((x, y));
                self.dock_dirty = true;
                let slot = self.dock.slot(x);
                if let Some(d) = &mut self.dock.drag {
                    if (x - d.from).abs() > 10.0 * self.scale { d.moved = true; }
                    if d.moved {
                        let at = self.dock.items.iter().position(|i| i.key == d.key);
                        if let (Some(a), Some(Slot::App(b))) = (at, slot) { if a != b { let i = self.dock.items.remove(a); self.dock.items.insert(b, i); dock::group(&mut self.dock.items); } }
                    }
                }
            }
            // An effect sliding in underneath is not the mouse leaving.
            WM_MOUSELEAVE if self.busy() && self.over_dock() => track(self.dock_s.hwnd),
            WM_MOUSELEAVE => { self.dock.mouse = None; self.dock.drag = None; self.dock_dirty = true; }
            WM_LBUTTONDOWN => if let Some(i) = self.dock.slot(x).and_then(|s| match s { Slot::App(n) => self.dock.items.get(n), _ => None }) { self.dock.drag = Some(dock::Drag { key: i.key.clone(), from: x, moved: false }); },
            WM_LBUTTONUP => {
                if self.dock.drag.take().is_some_and(|d| d.moved) { self.dock.save(); return; }
                if self.cancel_ring() { return; }
                if let Some(n) = self.dock.slot(x) { self.click(n, w & 8 != 0); } // 8 = Ctrl held
            }
            WM_MBUTTONUP => if let Some(s @ Slot::App(_)) = self.dock.slot(x) { self.click(s, true); },
            WM_RBUTTONUP => { self.cancel_ring(); let n = self.dock.slot(x); self.menu(n); }
            _ => {}
        }
    }

    fn over_dock(&self) -> bool {
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        self.dock.on(p.x as f32, (p.y - (self.sh - self.dock.h as i32)) as f32)
    }

    fn cancel_ring(&mut self) -> bool { if let Mode::Ring(r) = &mut self.over.mode { r.drop_it(); true } else { false } }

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
            Some("--restore") => { sys::make_room(false); touch::take_over(false); sys::show_taskbar(true); return Ok(()); }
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
        touch::listen(|s| {
            let (k, v) = match s { touch::Swipe::Touch => (0, 0.0), touch::Swipe::Begin => (1, 0.0), touch::Swipe::Move(d) => (2, d), touch::Swipe::End(v) => (3, v), touch::Swipe::Up => (4, 0.0), touch::Swipe::Down => (5, 0.0) };
            let _ = PostThreadMessageW(MAIN.load(Ordering::Relaxed), WM_SWIPE, WPARAM(k), LPARAM((v * 1e4) as isize));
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
                if m.message == WM_FIND { push(Ev::Find); continue; }
                if m.message == WM_SWIPE { let v = m.lParam.0 as f32 / 1e4; push(Ev::Swipe(match m.wParam.0 { 0 => touch::Swipe::Touch, 1 => touch::Swipe::Begin, 2 => touch::Swipe::Move(v), 3 => touch::Swipe::End(v), 4 => touch::Swipe::Up, _ => touch::Swipe::Down })); continue; }
                // Only the search window takes text.
                if m.message == WM_KEYDOWN && app.find.as_ref().is_some_and(|f| f.surface.hwnd == m.hwnd) { let _ = TranslateMessage(&m); }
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
