//! The search window (Windows+F): apps, files and the web. Nothing leaves this computer until a web
//! result is opened.
use crate::{apps, capture::Img, gfx::*};
use std::collections::{HashMap, VecDeque};
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

pub const W: f32 = 680.0; const BOX: f32 = 62.0; const ROW: f32 = 50.0; const EDGE: f32 = 8.0; const ROWS: usize = 8;
pub const H: f32 = BOX + EDGE * 2.0 + ROW * ROWS as f32;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort { App, Folder, File, Site, Web }
#[derive(Clone, PartialEq, Debug)]
pub struct Hit { pub sort: Sort, /// What opens it.
    pub key: String, pub title: String, pub sub: String }

/// How well a name answers what was typed; `None` if it does not. `q` is in lower case.
pub fn score(name: &str, q: &str) -> Option<f32> {
    let n = name.to_lowercase();
    let starts = |w: &str| n.match_indices(w).any(|(i, _)| i == 0 || !n[..i].chars().next_back().is_some_and(char::is_alphanumeric));
    let base = if n == q { 100.0 }
        else if n.starts_with(q) { 85.0 }
        else if starts(q) { 70.0 }
        else if q.split_whitespace().all(starts) { 60.0 }
        else if q.len() > 1 && !q.contains(' ') && n.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect::<String>().starts_with(q) { 55.0 }
        else if q.split_whitespace().all(|w| n.contains(w)) { 35.0 }
        else { return None };
    Some(base - (n.chars().count() as f32 * 0.15).min(12.0))
}

/// A web address typed as is, such as "github.com/user".
pub fn address(q: &str) -> Option<String> {
    if q.contains(char::is_whitespace) { return None; }
    if q.starts_with("http://") || q.starts_with("https://") { return Some(q.into()); }
    let host = q.split(['/', '?', '#']).next()?;
    let (name, end) = host.rsplit_once('.')?;
    const ENDS: [&str; 24] = ["com", "org", "net", "io", "dev", "app", "ai", "in", "co", "uk", "us", "eu", "de", "fr", "me", "tv", "gg", "edu", "gov", "info", "xyz", "jp", "ca", "au"];
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.') && ENDS.contains(&end.to_lowercase().as_str())).then(|| format!("https://{q}"))
}

pub fn web(q: &str) -> String {
    let mut s = String::from("https://www.google.com/search?q=");
    for b in q.bytes() { match b { b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => s.push(b as char), b' ' => s.push('+'), _ => s += &format!("%{b:02X}") } }
    s
}

pub struct Entry { path: Box<str>, dir: bool, depth: u8 }

/// The best few answers, and always a way to look on the web.
pub fn rank(list: &[(String, String)], files: &[Entry], typed: &str) -> Vec<Hit> {
    let q = typed.trim().to_lowercase();
    if q.is_empty() { return vec![]; }
    let mut v: Vec<(f32, Hit)> = vec![];
    for (name, key) in list {
        let Some(s) = score(name, &q) else { continue };
        let s = s + if name.to_lowercase().contains("uninstall") { -40.0 } else { 25.0 };
        v.push((s, Hit { sort: Sort::App, key: key.clone(), title: name.clone(), sub: "App".into() }));
    }
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.dedup_by(|a, b| a.1.title == b.1.title);
    v.truncate(5);
    // Sort references first: with one letter typed nearly every file matches.
    let mut f: Vec<(f32, &Entry)> = files.iter().filter_map(|e| {
        let name = e.path.rsplit('\\').next()?;
        let stem = if e.dir { name } else { name.rsplit_once('.').map_or(name, |n| n.0) };
        let s = score(stem, &q).into_iter().chain(score(name, &q)).reduce(f32::max)?;
        Some((s - e.depth as f32 * 1.5 + if e.dir { 2.0 } else { 0.0 }, e))
    }).collect();
    f.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.path.len().cmp(&b.1.path.len())));
    for (s, e) in f.into_iter().take(ROWS - 1) {
        let (dir, name) = e.path.rsplit_once('\\').unwrap_or(("", &e.path));
        v.push((s, Hit { sort: if e.dir { Sort::Folder } else { Sort::File }, key: e.path.to_string(), title: name.trim_end_matches(".lnk").trim_end_matches(".url").into(), sub: dir.into() }));
    }
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut v: Vec<Hit> = v.into_iter().map(|h| h.1).collect();
    let site = address(typed.trim());
    v.truncate(ROWS - 1 - site.is_some() as usize);
    if let Some(u) = site { v.insert(0, Hit { sort: Sort::Site, title: format!("Open {}", typed.trim()), sub: "Website".into(), key: u }); }
    v.push(Hit { sort: Sort::Web, key: web(typed.trim()), title: format!("Search the web for “{}”", typed.trim()), sub: "Google, in your browser".into() });
    v
}

