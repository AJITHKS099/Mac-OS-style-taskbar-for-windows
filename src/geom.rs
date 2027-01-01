//! Pure maths behind the three effects. No Windows calls, so it is all unit tested.

pub fn ease_out(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}
pub fn smooth(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
/// Frame-rate independent approach to a target.
pub fn approach(v: f32, target: f32, speed: f32, dt: f32) -> f32 { target + (v - target) * (-speed * dt).exp() }

/// A movement as cubic pieces (start time, c0..c3), the form the compositor plays by itself.
/// The same curves as `ease_out` and `ease_in_out`, from `a` to `b` in `d` seconds.
pub fn pieces(a: f32, b: f32, d: f32, out: bool) -> Vec<(f64, [f32; 4])> {
    let v = b - a;
    if out { vec![(0.0, [a, 3.0 * v / d, -3.0 * v / (d * d), v / (d * d * d)])] }
    else { vec![(0.0, [a, 0.0, 0.0, 4.0 * v / (d * d * d)]), (d as f64 / 2.0, [a + v / 2.0, 3.0 * v / d, -6.0 * v / (d * d), 4.0 * v / (d * d * d)])] }
}

/// Notices the pointer being pushed down against the bottom edge, as opposed to resting there.
#[derive(Default)]
pub struct Pull { since: f32, last: Option<f32> }
/// How long to keep pushing, and the longest pause that still counts as one push, in seconds.
pub const PUSH: f32 = 0.2; const PAUSE: f32 = 0.15;
impl Pull {
    /// The mouse moved by (dx, dy) at time `t`; true once it has been pushed down long enough.
    pub fn add(&mut self, dx: i32, dy: i32, t: f32) -> bool {
        if dy < 0 { self.last = None; return false; }
        // Sliding along the edge is not pushing.
        if dy == 0 || dy * 2 < dx.abs() { return false; }
        if self.last.is_none_or(|l| t - l > PAUSE) { self.since = t; }
        self.last = Some(t);
        t - self.since >= PUSH
    }
}

/// Does a window [left, top, right, bottom] end at the bottom edge, above the dock's place `l..r`?
/// Snapped windows end exactly there; one merely dragged partly off the screen does not count.
pub fn fills(w: [i32; 4], l: i32, r: i32, sh: i32) -> bool { w[0] < r && w[2] > l && ((w[3] - sh).abs() <= 2 || w[1] <= 0 && w[3] >= sh) }

/// Dock icon placement. Returns (left, size) per icon.
/// `amount` 0..1 fades the magnification; the spot under the mouse never slides away from it.
/// `after` is the space following each icon, so groups can stand apart.
pub fn dock(after: &[f32], size: f32, max: f32, center: f32, mouse: f32, amount: f32) -> Vec<(f32, f32)> {
    let n = after.len();
    if n == 0 { return vec![]; }
    let gap = after[n - 1];
    let total = size * n as f32 + after[..n - 1].iter().sum::<f32>();
    let left = center - total / 2.0;
    let mut at = left;
    let rest: Vec<f32> = after.iter().map(|g| { let l = at; at += size + g; l }).collect();
    let range = (size + gap) * 2.6;
    let sizes: Vec<f32> = rest.iter().map(|l| {
        let d = ((mouse - (l + size / 2.0)) / range).abs().min(1.0);
        let c = (d * std::f32::consts::FRAC_PI_2).cos();
        size * (1.0 + (max - 1.0) * amount * c * c)
    }).collect();
    // Where is the mouse in the resting row, and where does that same spot land in the grown row?
    let m = mouse.clamp(left, at);
    let k = rest.iter().rposition(|l| *l <= m).unwrap_or(0);
    let part = (m - rest[k]) / (size + after[k]);
    let grown: f32 = (0..k).map(|i| sizes[i] + after[i]).sum::<f32>() + part * (sizes[k] + after[k]);
    let mut x = m - grown;
    sizes.iter().zip(after).map(|(&s, g)| { let r = (x, s); x += s + g; r }).collect()
}

/// One row of the pouring window: y, left, right, and position 0..1 down the picture.
pub type Row = (f32, f32, f32, f32);

/// Window pouring into its icon. `t` 0 = plain window, 1 = gone. `win` is l,t,r,b; `icon` is l,r,y.
pub fn genie(win: [f32; 4], icon: [f32; 3], t: f32, rows: usize) -> Vec<Row> {
    let [l, top, r, b] = win;
    let [il, ir, iy] = icon;
    let bend = smooth(t / 0.45);
    let fall = smooth((t - 0.25) / 0.75);
    let span = (iy - top).max(1.0);
    (0..=rows).map(|i| {
        let v = i as f32 / rows as f32;
        let y0 = top + v * (b - top + bend * (iy - b));
        let y = (y0 + fall * (iy - top)).min(iy.max(top));
        let k = bend * smooth((y - top) / span);
        (y, l + (il - l) * k, r + (ir - r) * k, v)
    }).collect()
}

pub const FOV_F: f32 = 2.4142135; // 1/tan(22.5 degrees)

pub struct Panel { pub index: usize, pub clip: [[f32; 4]; 4], pub depth: f32, pub back: bool }

/// Ring of desktops seen by a camera. `p` 0 = front desktop exactly fills the screen, 1 = full ring
/// view. `rot` is in desktops (1.0 = the next one is in front). Corners go TL, TR, BR, BL in clip
/// space. Sorted far to near.
pub fn ring(n: usize, rot: f32, p: f32, aspect: f32) -> Vec<Panel> {
    place(n, rot, aspect, radius(n, aspect), p * 25f32.to_radians(), FOV_F / 2.0 + p * 0.80, 0.0)
}
fn radius(n: usize, aspect: f32) -> f32 { aspect / 2.0 / (std::f32::consts::PI / n.max(3) as f32).tan() * 1.14 }

/// Ring for switching windows: the front one stands clear of the dock, the far ones look over it.
pub fn window_ring(n: usize, rot: f32, aspect: f32) -> Vec<Panel> {
    let r = radius(n, aspect);
    // However many windows there are, the far side ends up equally high.
    let tilt = (0.52 / r).min(0.40).asin();
    let dist = FOV_F / 2.0 + 1.35;
    // Height of the front window's middle without a lift; bring it a little below the centre.
    let front = -r * tilt.sin() * FOV_F / (dist + r * (1.0 - tilt.cos()));
    place(n, rot, aspect, r, tilt, dist, -0.17 - front)
}

fn place(n: usize, rot: f32, aspect: f32, radius: f32, tilt: f32, dist: f32, lift: f32) -> Vec<Panel> {
    let step = std::f32::consts::TAU / n.max(1) as f32;
    let (ps, pc) = tilt.sin_cos();
    let mut v: Vec<Panel> = (0..n).map(|i| {
        let (s, c) = ((i as f32 - rot) * step).sin_cos();
        let corner = |u: f32, y: f32| {
            let (x, z) = (radius * s + u * aspect * c, -radius * c + u * aspect * s);
            let (y2, z2) = (y * pc + z * ps, -y * ps + z * pc);
            let w = z2 + radius + dist;
            [x * FOV_F / aspect, y2 * FOV_F + lift * w, 0.5 * w, w]
        };
        let clip = [corner(-0.5, 0.5), corner(0.5, 0.5), corner(0.5, -0.5), corner(-0.5, -0.5)];
        let depth = clip.iter().map(|c| c[3]).sum::<f32>() / 4.0;
        // Signed area on screen tells which side of the panel faces us.
        let s = |k: usize| (clip[k][0] / clip[k][3].max(0.01), clip[k][1] / clip[k][3].max(0.01));
        let (a, b, d) = (s(0), s(1), s(3));
        let back = (b.0 - a.0) * (d.1 - a.1) - (b.1 - a.1) * (d.0 - a.0) > 0.0;
        Panel { index: i, clip, depth, back }
    }).collect();
    v.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    v
}

/// Corners of a picture of this size inside a ring panel, keeping its shape; small windows stay
/// smaller. Panels seen from behind are turned so the picture still reads left to right.
pub fn fit(p: &Panel, size: (f32, f32), screen: (f32, f32)) -> [[f32; 4]; 4] {
    let (sw, sh) = (size.0 / screen.0, size.1 / screen.1);
    let k = (1.0 / sw.max(sh)).min(1.55) * 0.94;
    let (u, v) = (sw * k, sh * k);
    let c = if p.back { [p.clip[1], p.clip[0], p.clip[3], p.clip[2]] } else { p.clip };
    let at = |x: f32, y: f32| std::array::from_fn(|i| { let (a, b) = (c[0][i] + (c[1][i] - c[0][i]) * x, c[3][i] + (c[2][i] - c[3][i]) * x); a + (b - a) * y });
    let (l, r, t, b) = (0.5 - u / 2.0, 0.5 + u / 2.0, 0.5 - v / 2.0, 0.5 + v / 2.0);
    [at(l, t), at(r, t), at(r, b), at(l, b)]
}

/// Corners part of the way (`p` 0 to 1) from a flat rectangle on the screen to a place in the ring.
pub fn between(rect: [f32; 4], to: [[f32; 4]; 4], p: f32, w: f32, h: f32) -> [[f32; 4]; 4] {
    let [l, t, r, b] = rect;
    let from = [(l, t), (r, t), (r, b), (l, b)];
    std::array::from_fn(|i| {
        let (x, y) = (from[i].0 / w * 2.0 - 1.0, 1.0 - from[i].1 / h * 2.0);
        let c = to[i];
        let d = 1.0 + (c[3] - 1.0) * p;
        [(x + (c[0] / c[3] - x) * p) * d, (y + (c[1] / c[3] - y) * p) * d, 0.5 * d, d]
    })
}

/// Is the point (clip x,y) inside the panel?
pub fn hit(p: &Panel, x: f32, y: f32) -> bool {
    let q: Vec<(f32, f32)> = p.clip.iter().map(|c| (c[0] / c[3].max(0.01), c[1] / c[3].max(0.01))).collect();
    let side = |i: usize| { let (a, b) = (q[i], q[(i + 1) % 4]); (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0) };
    (0..4).all(|i| side(i) >= 0.0) || (0..4).all(|i| side(i) <= 0.0)
}

/// The rotation closest to `rot` that puts desktop `i` in front.
pub fn nearest_turn(rot: f32, i: usize, n: usize) -> f32 {
    let n = n as f32;
    i as f32 + ((rot - i as f32) / n).round() * n
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: f32, b: f32) { assert!((a - b).abs() < 1e-3, "{a} vs {b}"); }

    #[test] fn dock_rests_centred_and_even() {
        let d = dock(&[10.0; 5], 50.0, 1.8, 500.0, 0.0, 0.0);
        near(d[0].0, 355.0); near(d[4].0 + d[4].1, 645.0);
        assert!(d.iter().all(|i| i.1 == 50.0));
    }
    #[test] fn dock_grows_most_under_mouse_and_icons_never_overlap() {
        for m in 300..700 {
            let d = dock(&[10.0; 7], 50.0, 1.8, 500.0, m as f32, 1.0);
            for w in d.windows(2) { near(w[0].0 + w[0].1 + 10.0, w[1].0); }
        }
        let d = dock(&[10.0; 5], 50.0, 1.8, 500.0, 500.0, 1.0);
        near(d[2].1, 90.0); near(d[1].1, d[3].1); assert!(d[1].1 > d[0].1);
    }
    #[test] fn dock_icon_stays_under_mouse() {
        for m in 356..644 {
            let rest = dock(&[10.0; 5], 50.0, 1.8, 500.0, m as f32, 0.0);
            let big = dock(&[10.0; 5], 50.0, 1.8, 500.0, m as f32, 1.0);
            let at = |d: &Vec<(f32, f32)>| d.iter().rposition(|i| i.0 - 5.0 <= m as f32);
            assert!(at(&rest).unwrap().abs_diff(at(&big).unwrap()) <= 1);
        }
        assert!(dock(&[10.0; 0], 50.0, 1.8, 500.0, 1.0, 1.0).is_empty());
    }
    #[test] fn dock_groups_stand_apart_at_every_size() {
        let after = [10.0, 30.0, 10.0, 10.0];
        let d = dock(&after, 50.0, 1.5, 500.0, 0.0, 0.0);
        near(d[0].0, 500.0 - 125.0); near(d[2].0 - d[1].0 - 50.0, 30.0);
        for m in 300..700 { for w in dock(&after, 50.0, 1.5, 500.0, m as f32, 1.0).windows(2).enumerate() { near(w.1[0].0 + w.1[0].1 + after[w.0], w.1[1].0); } }
    }
    #[test] fn genie_starts_as_window_and_ends_in_icon() {
        let (w, i) = ([100.0, 50.0, 900.0, 650.0], [480.0, 520.0, 1000.0]);
        for r in genie(w, i, 0.0, 20) { near(r.1, 100.0); near(r.2, 900.0); near(r.0, 50.0 + 600.0 * r.3); }
        for r in genie(w, i, 1.0, 20) { near(r.0, 1000.0); near(r.1, 480.0); near(r.2, 520.0); }
    }
    #[test] fn genie_never_folds_over_itself() {
        for k in 0..=50 { for w in genie([0.0, 0.0, 1920.0, 1100.0], [900.0, 960.0, 1150.0], k as f32 / 50.0, 40).windows(2) {
            assert!(w[1].0 >= w[0].0 - 1e-3 && w[0].1 <= w[0].2);
        } }
    }
    #[test] fn ring_front_desktop_fills_screen_when_closed() {
        for n in 1..9 { for r in 0..n {
            let v = ring(n, r as f32, 0.0, 1.6);
            let f = v.last().unwrap();
            assert_eq!(f.index, r);
            for (c, e) in f.clip.iter().zip([(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]) {
                near(c[0] / c[3], e.0); near(c[1] / c[3], e.1);
            }
            assert!(!f.back);
        } }
    }
    #[test] fn ring_stays_in_front_of_camera() {
        for n in 1..13 { for k in 0..40 { for q in 0..=4 {
            for p in ring(n, k as f32 / 40.0 * n as f32, q as f32 / 4.0, 1.6) { assert!(p.clip.iter().all(|c| c[3] > 0.1)); }
        } } }
    }
    #[test] fn ring_open_view_has_near_low_and_far_high() {
        let v = ring(4, 0.0, 1.0, 1.6);
        let y = |p: &Panel| p.clip.iter().map(|c| c[1] / c[3]).sum::<f32>() / 4.0;
        assert!(y(v.last().unwrap()) < y(&v[0]));
        assert!(v[0].back && hit(v.last().unwrap(), 0.0, y(v.last().unwrap())));
        assert!(!hit(v.last().unwrap(), 0.99, 0.99));
    }
    #[test] fn compositor_plays_the_same_curves() {
        for out in [true, false] { let p = pieces(20.0, -80.0, 0.4, out); for i in 0..=40 {
            let t = i as f32 / 100.0;
            let (s, c) = p.iter().rev().find(|p| p.0 as f32 <= t + 1e-6).unwrap();
            let x = t - *s as f32;
            let e = if out { ease_out(t / 0.4) } else { ease_in_out(t / 0.4) };
            assert!((c[0] + x * (c[1] + x * (c[2] + x * c[3])) - (20.0 - 100.0 * e)).abs() < 0.01, "{out} {t}");
        } }
    }
    #[test] fn only_a_steady_push_down_counts() {
        let run = |f: &dyn Fn(i32) -> (i32, i32), ms: i32| { let mut p = Pull::default(); (0..100).map(|i| { let (x, y) = f(i); p.add(x, y, (i * ms) as f32 / 1000.0) }).position(|b| b) };
        assert_eq!(run(&|_| (1, 4), 10), Some(20)); // a fifth of a second
        assert_eq!(run(&|_| (0, 0), 10), None); assert_eq!(run(&|_| (9, 1), 10), None); // resting, sliding along
        assert_eq!(run(&|i| (0, if i % 15 == 14 { -1 } else { 3 }), 10), None); // up again in between
        assert_eq!(run(&|_| (0, 5), 200), None); // separate nudges
    }
    #[test] fn dock_leaves_for_windows_that_reach_the_bottom() {
        let f = |w| fills(w, 600, 1300, 1200);
        assert!(f([0, 0, 1920, 1200])); assert!(f([0, 0, 960, 1200])); assert!(f([-8, -8, 1928, 1208])); assert!(f([960, 600, 1920, 1200]));
        assert!(!f([100, 100, 1500, 1100])); assert!(!f([100, 700, 1500, 1500])); assert!(!f([0, 0, 500, 1200])); assert!(!f([0, 0, 1920, 600]));
    }
    #[test] fn chosen_window_is_never_cut_off() {
        for n in 1..25 { for rot in 0..n {
            let v = window_ring(n, rot as f32, 1.6);
            let q = v.last().unwrap();
            assert_eq!(q.index, rot);
            // The dock and the caption fill the lowest part, a notch the highest.
            for c in q.clip { let (x, y) = (c[0] / c[3], c[1] / c[3]); assert!(x.abs() < 0.75 && y > -0.70 && y < 0.5, "{n}: {x} {y}"); }
            for q in &v { for c in q.clip { assert!(c[3] > 0.1 && c[1] / c[3] < 0.9, "{n}: {}", c[1] / c[3]); } }
        } }
    }
    #[test] fn windows_leave_from_where_they_are_and_keep_their_shape() {
        let v = ring(5, 0.0, 1.0, 1.6);
        for q in &v {
            let f = fit(q, (800.0, 600.0), (1920.0, 1200.0));
            let c = between([192.0, 120.0, 960.0, 600.0], f, 0.0, 1920.0, 1200.0);
            near(c[0][0], -0.8); near(c[0][1], 0.8); near(c[2][0], 0.0); near(c[2][1], 0.0);
            let c = between([0.0, 0.0, 9.0, 9.0], f, 1.0, 1920.0, 1200.0);
            for i in 0..4 { near(c[i][0] / c[i][3], f[i][0] / f[i][3]); near(c[i][3], f[i][3]); }
            // Never mirrored, front or back.
            assert!(f[0][0] / f[0][3] < f[1][0] / f[1][3] || (f[0][0] / f[0][3] - f[1][0] / f[1][3]).abs() < 0.2);
        }
        let front = v.last().unwrap();
        let f = fit(front, (1200.0, 1200.0), (1920.0, 1200.0));
        assert!((f[1][0] - f[0][0]).abs() < (front.clip[1][0] - front.clip[0][0]).abs());
    }
    #[test] fn turn_takes_short_way_round() { near(nearest_turn(3.0, 0, 4), 4.0); near(nearest_turn(0.0, 3, 4), -1.0); near(nearest_turn(9.0, 1, 4), 9.0); }
}
