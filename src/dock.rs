//! The dock: which icons it holds, how they move, and how they are drawn.
use crate::{apps::{self, Win}, capture::Img, geom, gfx::*};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

pub struct Item { pub key: String, pub name: String, pub pinned: bool, pub wins: Vec<isize>, bounce: Option<Instant> }

type Found = (String, String, Option<Img>);

pub struct Dock {
    pub items: Vec<Item>, icons: HashMap<String, Option<ID2D1Bitmap1>>, found: (Sender<Found>, Receiver<Found>),
    pub scale: f32, pub w: f32, pub h: f32,
    pub mouse: Option<(f32, f32)>, pub amount: f32, mx: f32,
    names: HashMap<String, String>, pending: usize, pub drag: Option<Drag>, font: IDWriteTextFormat, shown: Vec<(f32, f32)>,
    /// Lying over a window, where see-through would leave text showing behind the icons.
    pub solid: bool,
}
/// What is at a place in the dock.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Slot { Start, Find, App(usize), Bin }
/// Places before the apps: Start and Search.
const LEAD: usize = 2;
pub struct Drag { pub key: String, pub from: f32, pub moved: bool }

pub const HEIGHT: f32 = 76.0; // its strip of the screen, in 96-dpi units
const ICON: f32 = 42.0; const GAP: f32 = 12.0; const PAD: f32 = 12.5; const SIDE: f32 = 16.0; const LIFT: f32 = 5.0; const MAX: f32 = 1.5;
/// Extra room around the line between two groups.
const SPLIT: f32 = 18.0;

/// Pinned icons keep their place; windows attach to their icon; other open apps queue at the end
/// in the order they appeared.
pub fn merge(items: &mut Vec<Item>, wins: &[Win], name: impl Fn(&str) -> String) -> bool {
    let before: Vec<(String, Vec<isize>)> = items.iter().map(|i| (i.key.clone(), i.wins.clone())).collect();
    for i in items.iter_mut() { i.wins = wins.iter().filter(|w| w.key == i.key).map(|w| w.h).collect(); if !i.wins.is_empty() { i.bounce = None; } }
    items.retain(|i| i.pinned || !i.wins.is_empty());
    for w in wins {
        match items.iter_mut().find(|i| i.key == w.key) {
            Some(i) => if !i.wins.contains(&w.h) { i.wins.push(w.h) },
            None => items.push(Item { key: w.key.clone(), name: name(&w.key), pinned: false, wins: vec![w.h], bounce: None }),
        }
    }
    group(items);
    before.len() != items.len() || before.iter().zip(items.iter()).any(|(b, i)| b.0 != i.key || b.1.is_empty() != i.wins.is_empty())
}

/// Pinned apps come first, then the ones that are only open; order inside each group stays.
pub fn group(items: &mut [Item]) { items.sort_by_key(|i| !i.pinned); }

/// Pins whose names and icons are already being fetched, so that can overlap with graphics start-up.
pub struct Early { items: Vec<Item>, found: (Sender<Found>, Receiver<Found>), icons: HashMap<String, Option<ID2D1Bitmap1>> }
fn icon_side(scale: f32) -> i32 { (ICON * MAX * scale).ceil() as i32 }
pub fn early(scale: f32) -> Early {
    let mut e = Early { items: vec![], found: channel(), icons: HashMap::new() };
    for k in [apps::BIN, apps::START, apps::FIND] { apps::look_up(k, icon_side(scale), e.found.0.clone()); }
    for k in apps::load_pins() {
        apps::look_up(&k, icon_side(scale), e.found.0.clone());
        e.icons.insert(k.clone(), None);
        e.items.push(Item { name: apps::stem(&k), key: k, pinned: true, wins: vec![], bounce: None });
    }
    e
}

impl Dock {
    pub fn new(g: &Gfx, e: Early, w: f32, h: f32, scale: f32) -> windows::core::Result<Dock> {
        Ok(Dock { pending: e.items.len() + LEAD + 1, items: e.items, icons: e.icons, found: e.found, scale, w, h, mouse: None, amount: 0.0, mx: w / 2.0, names: HashMap::new(), drag: None, 
            font: g.font(windows::core::w!("Segoe UI Variable Text"), 13.0 * scale, false)?, shown: vec![], solid: false })
    }

    /// Ask for missing icons and take in the ones that arrived. True when something new can be shown.
    pub fn gather(&mut self, g: &Gfx, wait: Duration) -> bool {
        let side = icon_side(self.scale);
        for i in &self.items {
            if !self.icons.contains_key(&i.key) { self.icons.insert(i.key.clone(), None); apps::look_up(&i.key, side, self.found.0.clone()); self.pending += 1; }
        }
        let (until, mut news) = (Instant::now() + wait, false);
        while self.pending > 0 {
            let Ok((k, name, img)) = self.found.1.recv_timeout(until.saturating_duration_since(Instant::now())) else { break };
            self.pending -= 1;
            news = true;
            if let Some(i) = self.items.iter_mut().find(|i| i.key == k) { i.name = name.clone(); }
            self.names.insert(k.clone(), name);
            self.icons.insert(k, img.and_then(|i| g.bitmap(&i).ok()));
        }
        news
    }
    pub fn update(&mut self, w: &[Win]) -> bool { let n = &self.names; merge(&mut self.items, w, |k| n.get(k).cloned().unwrap_or_else(|| apps::stem(k))) }

