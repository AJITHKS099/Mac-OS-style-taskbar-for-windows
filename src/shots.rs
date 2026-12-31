//! Background thread that keeps a picture of every virtual desktop.
use crate::{apps, capture::{self, Img}, desktops};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::GUID;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Shots { ask: Sender<Vec<GUID>>, pub got: Receiver<(GUID, Img)> }

impl Shots {
    pub fn start(w: i32, h: i32, scale: f32) -> Shots {
        let (ask, jobs) = channel::<Vec<GUID>>();
        let (out, got) = channel();
        std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let Ok(mem) = desktops::Membership::new() else { return };
            let mut walls: HashMap<String, Img> = HashMap::new();
            let mut last: HashMap<isize, Img> = HashMap::new();
            while let Ok(ids) = jobs.recv() {
                for id in ids {
                    let t0 = std::time::Instant::now();
                    let path = desktops::wallpaper(&id).unwrap_or_default();
                    let mut pic = walls.entry(path.clone()).or_insert_with(|| capture::cover(&path, w, h).unwrap_or_else(|_| Img::solid(w, h, [60, 40, 30, 255]))).clone();
                    let mut open: Vec<_> = apps::top_level().into_iter().filter(|x| apps::is_app_window(*x, &mem) && unsafe { !IsIconic(*x).as_bool() } && mem.of(*x).is_none_or(|g| g == id)).collect();
                    // Nothing behind a maximised window can be seen, so do not photograph it.
                    if let Some(n) = open.iter().position(|x| unsafe { IsZoomed(*x).as_bool() }) { open.truncate(n + 1); }
                    for x in open.into_iter().rev() {
                        let k = x.0 as isize;
                        if let Some(i) = capture::window(x) { last.insert(k, i); }
                        let r = capture::frame_rect(x);
                        let rad = if unsafe { IsZoomed(x).as_bool() } { 0 } else { (8.0 * scale) as i32 };
                        if let Some(i) = last.get(&k) { capture::paste(&mut pic, i, r.left, r.top, rad); }
                    }
                    if out.send((id, pic)).is_err() { return; }
                    crate::wake();
                    if cfg!(feature = "trace") { println!("shot {:.2}", t0.elapsed().as_secs_f64() * 1e3); }
                }
                last.retain(|k, _| unsafe { IsWindow(Some(apps::hwnd(*k))).as_bool() });
            }
        });
        Shots { ask, got }
    }
    pub fn request(&self, ids: Vec<GUID>) { let _ = self.ask.send(ids); }
}
