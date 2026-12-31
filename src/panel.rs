//! The settings window.
use crate::{gfx::*, prefs::Prefs, sys, update::{State, VERSION}};
use windows::core::w;
use windows::Win32::Graphics::DirectWrite::*;

pub const W: f32 = 460.0; pub const H: f32 = 406.0; pub const HEAD: f32 = 52.0;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Close, Autostart, AutoUpdate, Stats, Button }
const ORDER: [Hit; 5] = [Hit::Autostart, Hit::AutoUpdate, Hit::Stats, Hit::Button, Hit::Close];

pub struct Panel { pub surface: Surface, k: f32, pub hover: Option<Hit>, pub focus: Option<Hit>, big: IDWriteTextFormat, small: IDWriteTextFormat, mid: IDWriteTextFormat, sym: IDWriteTextFormat }

/// Status line, button label, and whether the button does anything right now.
pub fn wording(s: &State) -> (String, String, bool) {
    let check = "Check for updates".to_string();
    match s {
        State::Idle => ("Updates come from GitHub".into(), check, true),
        State::Checking => ("Looking for a new version…".into(), "Checking…".into(), false),
        State::Current => ("You have the latest version".into(), check, true),
        State::Found(v) => (format!("Version {v} is available"), "Install update".into(), true),
        State::Loading(v) => (format!("Downloading version {v}…"), "Installing…".into(), false),
        State::Ready(v) => (format!("Version {v} is installed"), "Restart now".into(), true),
        State::Failed(e) => (e.clone(), "Try again".into(), true),
    }
}

impl Panel {
    pub fn new(g: &Gfx, surface: Surface, k: f32) -> windows::core::Result<Panel> {
        let left = |s: f32, b: bool| { let f = g.font(w!("Segoe UI Variable Text"), s * k, b)?; unsafe { f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?; } windows::core::Result::Ok(f) };
        Ok(Panel { surface, k, hover: None, focus: None, big: left(14.0, true)?, small: left(12.0, false)?, mid: g.font(w!("Segoe UI Variable Text"), 12.5 * k, true)?, sym: g.font(w!("Segoe Fluent Icons"), 10.0 * k, false)? })
    }
    fn area(h: Hit) -> [f32; 4] {
        match h { Hit::Close => [W - 44.0, 12.0, W - 16.0, 40.0], Hit::Autostart => [16.0, 58.0, W - 16.0, 126.0], Hit::AutoUpdate => [16.0, 134.0, W - 16.0, 202.0], Hit::Stats => [16.0, 210.0, W - 16.0, 278.0], Hit::Button => [W - 178.0, 316.0, W - 32.0, 350.0] }
    }
    pub fn at(&self, x: f32, y: f32) -> Option<Hit> {
        let (x, y) = (x / self.k, y / self.k);
        ORDER.into_iter().find(|h| { let a = Self::area(*h); x >= a[0] && x < a[2] && y >= a[1] && y < a[3] })
    }
    pub fn step(&mut self, back: bool) {
        let n = ORDER.len();
        let i = self.focus.and_then(|f| ORDER.iter().position(|o| *o == f));
        self.focus = Some(ORDER[match (i, back) { (None, _) => 0, (Some(i), false) => (i + 1) % n, (Some(i), true) => (i + n - 1) % n }]);
    }

    pub fn draw(&self, g: &Gfx, p: &Prefs, s: &State) {
        let k = self.k;
        let r = |a: [f32; 4]| rect(a[0] * k, a[1] * k, a[2] * k, a[3] * k);
        let (white, grey) = (color(1.0, 1.0, 1.0, 1.0), color(0.72, 0.73, 0.78, 1.0));
        let (card, lit) = (color(0.165, 0.165, 0.185, 1.0), color(0.205, 0.205, 0.23, 1.0));
        let blue = color(0.04, 0.45, 0.95, 1.0);
        let _ = g.draw(&self.surface, false, |g| {
            g.round_rect(r([0.0, 0.0, W, H]), 14.0 * k, color(0.11, 0.11, 0.125, 1.0), Some(color(1.0, 1.0, 1.0, 0.16)));
            g.text("MacDock Settings", &self.mid, r([0.0, 0.0, W, HEAD]), white);
            if self.hover == Some(Hit::Close) { g.round_rect(r(Self::area(Hit::Close)), 14.0 * k, color(1.0, 1.0, 1.0, 0.14), None); }
            g.text("\u{E8BB}", &self.sym, r(Self::area(Hit::Close)), white);
            for (h, on, title, sub) in [
                (Hit::Autostart, sys::autostart(), "Start with Windows", "Open the dock when you sign in"),
                (Hit::AutoUpdate, p.auto_update, "Update automatically", "Download and install new versions by itself"),
                (Hit::Stats, p.stats, "Show CPU and network speed", "In the top bar, left of the tray icons"),
            ] {
                let a = Self::area(h);
                g.round_rect(r(a), 10.0 * k, if self.hover == Some(h) { lit } else { card }, None);
                g.text(title, &self.big, r([a[0] + 16.0, a[1] + 12.0, a[2] - 80.0, a[1] + 34.0]), white);
                g.text(sub, &self.small, r([a[0] + 16.0, a[1] + 34.0, a[2] - 80.0, a[1] + 54.0]), grey);
                let (x, y) = (a[2] - 60.0, (a[1] + a[3]) / 2.0);
                g.round_rect(r([x, y - 12.0, x + 44.0, y + 12.0]), 12.0 * k, if on { blue } else { color(0.36, 0.36, 0.40, 1.0) }, None);
                g.dot((x + if on { 32.0 } else { 12.0 }) * k, y * k, 9.5 * k, white);
            }
            let (status, label, live) = wording(s);
            g.round_rect(r([16.0, 286.0, W - 16.0, 380.0]), 10.0 * k, card, None);
            g.text(&format!("Version {VERSION}"), &self.big, r([32.0, 314.0, 260.0, 336.0]), white);
            g.text(&status, &self.small, r([32.0, if live && matches!(s, State::Failed(_)) { 354.0 } else { 336.0 }, W - 32.0, if matches!(s, State::Failed(_)) { 374.0 } else { 356.0 }]), if matches!(s, State::Failed(_)) { color(1.0, 0.62, 0.55, 1.0) } else { grey });
            let main = matches!(s, State::Found(_) | State::Ready(_));
            let c = match (live, main, self.hover == Some(Hit::Button)) { (false, ..) => color(0.22, 0.22, 0.25, 1.0), (_, true, false) => blue, (_, true, true) => color(0.15, 0.53, 1.0, 1.0), (_, _, false) => color(0.29, 0.29, 0.33, 1.0), _ => color(0.35, 0.35, 0.40, 1.0) };
            g.round_rect(r(Self::area(Hit::Button)), 8.0 * k, c, None);
            g.text(&label, &self.mid, r(Self::area(Hit::Button)), if live { white } else { grey });
            if let Some(f) = self.focus {
                let a = Self::area(f);
                g.round_rect(r([a[0] - 2.0, a[1] - 2.0, a[2] + 2.0, a[3] + 2.0]), 11.0 * k, color(0.0, 0.0, 0.0, 0.0), Some(white));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn button_always_says_what_happens_next() {
        assert_eq!(wording(&State::Found("2.0.0".into())).1, "Install update"); assert_eq!(wording(&State::Ready("2.0.0".into())).1, "Restart now");
        assert!(!wording(&State::Checking).2 && !wording(&State::Loading("2.0.0".into())).2 && wording(&State::Failed("x".into())).2);
    }
}
