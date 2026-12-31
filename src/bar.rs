//! The top bar: logo, app name and menus on the left, tray, status and clock on the right.
//! The middle stays free for a notch.
use crate::{capture::Img, gfx::*, menus, sys::{self, Link, Status}, tray::Tray};
use std::collections::HashMap;
use windows::core::w;
use windows::Win32::Graphics::Direct2D::{Common::D2D1_COLOR_F, ID2D1Bitmap1};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::System::SystemInformation::GetLocalTime;

const HEIGHT: f32 = 34.0;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Spot { Title(usize), Clock, Status, Volume, Tray(isize, u32) }

pub struct Bar {
    pub w: f32, pub h: f32, pub scale: f32, pub spots: Vec<(f32, f32, Spot)>, pub hover: Option<Spot>,
    /// What the notch covers when closed or not yet open; bar items stay out of it.
    pub gap: (f32, f32),
    /// Light wallpaper behind the bar: dark writing on a light strip, as on a Mac.
    pub light: bool,
    pub app: String,
    text: IDWriteTextFormat, bold: IDWriteTextFormat, sym: IDWriteTextFormat, bolt: IDWriteTextFormat, pics: HashMap<(isize, u32), (u32, bool, ID2D1Bitmap1)>,
}

/// Bar height in 96-dpi units. Next to Dynamic Notch it follows the notch's own size settings, plus
/// a sliver, so the closed notch sits inside the bar instead of hanging out of it.
pub fn height() -> f32 {
    let file = std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(".dynamic-island").join("config.json");
    std::fs::read_to_string(file).ok().and_then(|s| beside_notch(&s)).unwrap_or(HEIGHT)
}
fn beside_notch(json: &str) -> Option<f32> {
    let o = windows::Data::Json::JsonObject::Parse(&json.into()).ok()?;
    let size = o.GetNamedNumber(windows::core::h!("size")).ok()?;
    let tall = o.GetNamedObject(windows::core::h!("look")).and_then(|l| l.GetNamedNumber(windows::core::h!("tall"))).unwrap_or(1.0);
    let zoom = *[0.54, 0.62, 0.72, 0.47, 0.84].get(size as usize)?;
    Some(((66.0 * zoom * tall) as f32 + 1.5).clamp(30.0, 50.0))
}

pub fn clock() -> String {
    let t = unsafe { GetLocalTime() };
    let d = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][(t.wDayOfWeek as usize).min(6)];
    let m = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(t.wMonth as usize).clamp(1, 12) - 1];
    format!("{d} {} {m}  {}:{:02} {}", t.wDay, (t.wHour + 11) % 12 + 1, t.wMinute, if t.wHour < 12 { "AM" } else { "PM" })
}

fn glyph(c: u32) -> String { char::from_u32(c).unwrap_or(' ').to_string() }

/// Single-colour tray icons that would vanish into the bar are redrawn in the bar's own ink, the way
/// macOS treats its menu bar icons. Coloured icons are left alone.
fn inked(i: &Img, light: bool) -> Option<Img> {
    let (mut seen, mut lost) = (0, 0);
    for p in i.px.chunks_exact(4).filter(|p| p[3] > 60) {
        let v = [0, 1, 2].map(|k| (p[k] as u32 * 255 / p[3] as u32).min(255));
        let (lo, hi) = (*v.iter().min().unwrap(), *v.iter().max().unwrap());
        seen += 1;
        if hi - lo < 28 && if light { lo > 170 } else { hi < 85 } { lost += 1; }
    }
    if seen == 0 || lost * 100 < seen * 92 { return None; }
    let ink = if light { 0.12 } else { 0.96 };
    let px = i.px.chunks_exact(4).flat_map(|p| { let c = (p[3] as f32 * ink) as u8; [c, c, c, p[3]] }).collect();
    Some(Img { w: i.w, h: i.h, px })
}

impl Bar {
    pub fn new(g: &Gfx, w: f32, h: f32, scale: f32) -> windows::core::Result<Bar> {
        let f = |n, s: f32, b| g.font(n, s * scale, b);
        let ui = w!("Segoe UI Variable Text");
        Ok(Bar { w, h, scale, spots: vec![], hover: None, gap: (w / 2.0, w / 2.0), light: false, app: String::new(),
            text: f(ui, 13.5, false)?, bold: f(ui, 13.5, true)?, sym: f(w!("Segoe Fluent Icons"), 15.0, false)?, bolt: f(w!("Segoe Fluent Icons"), 9.0, false)?, pics: HashMap::new() })
    }
    pub fn at(&self, x: f32) -> Option<Spot> { self.spots.iter().find(|s| x >= s.0 && x < s.1).map(|s| s.2) }
    pub fn left(&self, s: Spot) -> f32 { self.spots.iter().find(|i| i.2 == s).map_or(0.0, |i| i.0) }