    pub fn save(&self) { apps::save_pins(&self.items.iter().filter(|i| i.pinned).map(|i| i.key.clone()).collect::<Vec<_>>()); }
    pub fn bounce(&mut self, key: &str) { if let Some(i) = self.items.iter_mut().find(|i| i.key == key) { i.bounce = Some(Instant::now()); } }

    fn sizes(&self) -> (f32, f32) {
        let n = (self.items.len() + LEAD + 1) as f32;
        let fit = (self.w * 0.86 / (((ICON + GAP) * n + 3.0 * SPLIT) * self.scale)).min(1.0);
        (ICON * self.scale * fit, GAP * self.scale * fit)
    }
    fn layout(&self, amount: f32) -> Vec<(f32, f32)> {
        let (s, g) = self.sizes();
        let mut after = vec![g; self.items.len() + LEAD + 1];
        for i in self.splits() { after[i - 1] += SPLIT * self.scale; }
        geom::dock(&after, s, MAX, self.w / 2.0, self.mx, amount)
    }
    /// Places that start a new group: the pinned apps, open but unpinned apps, and the Recycle Bin.
    fn splits(&self) -> Vec<usize> {
        let (n, p) = (self.items.len(), self.items.iter().take_while(|i| i.pinned).count());
        let mut v = vec![LEAD];
        if p > 0 && p < n { v.push(LEAD + p); }
        if n > 0 { v.push(LEAD + n); }
        v
    }
    /// The bin was filled or emptied, so its picture changed.
    pub fn renew_bin(&mut self) { apps::look_up(apps::BIN, icon_side(self.scale), self.found.0.clone()); self.pending += 1; }
    pub fn name(&self, key: &str) -> String { self.names.get(key).cloned().unwrap_or_else(|| apps::stem(key)) }
    pub fn icon(&self, key: &str) -> Option<ID2D1Bitmap1> { self.icons.get(key)?.clone() }
    fn floor(&self) -> f32 { self.h - (LIFT + PAD) * self.scale }

    pub fn slot(&self, x: f32) -> Option<Slot> {
        Some(match self.place(x)? { 0 => Slot::Start, 1 => Slot::Find, n if n < self.items.len() + LEAD => Slot::App(n - LEAD), _ => Slot::Bin })
    }
    fn place(&self, x: f32) -> Option<usize> {
        let g = self.sizes().1 / 2.0;
        self.layout(self.amount).iter().position(|(l, s)| x >= l - g && x < l + s + g)
    }
    /// Resting centre and half width of an app's icon, for windows to pour into.
    pub fn target(&self, key: &str) -> Option<[f32; 3]> {
        let i = self.items.iter().position(|i| i.key == key)?;
        let (l, s) = self.layout(self.amount)[i + LEAD];
        Some([l + s * 0.2, l + s * 0.8, self.floor() - s * 0.6])
    }

    /// Is this spot on the dock as it is drawn, or on a grown icon?
    pub fn on(&self, x: f32, y: f32) -> bool {
        let (v, p, k) = (self.layout(self.amount), SIDE * self.scale, self.sizes().0);
        let last = v[v.len() - 1];
        x >= v[0].0 - p && x < last.0 + last.1 + p && y >= self.floor() - k * (1.0 + (MAX - 1.0) * self.amount) - PAD * self.scale && y < self.h + 1.0
    }

    /// Region that reacts to the mouse: l,t,r,b in window pixels.
    pub fn region(&self) -> [i32; 4] {
        let v = self.layout(self.amount);
        let p = SIDE * self.scale;
        let (l, r) = (v[0].0 - p, v[v.len() - 1].0 + v[v.len() - 1].1 + p);
        let hop = if self.amount > 0.01 || self.items.iter().any(|i| i.bounce.is_some()) { self.h - ICON * self.scale * MAX - 60.0 * self.scale } else { self.h - HEIGHT * self.scale };
        // While hovered, one size that fits the fully grown dock: changing it every frame is costly.
        let grow = if hop < self.h - HEIGHT * self.scale { ICON * self.scale * 2.2 } else { 0.0 };
        let v = if grow > 0.0 { self.layout(0.0) } else { v };
        let (l, r) = if grow > 0.0 { (v[0].0 - p, v[v.len() - 1].0 + v[v.len() - 1].1 + p) } else { (l, r) };
        [(l - grow) as i32, hop as i32, (r + grow) as i32, self.h as i32]
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        let on = self.mouse.is_some();
        if let Some((x, _)) = self.mouse {
            // Jump to the entry point, then glide.
            self.mx = if self.amount < 0.02 { x } else { geom::approach(self.mx, x, 28.0, dt) };
        }
        self.amount = geom::approach(self.amount, on as u8 as f32, 13.0, dt);
        if !on && self.amount < 0.004 { self.amount = 0.0; }
        if on && self.amount > 0.996 { self.amount = 1.0; }
        for i in &mut self.items { if i.bounce.is_some_and(|b| b.elapsed().as_secs_f32() > 6.0) { i.bounce = None; } }
        let now = self.layout(self.amount);
        let moved = now.len() != self.shown.len() || now.iter().zip(&self.shown).any(|(a, b)| (a.0 - b.0).abs() + (a.1 - b.1).abs() > 0.05);
        self.shown = now;
        moved || self.items.iter().any(|i| i.bounce.is_some())
    }

