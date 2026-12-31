//! Full-screen effects: the ring of desktops and the pouring window.
use crate::{capture::{self, Img}, geom::{self, *}, gfx::*};
use std::collections::HashMap;
use std::time::Instant;
use windows::core::GUID;
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView as Srv;

pub enum Mode { Off, Ring(Ring), Pour(Pour) }

pub struct Ring {
    pub ids: Vec<GUID>, pub home: usize, pub rot: f32, pub target: f32, since: Instant,
    pub closing: Option<(Instant, f32, f32, usize)>, p: f32, pub drag: Option<(f32, f32, f32)>,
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
        self.mode = Mode::Ring(Ring { ids, home, rot: home as f32, target: home as f32, since: Instant::now(), closing: None, p: 0.0, drag: None });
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
        geom::ring(r.ids.len(), r.rot, r.p, self.w / self.h).iter().rev().find(|q| geom::hit(q, x / self.w * 2.0 - 1.0, 1.0 - y / self.h * 2.0)).map(|q| q.index)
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
                        r.p = ease_in_out(r.since.elapsed().as_secs_f32() / OPEN);
                        r.rot = approach(r.rot, r.target, 11.0, dt);
                    }
                    Some((at, p0, r0, _)) => {
                        let t = at.elapsed().as_secs_f32() / CLOSE;
                        r.rot = r0 + (r.target - r0) * ease_out(t * 1.35);
                        r.p = p0 * (1.0 - ease_in_out(t));
                        done = t >= 1.0;
                    }
                }
                let mut b: Vec<Batch> = vec![];
                let full = [[-1.0, 1.0, 0.0, 1.0], [1.0, 1.0, 0.0, 1.0], [1.0, -1.0, 0.0, 1.0], [-1.0, -1.0, 0.0, 1.0]];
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
    pub fn turn(&mut self, by: f32) { if self.closing.is_none() { self.target = (self.target + by).round(); } }
    pub fn front(&self) -> usize { (self.target.round() as i64).rem_euclid(self.ids.len() as i64) as usize }
    pub fn close(&mut self, to: usize) {
        if self.closing.is_some() { return; }
        self.drag = None;
        self.target = nearest_turn(self.rot, to, self.ids.len());
        self.closing = Some((Instant::now(), self.p, self.rot, to));
    }
}