    pub fn draw(&mut self, g: &Gfx, s: &Status, tray: &Tray, stats: bool) {
        let (k, h, y) = (self.scale, self.h, self.h / 2.0);
        let (tint, ink, pill) = if self.light { (color(1.0, 1.0, 1.0, 0.46), color(0.0, 0.0, 0.0, 0.88), color(0.0, 0.0, 0.0, 0.10)) } else { (color(0.05, 0.05, 0.06, 0.22), color(1.0, 1.0, 1.0, 0.96), color(1.0, 1.0, 1.0, 0.18)) };
        g.round_rect(rect(0.0, 0.0, self.w, h), 0.0, tint, None);
        let mut spots = vec![];

        // Left: whole titles only, as many as fit before the notch.
        let mut x = 10.0 * k;
        let mut titles = vec![];
        for n in 0..menus::TITLES {
            let t = match n { 0 => "", 1 => self.app.as_str(), _ => menus::NAMES[n - 2] };
            let f = if n == 1 { &self.bold } else { &self.text };
            let wide = if n == 0 { 36.0 * k } else { g.text_width(t, f) + 20.0 * k };
            if x + wide > self.gap.0 { break; }
            titles.push((x, x + wide, n, t.to_string()));
            spots.push((x, x + wide, Spot::Title(n)));
            x += wide;
        }

        // Right, from the edge inwards.
        let mut r = self.w - 8.0 * k;
        let mut take = |w: f32, sp: Spot, spots: &mut Vec<_>| { let at = (r - w, r); spots.push((at.0, at.1, sp)); r = at.0; at };
        let c = clock();
        let time = take(g.text_width(&c, &self.text) + 18.0 * k, Spot::Clock, &mut spots);
        let ctl = take(34.0 * k, Spot::Status, &mut spots);
        let bat = s.battery.map(|b| { let t = format!("{}%", b.0); let w = g.text_width(&t, &self.text); (b, w, t, take(w + 48.0 * k, Spot::Status, &mut spots)) });
        let vol = take(32.0 * k, Spot::Volume, &mut spots);
        let net = take(32.0 * k, Spot::Status, &mut spots);
        self.pics.retain(|k, _| tray.icons.iter().any(|i| (i.hwnd, i.uid) == *k));
        let mut pics = vec![];
        for i in tray.icons.iter().rev().filter(|i| !i.hidden) {
            let Some(img) = &i.img else { continue };
            let id = (i.hwnd, i.uid);
            if self.pics.get(&id).is_none_or(|p| (p.0, p.1) != (i.serial, self.light)) {
                let own = inked(img, self.light);
                if let Ok(b) = g.bitmap(own.as_ref().unwrap_or(img)) { self.pics.insert(id, (i.serial, self.light, b)); }
            }
            if r - 30.0 * k < self.gap.1 { break; }
            pics.push((r - 30.0 * k, id));
            spots.push((r - 30.0 * k, r, Spot::Tray(i.hwnd, i.uid)));
            r -= 30.0 * k;
        }

        for (a, b, sp) in &spots { if Some(*sp) == self.hover { g.round_rect(rect(*a, y - 13.0 * k, *b, y + 13.0 * k), 7.0 * k, pill, None); } }
        for (a, b, n, t) in &titles {
            if *n == 0 { logo(g, (a + b) / 2.0, y, k, ink); } else { g.text(t, if *n == 1 { &self.bold } else { &self.text }, rect(*a, 0.0, *b, h), ink); }
        }
        if stats {
            for t in [sys::speed(s.net), format!("CPU {}%", s.cpu)] {
                let w = g.text_width(&t, &self.text) + 18.0 * k;
                if r - w < self.gap.1 { break; }
                g.text(&t, &self.text, rect(r - w, 0.0, r, h), ink);
                r -= w;
            }
        }
        for (x, id) in pics { if let Some((_, _, b)) = self.pics.get(&id) { let e = 17.0 * k; let l = (x + (30.0 * k - e) / 2.0).round(); let t = ((h - e) / 2.0).round(); g.image(b, rect(l, t, l + e, t + e), 1.0); } }
        let v = if s.muted || s.volume == 0 { 0xE74F } else if s.volume < 34 { 0xE993 } else if s.volume < 67 { 0xE994 } else { 0xE995 };
        let n = match s.link { Link::Wifi => 0xE701, Link::Wired => 0xE839, Link::None => 0xF384 };
        for (at, sym) in [(vol, v), (net, n)] { g.text(&glyph(sym), &self.sym, rect(at.0, 0.0, at.1, h), ink); }
        if let Some(((p, plugged), w, t, at)) = bat {
            let l = at.0 + 8.0 * k;
            g.text(&t, &self.text, rect(l, 0.0, l + w, h), ink);
            self.battery(g, l + w + 5.0 * k, y, p, plugged, ink);
        }
        controls(g, (ctl.0 + ctl.1) / 2.0, y, k, ink);
        g.text(&c, &self.text, rect(time.0, 0.0, time.1, h), ink);
        self.spots = spots;
    }

