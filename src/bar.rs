//! The top bar: load and network on the left, clock in the middle, tray and status on the right.
use crate::{gfx::*, sys::{self, Link, Status}, tray::Tray};
use std::collections::HashMap;
use windows::core::w;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::System::SystemInformation::GetLocalTime;

pub const HEIGHT: f32 = 28.0;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Spot { Clock, Status, Volume, Tray(isize, u32) }

pub struct Bar { pub w: f32, pub scale: f32, pub spots: Vec<(f32, f32, Spot)>, pub hover: Option<Spot>, /// Clock moves to the right end when something covers the middle.
    pub aside: bool, text: IDWriteTextFormat, sym: IDWriteTextFormat, pics: HashMap<(isize, u32), (u32, ID2D1Bitmap1)> }

pub fn clock() -> String {
    let t = unsafe { GetLocalTime() };
    let m = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(t.wMonth as usize).clamp(1, 12) - 1];
    format!("{m} {}  {}:{:02} {}", t.wDay, (t.wHour + 11) % 12 + 1, t.wMinute, if t.wHour < 12 { "AM" } else { "PM" })
}

fn glyph(c: u32) -> String { char::from_u32(c).unwrap_or(' ').to_string() }
pub fn battery_glyph(p: u32, charging: bool) -> String {
    let n = (p + 5) / 10;
    glyph(match (charging, n) { (false, 10..) => 0xE83F, (false, n) => 0xE850 + n, (true, 10..) => 0xEA93, (true, 9) => 0xE83E, (true, n) => 0xE85A + n })
}

impl Bar {
    pub fn new(g: &Gfx, w: f32, scale: f32) -> windows::core::Result<Bar> {
        Ok(Bar { w, scale, spots: vec![], hover: None, aside: false, text: g.font(w!("Segoe UI Variable Text"), 12.5 * scale, true)?, sym: g.font(w!("Segoe Fluent Icons"), 14.0 * scale, false)?, pics: HashMap::new() })
    }
    pub fn at(&self, x: f32) -> Option<Spot> { self.spots.iter().find(|s| x >= s.0 && x < s.1).map(|s| s.2) }

    pub fn draw(&mut self, g: &Gfx, s: &Status, tray: &Tray) {
        let (k, h, white) = (self.scale, HEIGHT * self.scale, color(1.0, 1.0, 1.0, 0.96));
        g.round_rect(rect(0.0, 0.0, self.w, h), 0.0, color(0.06, 0.05, 0.09, 0.42), None);
        let mut spots = vec![];
        let mut x = 12.0 * k;
        for (sym, t) in [(0xE950, format!("{}%", s.cpu)), (0xE753, sys::speed(s.net))] {
            g.text(&glyph(sym), &self.sym, rect(x, 0.0, x + 18.0 * k, h), white);
            let w = g.text_width(&t, &self.text);
            g.text(&t, &self.text, rect(x + 22.0 * k, 0.0, x + 22.0 * k + w, h), white);
            x += 22.0 * k + w + 16.0 * k;
        }
        let c = clock();
        let half = g.text_width(&c, &self.text) / 2.0 + 12.0 * k;
        let mid = if self.aside { self.w - 4.0 * k - half } else { self.w / 2.0 };
        spots.push((mid - half, mid + half, Spot::Clock));

        let mut r = if self.aside { mid - half } else { self.w - 8.0 * k };
        let mut right = vec![];
        if let Some((p, ch)) = s.battery {
            let t = format!("{p}%");
            let w = g.text_width(&t, &self.text) + 34.0 * k;
            right.push((r - w, r, Spot::Status, battery_glyph(p, ch), Some(t)));
            r -= w;
        }
        let vol = if s.muted || s.volume == 0 { 0xE74F } else if s.volume < 34 { 0xE993 } else if s.volume < 67 { 0xE994 } else { 0xE995 };
        let net = match s.link { Link::Wifi => 0xE701, Link::Wired => 0xE839, Link::None => 0xF384 };
        for (spot, sym) in [(Spot::Volume, vol), (Spot::Status, net)] { right.push((r - 28.0 * k, r, spot, glyph(sym), None)); r -= 28.0 * k; }
        self.pics.retain(|k, _| tray.icons.iter().any(|i| (i.hwnd, i.uid) == *k));
        let mut pics = vec![];
        for i in tray.icons.iter().rev().filter(|i| !i.hidden) {
            let Some(img) = &i.img else { continue };
            let id = (i.hwnd, i.uid);
            if self.pics.get(&id).is_none_or(|p| p.0 != i.serial) { if let Ok(b) = g.bitmap(img) { self.pics.insert(id, (i.serial, b)); } }
            if r < self.w / 2.0 + 180.0 * k { break; }
            pics.push((r - 26.0 * k, id));
            spots.push((r - 26.0 * k, r, Spot::Tray(i.hwnd, i.uid)));
            r -= 26.0 * k;
        }
        spots.extend(right.iter().map(|i| (i.0, i.1, i.2)));
        for (a, b, sp) in &spots { if Some(*sp) == self.hover { g.round_rect(rect(*a, 3.0 * k, *b, h - 3.0 * k), 6.0 * k, color(1.0, 1.0, 1.0, 0.16), None); } }
        g.text(&c, &self.text, rect(mid - half, 0.0, mid + half, h), white);
        for (a, b, _, sym, t) in &right {
            let w = if t.is_some() { 30.0 * k } else { b - a };
            g.text(sym, &self.sym, rect(*a, 0.0, a + w, h), white);
            if let Some(t) = t { g.text(t, &self.text, rect(a + 28.0 * k, 0.0, *b, h), white); }
        }
        for (x, id) in pics { if let Some((_, b)) = self.pics.get(&id) { let (s, t) = (16.0 * k, (h - 16.0 * k) / 2.0); g.image(b, rect(x + 5.0 * k, t, x + 5.0 * k + s, t + s), 1.0); } }
        self.spots = spots;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn battery_symbols_cover_every_level() {
        for p in 0..=100 { for c in [false, true] { assert_eq!(battery_glyph(p, c).chars().count(), 1); } }
        assert_eq!(battery_glyph(100, false), "\u{E83F}"); assert_eq!(battery_glyph(0, false), "\u{E850}"); assert_eq!(battery_glyph(80, true), "\u{E862}");
    }
}