    pub fn draw(&mut self, g: &Gfx) {
        let k = self.scale;
        let v = self.layout(self.amount);
        let (floor, p) = (self.floor(), PAD * k);
        let base = self.sizes().0;
        let last = v[v.len() - 1];
        let bar = rect(v[0].0 - SIDE * k, floor - base - p, last.0 + last.1 + SIDE * k, floor + p);
        g.round_rect(bar, 23.0 * k, if self.solid { color(0.17, 0.17, 0.19, 0.97) } else { color(0.52, 0.52, 0.55, 0.36) }, Some(color(1.0, 1.0, 1.0, 0.26)));
        for i in self.splits() {
            let x = ((v[i - 1].0 + v[i - 1].1 + v[i].0) / 2.0).round();
            g.round_rect(rect(x, floor - base, x + 1.2 * k, floor), 0.0, color(1.0, 1.0, 1.0, 0.38), None);
        }
        for (n, it) in self.items.iter().enumerate() {
            let (l, s) = v[n + LEAD];
            let hop = it.bounce.map_or(0.0, |b| (b.elapsed().as_secs_f32() * std::f32::consts::PI / 0.42).sin().abs() * 20.0 * k);
            let r = rect(l, floor - s - hop, l + s, floor - hop);
            match self.icons.get(&it.key).and_then(|i| i.as_ref()) {
                Some(b) => g.image(b, r, 1.0),
                None => {
                    g.round_rect(r, s * 0.22, color(0.35, 0.37, 0.45, 1.0), None);
                    g.text(&it.name.chars().take(1).collect::<String>(), &self.font, r, color(1.0, 1.0, 1.0, 1.0));
                }
            }
            if !it.wins.is_empty() { g.dot(l + s / 2.0, floor + p * 0.5, 1.9 * k, color(1.0, 1.0, 1.0, 0.92)); }
        }
        for (key, (l, s)) in [(apps::START, v[0]), (apps::FIND, v[1]), (apps::BIN, last)] { if let Some(Some(b)) = self.icons.get(key) { g.image(b, rect(l, floor - s, l + s, floor), 1.0); } }
        if let (Some((x, _)), true) = (self.mouse, self.amount > 0.35) {
            if let Some(n) = self.place(x) {
                let t = match n { 0 => "Start", 1 => "Search", _ => self.items.get(n - LEAD).map_or("Recycle Bin", |i| i.name.as_str()) };
                let (l, s) = v[n];
                let half = g.text_width(t, &self.font) / 2.0 + 13.0 * k;
                let c = (l + s / 2.0).clamp(half, self.w - half);
                let b = floor - s - 14.0 * k;
                let r = rect(c - half, b - 27.0 * k, c + half, b);
                let fill = color(0.20, 0.20, 0.21, 0.97);
                g.pointer(l + s / 2.0, b - 0.5, 8.0 * k, 6.0 * k, fill);
                g.round_rect(r, 9.0 * k, fill, None);
                g.text(t, &self.font, r, color(1.0, 1.0, 1.0, 1.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(h: isize, k: &str) -> Win { Win { h, key: k.into() } }
    fn keys(v: &[Item]) -> Vec<&str> { v.iter().map(|i| i.key.as_str()).collect() }
    #[test] fn windows_join_pins_and_order_is_stable() {
        let mut v = vec![Item { key: "a".into(), name: "A".into(), pinned: true, wins: vec![], bounce: None }];
        assert!(merge(&mut v, &[w(1, "b"), w(2, "a"), w(3, "b")], |k| k.into()));
        assert_eq!(keys(&v), ["a", "b"]); assert_eq!(v[1].wins, [1, 3]);
        assert!(merge(&mut v, &[w(9, "c"), w(3, "b")], |k| k.into()));
        assert_eq!(keys(&v), ["a", "b", "c"]); assert!(v[0].wins.is_empty());
        assert!(!merge(&mut v, &[w(3, "b"), w(9, "c")], |k| k.into()));
        assert!(merge(&mut v, &[], |k| k.into())); assert_eq!(keys(&v), ["a"]);
    }
}