    fn battery(&self, g: &Gfx, l: f32, y: f32, p: u32, plugged: bool, ink: D2D1_COLOR_F) {
        let k = self.scale;
        let (w, h) = (25.0 * k, 12.5 * k);
        let none = color(0.0, 0.0, 0.0, 0.0);
        g.round_rect(rect(l, y - h / 2.0, l + w, y + h / 2.0), 3.8 * k, none, Some(D2D1_COLOR_F { a: ink.a * 0.5, ..ink }));
        g.round_rect(rect(l + w + 1.0 * k, y - 2.2 * k, l + w + 2.6 * k, y + 2.2 * k), 0.8 * k, D2D1_COLOR_F { a: ink.a * 0.5, ..ink }, None);
        let c = if plugged { color(0.20, 0.78, 0.35, 1.0) } else if p <= 20 { color(1.0, 0.23, 0.19, 1.0) } else { ink };
        let i = 2.0 * k;
        g.round_rect(rect(l + i, y - h / 2.0 + i, l + i + ((w - 2.0 * i) * p.min(100) as f32 / 100.0).max(2.0 * k), y + h / 2.0 - i), 2.2 * k, c, None);
        if plugged { g.text(&glyph(0xE945), &self.bolt, rect(l, y - h / 2.0, l + w, y + h / 2.0), color(1.0, 1.0, 1.0, 1.0)); }
    }
}

fn logo(g: &Gfx, x: f32, y: f32, k: f32, c: D2D1_COLOR_F) {
    let (s, e) = (7.2 * k, 0.8 * k);
    for (a, b) in [(-s - e, -s - e), (e, -s - e), (-s - e, e), (e, e)] { g.round_rect(rect(x + a, y + b, x + a + s, y + b + s), 1.0 * k, c, None); }
}
/// Two switches, one on and one off.
fn controls(g: &Gfx, x: f32, y: f32, k: f32, c: D2D1_COLOR_F) {
    let (w, h, m) = (8.5 * k, 6.6 * k, 0.9 * k);
    let none = color(0.0, 0.0, 0.0, 0.0);
    for (t, on) in [(y - m - h, true), (y + m, false)] {
        g.round_rect(rect(x - w, t, x + w, t + h), h / 2.0, if on { none } else { c }, Some(c));
        let d = if on { x - w + h / 2.0 } else { x + w - h / 2.0 };
        g.dot(d, t + h / 2.0, if on { h / 2.0 - 0.6 * k } else { h / 2.0 - 1.4 * k }, if on { c } else if c.r > 0.5 { color(0.2, 0.2, 0.2, 0.9) } else { color(1.0, 1.0, 1.0, 0.9) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn bar_follows_the_notch() {
        let at = |s: &str| beside_notch(s);
        assert!((at(r#"{"size":1,"look":{"tall":1.0}}"#).unwrap() - 42.42).abs() < 0.01);
        assert!(at(r#"{"size":3,"look":{"tall":0.8}}"#).unwrap() == 30.0 && at(r#"{"size":4,"look":{"tall":2}}"#).unwrap() == 50.0);
        assert!(at(r#"{"size":1}"#).is_some());
        for bad in ["", "[]", "{}", r#"{"size":9}"#, r#"{"size":"big"}"#] { assert_eq!(at(bad), None, "{bad}"); }
    }
    #[test] fn only_icons_that_would_vanish_are_recoloured() {
        let of = |c: [u8; 4]| Img::solid(4, 4, c);
        assert!(inked(&of([255, 255, 255, 255]), true).is_some_and(|i| i.px[0] < 60 && i.px[3] == 255));
        assert!(inked(&of([255, 255, 255, 255]), false).is_none());
        assert!(inked(&of([20, 20, 20, 255]), false).is_some_and(|i| i.px[0] > 200));
        assert!(inked(&of([20, 60, 230, 255]), true).is_none() && inked(&of([0; 4]), true).is_none());
    }
}
