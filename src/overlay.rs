//! Full-screen effects: the ring of desktops or windows, and the pouring window.
use crate::{capture::{self, Img}, geom::{self, *}, gfx::*};
use std::collections::HashMap;
use std::time::Instant;
use windows::core::GUID;
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView as Srv;

pub enum Mode { Off, Ring(Ring), Pour(Pour) }

/// A window in the ring. `rect` is where it sits on the desktop: l,t,r,b.
pub struct Pane { pub win: isize, pub key: String, pub title: String, pub rect: [f32; 4], pub size: (f32, f32), pub tex: Option<Srv>, pub round: f32 }

/// Holds desktops (`ids`), or windows (`panes`, front to back) when that is not empty.
pub struct Ring {
    pub ids: Vec<GUID>, pub panes: Vec<Pane>, wall: Option<Srv>, /// Closed without choosing.
    pub dropped: bool, /// Window that had the keyboard before.
    pub before: isize, pub home: usize, pub rot: f32, pub target: f32, since: Instant,
    pub closing: Option<(Instant, f32, f32, usize)>, p: f32, /// `p` when it opened; not 0 if it was caught while closing.
    from: f32, /// Turned by a swipe: everything goes faster.
    pub quick: bool, /// Where the ring was when the fingers took hold of it.
    pub grab: Option<f32>, /// Let go: land here once the ring is open enough to be seen.
    then: Option<usize>, pub drag: Option<(f32, f32, f32)>,
}
pub struct Pour { pub win: isize, pub open: bool, tex: Srv, size: (f32, f32), rect: [f32; 4], icon: [f32; 3], since: Instant }

pub struct Overlay { pub mode: Mode, pub pics: HashMap<GUID, Srv>, pub glass: Option<Srv>, w: f32, h: f32, /// Hide once this moment passes; gives Windows time to draw what is underneath.
    pub hide_at: Option<Instant> }

const OPEN: f32 = 0.50; const CLOSE: f32 = 0.52; const POUR: f32 = 0.42;

impl Overlay {
    pub fn new(w: i32, h: i32) -> Overlay { Overlay { mode: Mode::Off, pics: HashMap::new(), glass: None, w: w as f32, h: h as f32, hide_at: None } }
    pub fn off(&self) -> bool { matches!(self.mode, Mode::Off) }

    pub fn store(&mut self, g: &Gfx, id: GUID, i: &Img, front: bool) {
        if let Ok(t) = g.texture(i) { self.pics.insert(id, t); }
        if front || self.glass.is_none() { self.glass = g.texture(&capture::blurred(i)).ok(); }
    }

    pub fn open_ring(&mut self, ids: Vec<GUID>, home: usize) {
        self.hide_at = None;
        self.mode = Mode::Ring(Ring { ids, panes: vec![], wall: None, dropped: false, before: 0, home, rot: home as f32, target: home as f32, since: Instant::now(), closing: None, p: 0.0, from: 0.0, quick: false, grab: None, then: None, drag: None });
    }
    /// Lift the windows off the desktop into a ring and turn to number `to`.
    pub fn open_windows(&mut self, panes: Vec<Pane>, wall: Option<Srv>, before: isize, home: usize, to: f32) {
        self.hide_at = None;
        self.mode = Mode::Ring(Ring { ids: vec![], panes, wall, dropped: false, before, home, rot: home as f32, target: to, since: Instant::now(), closing: None, p: 0.0, from: 0.0, quick: false, grab: None, then: None, drag: None });
    }
    pub fn pour(&mut self, g: &Gfx, win: isize, i: &Img, rect: [f32; 4], icon: [f32; 3], open: bool) -> bool {
        let Ok(tex) = g.texture(i) else { return false };
        self.hide_at = None;
        self.mode = Mode::Pour(Pour { win, open, tex, size: (i.w as f32, i.h as f32), rect, icon, since: Instant::now() });
        true
    }