/// Everything in the Start menu's list: name and what opens it.
fn installed() -> Vec<(String, String)> {
    let text = |i: &IShellItem, k| unsafe { i.GetDisplayName(k).ok().and_then(|p| { let s = p.to_string().ok(); CoTaskMemFree(Some(p.0 as _)); s }) };
    let mut v = vec![];
    unsafe {
        let Ok(all) = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None).and_then(|f| f.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems)) else { return v };
        loop {
            let mut one = [None];
            if all.Next(&mut one, None).is_err() { break; }
            let Some(i) = one[0].take() else { break };
            if let (Some(n), Some(id)) = (text(&i, SIGDN_NORMALDISPLAY), text(&i, SIGDN_PARENTRELATIVEPARSING)) { v.push((n, format!("shell:AppsFolder\\{id}"))); }
        }
    }
    v
}

/// Personal folders first, then other built-in drives.
fn places() -> VecDeque<(PathBuf, u8)> {
    let mut v: VecDeque<(PathBuf, u8)> = [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Videos, FOLDERID_Music].iter().filter_map(|id| unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        Some((PathBuf::from(s?), 0))
    }).collect();
    let system = std::env::var("SystemDrive").unwrap_or("C:".into());
    let on = unsafe { GetLogicalDrives() };
    for n in 0..26 {
        let d = format!("{}:", (b'A' + n) as char);
        // 3 is a disk that is part of this computer, not a network share or a stick.
        if on >> n & 1 == 1 && !d.eq_ignore_ascii_case(&system) && unsafe { GetDriveTypeW(&HSTRING::from(format!("{d}\\"))) } == 3 { v.push_back((format!("{d}\\").into(), 1)); }
    }
    v
}

/// Read one folder. Hidden things and folders full of generated files are left out.
fn read(at: &(PathBuf, u8), cloud: &str, files: &mut Vec<Entry>, todo: &mut VecDeque<(PathBuf, u8)>) {
    for e in std::fs::read_dir(&at.0).into_iter().flatten().flatten() {
        let (Ok(m), name) = (e.metadata(), e.file_name()) else { continue };
        let (a, name) = (m.file_attributes(), name.to_string_lossy());
        if a & 6 != 0 || name.starts_with('.') || name.starts_with('$') { continue; } // hidden, system
        let (dir, p) = (a & 16 != 0, e.path());
        let Some(s) = p.to_str() else { continue };
        if dir {
            if matches!(&*name, "node_modules" | "target" | "venv" | "__pycache__" | "Windows" | "Program Files" | "Program Files (x86)" | "ProgramData") { continue; }
            // A folder that points elsewhere could lead in circles; OneDrive marks its own ones like that too.
            if a & 0x400 == 0 || !cloud.is_empty() && s.starts_with(cloud) { todo.push_back((p.clone(), at.1.saturating_add(1))); }
        }
        files.push(Entry { path: s.into(), dir, depth: at.1 });
    }
}

const MOST: usize = 200_000;
static APPS: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);
type Answer = (String, Vec<Hit>);

