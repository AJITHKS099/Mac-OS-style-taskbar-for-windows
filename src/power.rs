//! The small panel under the Windows icon: lock, sleep, restart, shut down. Drawn to match the notch.
use crate::gfx::*;
use windows::core::w;
use windows::Win32::Graphics::DirectWrite::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Power { Lock, Sleep, Restart, ShutDown }
const ROWS: [(Power, u32, &str); 4] = [(Power::Lock, 0xE72E, "Lock"), (Power::Sleep, 0xE708, "Sleep"), (Power::Restart, 0xE777, "Restart"), (Power::ShutDown, 0xE7E8, "Shut down")];
const ROW: f32 = 42.0; const PAD: f32 = 8.0;
pub const W: f32 = 212.0; pub const H: f32 = ROW * 4.0 + PAD * 2.0;

pub struct Menu { pub surface: Surface, k: f32, pub hover: Option<usize>, /// Restart and shut down close everything, so they take a second click.
    armed: Option<usize>, text: IDWriteTextFormat, sym: IDWriteTextFormat }

impl Menu {
    pub fn new(g: &Gfx, surface: Surface, k: f32) -> windows::core::Result<Menu> {
        let text = g.font(w!("Segoe UI Variable Text"), 14.0 * k, false)?;
        unsafe { text.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?; }
        Ok(Menu { surface, k, hover: None, armed: None, text, sym: g.font(w!("Segoe Fluent Icons"), 16.0 * k, false)? })
    }
    pub fn at(&self, y: f32) -> Option<usize> { let n = (y / self.k - PAD) / ROW; (0.0..ROWS.len() as f32).contains(&n).then_some(n as usize) }
    pub fn step(&mut self, by: usize) { self.hover = Some(self.hover.map_or(if by == 1 { 0 } else { 3 }, |h| (h + by) % 4)); self.armed = None; }
    pub fn point(&mut self, to: Option<usize>) -> bool { let new = to != self.hover; if new { self.hover = to; self.armed = None; } new }
    /// What a click on this row does now, if anything.
    pub fn press(&mut self, n: usize) -> Option<Power> {
        let p = ROWS[n].0;
        if matches!(p, Power::Restart | Power::ShutDown) && self.armed != Some(n) { self.armed = Some(n); return None; }
        Some(p)
    }
    pub fn draw(&self, g: &Gfx) {
        let k = self.k;
        let _ = g.draw(&self.surface, false, |g| {
            // The notch's black.
            g.round_rect(rect(0.0, 0.0, W * k, H * k), 20.0 * k, color(0.047, 0.047, 0.047, 1.0), Some(color(1.0, 1.0, 1.0, 0.10)));
            for (n, (_, sym, name)) in ROWS.iter().enumerate() {
                let t = (PAD + ROW * n as f32) * k;
                let sure = self.armed == Some(n);
                if self.hover == Some(n) { g.round_rect(rect(PAD * k, t, (W - PAD) * k, t + ROW * k), 13.0 * k, if sure { color(0.78, 0.16, 0.14, 1.0) } else { color(0.16, 0.16, 0.16, 1.0) }, None); }
                let white = color(1.0, 1.0, 1.0, 0.95);
                g.text(&char::from_u32(*sym).unwrap().to_string(), &self.sym, rect(PAD * k, t, (PAD + 44.0) * k, t + ROW * k), white);
                g.text(if sure { "Click again to confirm" } else { name }, &self.text, rect((PAD + 46.0) * k, t, W * k, t + ROW * k), white);
            }
        });
    }
}