    /// Which desktop is at this pixel?
    pub fn pick(&self, x: f32, y: f32) -> Option<usize> {
        let Mode::Ring(r) = &self.mode else { return None };
        let v = if r.panes.is_empty() { geom::ring(r.ids.len(), r.rot, r.p, self.w / self.h) } else { r.lay(self.w, self.h) };
        v.iter().rev().find(|q| geom::hit(q, x / self.w * 2.0 - 1.0, 1.0 - y / self.h * 2.0)).map(|q| q.index)
    }

    /// Advance and draw. Returns true on the frame an effect reaches its end.
    pub fn frame(&mut self, g: &Gfx, s: &Surface, dt: f32) -> bool {
        let (w, h) = (self.w, self.h);
        let quad = |c: [[f32; 4]; 4], flip: bool, look: [f32; 4], light: f32| -> Vec<Vertex> {
            let (a, b) = if flip { (1.0, 0.0) } else { (0.0, 1.0) };
            let v = [([a, 0.0], c[0]), ([b, 0.0], c[1]), ([b, 1.0], c[2]), ([a, 1.0], c[3])].map(|(uv, pos)| Vertex { pos, uv, look, light });
            vec![v[0], v[1], v[2], v[0], v[2], v[3]]
        };
        match &mut self.mode {
            Mode::Off => false,
            Mode::Ring(r) => {
                let mut done = false;
                match r.closing {
                    None => {
                        // Switching windows happens all day long, so it moves faster.
                        let quick = !r.panes.is_empty();
                        r.p = if quick { ease_out(r.since.elapsed().as_secs_f32() / 0.30) } else if r.quick { r.from + (1.0 - r.from) * ease_out(r.since.elapsed().as_secs_f32() / 0.42) } else { ease_in_out(r.since.elapsed().as_secs_f32() / OPEN) };
                        r.rot = approach(r.rot, r.target, if quick { 14.0 } else if r.grab.is_some() { 24.0 } else { 11.0 }, dt);
                        if let Some(to) = r.then.filter(|_| r.p > 0.7) { r.then = None; r.closing = Some((Instant::now(), r.p, r.rot, to)); }
                    }
                    Some((at, p0, r0, _)) => {
                        let t = at.elapsed().as_secs_f32() / if r.quick { 0.44 } else if r.panes.is_empty() { CLOSE } else { 0.28 };
                        r.rot = r0 + (r.target - r0) * ease_out(t * 1.35);
                        r.p = p0 * (1.0 - ease_in_out(t));
                        done = t >= 1.0;
                    }
                }
                let mut b: Vec<Batch> = vec![];
                let full = [[-1.0, 1.0, 0.0, 1.0], [1.0, 1.0, 0.0, 1.0], [1.0, -1.0, 0.0, 1.0], [-1.0, -1.0, 0.0, 1.0]];
                if !r.panes.is_empty() {
                    if let Some(t) = &r.wall { b.push((t.clone(), quad(full, false, [1.0, 0.0, 1.0, 1.0], 1.0))); }
                    let a = if r.wall.is_some() { smooth(r.p) } else { 1.0 };
                    if let Some(t) = &self.glass { b.push((t.clone(), quad(full, false, [a, 0.0, 1.0, 1.0], 0.62))); }
                    let front = r.front();
                    for q in r.lay(w, h) {
                        let n = &r.panes[q.index];
                        let Some(t) = &n.tex else { continue };
                        let light = if q.index == front { 1.0 } else { 1.0 - 0.34 * r.p };
                        b.push((t.clone(), quad(q.clip, false, [1.0, n.round + (n.size.0 * 0.014 + 8.0 - n.round) * r.p, n.size.0, n.size.1], light)));
                    }
                    let _ = g.draw_mesh(s, true, &b);
                    return done;
                }
                if let Some(t) = &self.glass { b.push((t.clone(), quad(full, false, [1.0, 0.0, 1.0, 1.0], 0.86))); }
                for q in geom::ring(r.ids.len(), r.rot, r.p, w / h) {
                    if let Some(t) = self.pics.get(&r.ids[q.index]) {
                        let light = if q.back { 1.0 - 0.22 * r.p } else { 1.0 };
                        b.push((t.clone(), quad(q.clip, q.back, [1.0 - 0.06 * r.p, 26.0 * r.p.min(1.0), w, h], light)));
                    }
                }
                let _ = g.draw_mesh(s, true, &b);
                done
            }
            Mode::Pour(q) => {
                let t = (q.since.elapsed().as_secs_f32() / POUR).min(1.0);
                let rows = geom::genie(q.rect, q.icon, if q.open { 1.0 - t } else { t }, 48);
                let look = [1.0, 8.0, q.size.0, q.size.1];
                let at = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0, 0.0, 1.0];
                let mut v = vec![];
                // Narrow strips keep the picture straight where the sides curve in.
                for y in rows.windows(2) { for c in 0..12 {
                    let (u0, u1) = (c as f32 / 12.0, (c + 1) as f32 / 12.0);
                    let p = |r: &Row, u: f32| Vertex { pos: at(r.1 + (r.2 - r.1) * u, r.0), uv: [u, r.3], look, light: 1.0 };
                    let (a, b, c, d) = (p(&y[0], u0), p(&y[0], u1), p(&y[1], u1), p(&y[1], u0));
                    v.extend([a, b, c, a, c, d]);
                } }
                let _ = g.draw_mesh(s, true, &[(q.tex.clone(), v)]);
                t >= 1.0
            }
        }
    }
}