/// Answers questions while still reading folders. Ends, and frees its list, when the window closes.
fn worker(ask: Receiver<String>, out: Sender<Answer>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
    let mut list = APPS.lock().unwrap().clone();
    let known = !list.is_empty();
    if !known { list = installed(); }
    let cloud = std::env::var("OneDrive").unwrap_or_default();
    let (mut files, mut todo, mut q, mut sent) = (vec![], places(), String::new(), Instant::now());
    // With a list from last time, look for newly installed apps only after the folders.
    let mut stale = known;
    if !known { *APPS.lock().unwrap() = list.clone(); }
    loop {
        let busy = !todo.is_empty() && files.len() < MOST;
        let mut new = false;
        let got = if busy || stale { ask.try_recv() } else { ask.recv().map_err(|_| TryRecvError::Disconnected) };
        match got { Ok(t) => { q = t; new = true; while let Ok(t) = ask.try_recv() { q = t; } } Err(TryRecvError::Disconnected) => return, _ => {} }
        if busy { for _ in 0..24 { if let Some(d) = todo.pop_front() { read(&d, &cloud, &mut files, &mut todo); } } }
        else if stale { stale = false; list = installed(); *APPS.lock().unwrap() = list.clone(); new = true; }
        let last = busy && todo.is_empty();
        if new || last || busy && sent.elapsed() > Duration::from_millis(250) {
            sent = Instant::now();
            if !q.is_empty() { if out.send((q.clone(), rank(&list, &files, &q))).is_err() { return; } crate::wake(); }
        }
    }
}

/// The text being typed.
#[derive(Default)]
pub struct Field { pub text: Vec<char>, pub at: usize, /// Everything is selected.
    pub all: bool, half: u16 }
impl Field {
    pub fn string(&self) -> String { self.text.iter().collect() }
    fn clear(&mut self) -> bool { let a = std::mem::take(&mut self.all); if a { self.text.clear(); self.at = 0; } a }
    pub fn insert(&mut self, s: &str) { self.clear(); for c in s.chars().filter(|c| !c.is_control()) { if self.text.len() < 200 { self.text.insert(self.at, c); self.at += 1; } } }
    /// One UTF-16 unit as Windows sends them; emoji come in two.
    pub fn unit(&mut self, u: u16) {
        if (0xD800..0xDC00).contains(&u) { self.half = u; return; }
        let pair = [self.half, u];
        self.insert(&String::from_utf16_lossy(if (0xDC00..0xE000).contains(&u) { &pair } else { &pair[1..] }));
    }
    fn word(&self) -> usize { let mut i = self.at; while i > 0 && self.text[i - 1] == ' ' { i -= 1; } while i > 0 && self.text[i - 1] != ' ' { i -= 1; } i }
    pub fn back(&mut self, word: bool) { if self.clear() || self.at == 0 { return; } let to = if word { self.word() } else { self.at - 1 }; self.text.drain(to..self.at); self.at = to; }
    pub fn delete(&mut self) { if !self.clear() && self.at < self.text.len() { self.text.remove(self.at); } }
    pub fn go(&mut self, to: isize) { self.all = false; self.at = to.clamp(0, self.text.len() as isize) as usize; }
}

pub struct Find {
    pub surface: Surface, k: f32, pub field: Field, pub rows: Vec<Hit>, pub sel: usize, /// What the rows answer.
    answered: String, /// Enter was pressed before the answer came.
    eager: bool, /// Where the pointer was last seen on the screen.
    mouse: Option<(i32, i32)>, pub before: isize, ask: Sender<String>, got: Receiver<Answer>,
    icons: HashMap<String, Option<ID2D1Bitmap1>>, pics: (Sender<(String, String, Option<Img>)>, Receiver<(String, String, Option<Img>)>), paths: Sender<(String, String)>,
    big: IDWriteTextFormat, mid: IDWriteTextFormat, small: IDWriteTextFormat, sym: IDWriteTextFormat,
}

/// Files of one type share an icon, except those that carry their own.
fn icon_key(h: &Hit) -> String {
    match h.sort {
        Sort::App => h.key.clone(), Sort::Folder => "folder".into(), Sort::Site | Sort::Web => String::new(),
        Sort::File => { let e = h.key.rsplit('\\').next().and_then(|n| n.rsplit_once('.')).map_or(String::new(), |n| n.1.to_lowercase()); if matches!(e.as_str(), "exe" | "lnk" | "url" | "ico") { h.key.clone() } else { format!(".{e}") } }
    }
}

impl Find {
    pub fn new(g: &Gfx, surface: Surface, k: f32, before: isize) -> Result<Find> {
        let left = |s: f32, b: bool| { let f = g.font(w!("Segoe UI Variable Text"), s * k, b)?; unsafe { f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?; } Result::Ok(f) };
        let ((ask, asked), (out, got), pics, (paths, want)) = (channel(), channel(), channel(), channel::<(String, String)>());
        std::thread::spawn(move || worker(asked, out));
        let (pic, side) = (pics.0.clone(), (30.0 * k) as i32);
        std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
            while let Ok((key, path)) = want.recv() { if pic.send((key, String::new(), apps::file_icon(&path, side))).is_err() { return; } crate::wake(); }
        });
        Ok(Find { surface, k, field: Field::default(), rows: vec![], sel: 0, answered: String::new(), eager: false, mouse: None, before, ask, got, icons: HashMap::new(), pics, paths,
            big: left(21.0, false)?, mid: left(14.5, false)?, small: left(12.0, false)?, sym: g.font(w!("Segoe Fluent Icons"), 20.0 * k, false)? })
    }

    /// The text changed: ask again.
    pub fn changed(&mut self) {
        self.eager = false;
        let q = self.field.string();
        if q.trim().is_empty() { self.rows.clear(); self.sel = 0; self.answered = q.clone(); }
        let _ = self.ask.send(q);
    }
    pub fn step(&mut self, by: isize) { let n = self.rows.len() as isize; if n > 0 { self.sel = (self.sel as isize + by).rem_euclid(n) as usize; } }
    /// Enter: what to open, unless the answer to the last key is still on its way.
    pub fn enter(&mut self) -> Option<Hit> {
        if self.answered != self.field.string() { self.eager = true; return None; }
        self.rows.get(self.sel).cloned()
    }

    /// Take in answers and icons. Returns whether to redraw, and what a waiting Enter opens.
    pub fn gather(&mut self, g: &Gfx) -> (bool, Option<Hit>) {
        let mut news = false;
        while let Ok((q, rows)) = self.got.try_recv() {
            if q != self.field.string() || q.trim().is_empty() { continue; }
            // More of the same question: keep the chosen row chosen.
            let keep = (self.answered == q && self.sel > 0).then(|| self.rows.get(self.sel).cloned()).flatten();
            self.sel = keep.and_then(|k| rows.iter().position(|r| r.key == k.key)).unwrap_or(0);
            news |= self.rows != rows || self.answered != q;
            (self.rows, self.answered) = (rows, q);
            for h in &self.rows {
                let key = icon_key(h);
                if key.is_empty() || self.icons.contains_key(&key) { continue; }
                self.icons.insert(key.clone(), None);
                if h.sort == Sort::App { apps::look_up(&key, (30.0 * self.k) as i32, self.pics.0.clone()); } else { let _ = self.paths.send((key, h.key.clone())); }
            }
        }
        while let Ok((key, _, img)) = self.pics.1.try_recv() { self.icons.insert(key, img.and_then(|i| g.bitmap(&i).ok())); news = true; }
        let open = if self.eager && self.answered == self.field.string() { self.eager = false; self.rows.get(self.sel).cloned() } else { None };
        (news, open)
    }

    /// Windows also reports a move when rows appear under a pointer that rests; only a real one chooses.
    pub fn moved(&mut self, to: (i32, i32)) -> bool { self.mouse.replace(to).is_some_and(|m| m != to) }

    /// Height in use, in window pixels.
    pub fn tall(&self) -> i32 { ((BOX + if self.rows.is_empty() { 0.0 } else { EDGE * 2.0 + ROW * self.rows.len() as f32 }) * self.k) as i32 }
    pub fn at(&self, y: f32) -> Option<usize> { let y = y / self.k - BOX - EDGE; (y >= 0.0).then(|| (y / ROW) as usize).filter(|n| *n < self.rows.len()) }

    pub fn draw(&self, g: &Gfx) {
        let k = self.k;
        let r = |l: f32, t: f32, rr: f32, b: f32| rect(l * k, t * k, rr * k, b * k);
        let (white, grey) = (color(1.0, 1.0, 1.0, 1.0), color(0.72, 0.73, 0.78, 1.0));
        let _ = g.draw(&self.surface, false, |g| {
            g.round_rect(rect(0.0, 0.0, W * k, self.tall() as f32), 16.0 * k, color(0.11, 0.11, 0.125, 1.0), Some(color(1.0, 1.0, 1.0, 0.18)));
            g.text("\u{E721}", &self.sym, r(14.0, 0.0, 58.0, BOX), grey);
            let (l, room) = (62.0, (W - 62.0 - 24.0) * k);
            let t = &self.field.text;
            if t.is_empty() { g.text("Search apps, files and the web", &self.big, r(l, 0.0, W, BOX), color(0.56, 0.57, 0.62, 1.0)); }
            // Long text scrolls so that the caret stays in view.
            let wide = |a: usize, b: usize| g.text_width(&t[a..b].iter().collect::<String>(), &self.big);
            let mut from = 0;
            while wide(from, self.field.at) > room { from += 1; }
            let mut to = t.len();
            while to > self.field.at && wide(from, to) > room { to -= 1; }
            let x = l * k + wide(from, self.field.at);
            if self.field.all && !t.is_empty() { g.round_rect(rect(l * k - 2.0, 16.0 * k, l * k + wide(from, to) + 2.0, 46.0 * k), 3.0 * k, color(0.04, 0.45, 0.95, 0.75), None); }
            g.text(&t[from..to].iter().collect::<String>(), &self.big, r(l, 0.0, W, BOX), white);
            if !self.field.all { g.round_rect(rect(x, 19.0 * k, x + 1.6 * k, 43.0 * k), 0.0, white, None); }
            if !self.rows.is_empty() { g.round_rect(r(1.0, BOX, W - 1.0, BOX + 1.0), 0.0, color(1.0, 1.0, 1.0, 0.10), None); }
            for (n, h) in self.rows.iter().enumerate() {
                let y = BOX + EDGE + ROW * n as f32;
                let on = n == self.sel;
                if on { g.round_rect(r(EDGE, y, W - EDGE, y + ROW), 9.0 * k, color(0.04, 0.42, 0.88, 1.0), None); }
                let pic = r(20.0, y + 10.0, 50.0, y + 40.0);
                match (h.sort, self.icons.get(&icon_key(h))) {
                    (Sort::Web, _) => g.text("\u{E721}", &self.sym, pic, white),
                    (Sort::Site, _) => g.text("\u{E774}", &self.sym, pic, white),
                    (_, Some(Some(b))) => g.image(b, pic, 1.0),
                    _ => {}
                }
                let room = (W - 62.0 - 24.0) * k;
                g.text(&shorten(&h.title, room, false, |s| g.text_width(s, &self.mid)), &self.mid, r(62.0, y + 4.0, W, y + 28.0), white);
                g.text(&shorten(&h.sub, room, true, |s| g.text_width(s, &self.small)), &self.small, r(62.0, y + 25.0, W, y + 45.0), if on { color(1.0, 1.0, 1.0, 0.86) } else { grey });
            }
        });
    }
}