impl Ring {
    pub fn len(&self) -> usize { self.ids.len().max(self.panes.len()) }
    pub fn ready(&self) -> bool { self.p > 0.35 && self.closing.is_none() }
    /// Choose number `to`. A minimised window flies to the place it will be restored to.
    pub fn land(&mut self, to: usize, work: windows::Win32::Foundation::RECT) {
        if self.closing.is_none() { if let Some(p) = self.panes.get_mut(to) { if let Some(r) = crate::sys::restored(p.win, work) { p.rect = r; } } }
        self.close(to);
    }
    pub fn drop_it(&mut self) { if self.closing.is_none() { self.dropped = true; } let h = self.home; self.close(h); }
    /// Where each window is drawn, far to near: between its place on the desktop and in the ring.
    fn lay(&self, w: f32, h: f32) -> Vec<geom::Panel> {
        let top = self.closing.map(|c| c.3);
        let mut v: Vec<_> = geom::window_ring(self.panes.len(), self.rot, w / h).into_iter().map(|q| {
            let n = &self.panes[q.index];
            geom::Panel { clip: geom::between(n.rect, geom::fit(&q, n.size, (w, h)), self.p, w, h), ..q }
        }).collect();
        // Near the desktop, windows overlap the way they do there.
        if self.p < 0.5 { v.sort_by_key(|q| std::cmp::Reverse(q.index)); }
        if let Some(t) = top { v.sort_by_key(|q| q.index == t); }
        v
    }
    pub fn turn(&mut self, by: f32) { if self.closing.is_none() { self.target = (self.target + by).round(); } }
    /// Fingers take hold of the ring, also while it is still landing from the swipe before.
    pub fn take(&mut self) {
        if let Some((.., to)) = self.closing.take() { (self.home, self.from, self.since) = (to, self.p, Instant::now()); }
        self.then = None;
        self.quick = true;
        self.target = self.target.round();
        self.grab = Some(self.target);
    }
    /// The fingers let go `by` desktops further on.
    pub fn fling(&mut self, by: f32) {
        let Some(start) = self.grab.take() else { return };
        self.target = start + by;
        self.then = Some(self.front());
    }
    pub fn front(&self) -> usize { (self.target.round() as i64).rem_euclid(self.len() as i64) as usize }
    pub fn close(&mut self, to: usize) {
        if self.closing.is_some() { return; }
        self.drag = None;
        self.target = nearest_turn(self.rot, to, self.len());
        self.closing = Some((Instant::now(), self.p, self.rot, to));
    }
}