/// Cut text to fit; a folder keeps its end, which says more than its beginning.
fn shorten(s: &str, room: f32, end: bool, wide: impl Fn(&str) -> f32) -> String {
    if wide(s) <= room { return s.into(); }
    let c: Vec<char> = s.chars().collect();
    let cut = |n: usize| if end { format!("…{}", c[c.len() - n..].iter().collect::<String>()) } else { format!("{}…", c[..n].iter().collect::<String>()) };
    let (mut lo, mut hi) = (0, c.len());
    while lo + 1 < hi { let m = (lo + hi) / 2; if wide(&cut(m)) <= room { lo = m } else { hi = m } }
    cut(lo)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn e(p: &str, dir: bool, depth: u8) -> Entry { Entry { path: p.into(), dir, depth } }
    fn apps() -> Vec<(String, String)> { ["Visual Studio Code", "Notepad", "Uninstall Notes", "Paint", "Brave"].iter().map(|n| (n.to_string(), format!("k:{n}"))).collect() }
    #[test] fn better_matches_come_first() {
        let s = |n| score(n, "note").unwrap_or(0.0);
        assert!(s("Note") > s("Notepad") && s("Notepad") > s("My notes") && s("My notes") > s("Keynote")); assert_eq!(score("Paint", "note"), None);
        assert!(score("Visual Studio Code", "vsc").is_some() && score("Visual Studio Code", "code visual").is_some());
        assert!(score("Straße Ünï", "ünï").is_some());
    }
    #[test] fn apps_lead_and_the_web_is_always_last() {
        let f = [e("D:\\a\\note.txt", false, 1), e("D:\\a\\b\\old note.txt", false, 6), e("D:\\notes", true, 0), e("D:\\note two.lnk", false, 0)];
        let v = rank(&apps(), &f, " Note ");
        assert_eq!(v[0].title, "Notepad"); assert_eq!(v.last().unwrap().sort, Sort::Web);
        let at = |t: &str| v.iter().position(|h| h.title == t).unwrap();
        assert!(at("note.txt") < at("old note.txt")); assert_eq!(v[at("note.txt")].sub, "D:\\a");
        assert_eq!(icon_key(&v[at("note two")]), "D:\\note two.lnk"); assert_eq!(icon_key(&v[at("note.txt")]), ".txt");
        assert!(rank(&apps(), &f, "  ").is_empty()); assert_eq!(rank(&apps(), &f, "zzz").len(), 1);
        let many: Vec<_> = (0..50).map(|i| e(&format!("D:\\note{i}"), true, 0)).collect();
        assert_eq!(rank(&apps(), &many, "note").len(), ROWS); assert_eq!(rank(&apps(), &many, "note.com").len(), 2);
    }
    #[test] fn addresses_open_and_words_are_searched() {
        assert_eq!(address("github.com/a?b").unwrap(), "https://github.com/a?b"); assert_eq!(address("http://x").unwrap(), "http://x");
        for no in ["readme.md", "hello", "a b.com", ".com", "main.rs"] { assert_eq!(address(no), None, "{no}"); }
        assert_eq!(web("a b&c=é"), "https://www.google.com/search?q=a+b%26c%3D%C3%A9");
    }
    #[test] fn typing_and_erasing() {
        let mut f = Field::default();
        f.insert("hello big world"); f.back(true); assert_eq!(f.string(), "hello big ");
        f.go(5); f.insert("!"); assert_eq!(f.string(), "hello! big "); f.back(false); f.delete(); assert_eq!(f.string(), "hellobig ");
        f.all = true; for u in "é😀".encode_utf16() { f.unit(u); } assert_eq!(f.string(), "é😀"); assert_eq!(f.at, 2);
        f.go(-5); f.back(false); f.go(99); f.delete(); assert_eq!(f.string(), "é😀"); f.all = true; f.back(false); assert!(f.text.is_empty() && f.at == 0);
    }
    #[test] fn long_text_is_cut_where_it_matters_least() {
        let w = |s: &str| s.chars().count() as f32;
        assert_eq!(shorten("abcdefgh", 5.0, false, w), "abcd…"); assert_eq!(shorten("abcdefgh", 5.0, true, w), "…efgh"); assert_eq!(shorten("abc", 5.0, true, w), "abc");
    }
    /// Looks at this computer: cargo test -- --ignored --nocapture here
    #[test] #[ignore] fn here() {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        let t = Instant::now();
        let a = installed();
        println!("{} apps, {:?}", a.len(), t.elapsed());
        let bad: Vec<_> = a.iter().filter(|a| unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(a.1.as_str()), None).is_err() }).collect();
        println!("cannot be opened: {}", bad.len());
        let (t, mut f, mut todo) = (Instant::now(), vec![], places());
        let cloud = std::env::var("OneDrive").unwrap_or_default();
        while let Some(d) = todo.pop_front() { if f.len() >= MOST { break; } read(&d, &cloud, &mut f, &mut todo); }
        println!("{} files and folders, {:?}", f.len(), t.elapsed());
        for q in ["e", "read", "taskbar"] { let t = Instant::now(); let n = rank(&a, &f, q).len(); println!("'{q}': {n} rows, {:?}", t.elapsed()); }
    }
}
