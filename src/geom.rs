//! Pure maths behind the three effects. No Windows calls, so it is all unit tested.

pub fn ease_out(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}
pub fn smooth(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
/// Frame-rate independent approach to a target.
pub fn approach(v: f32, target: f32, speed: f32, dt: f32) -> f32 { target + (v - target) * (-speed * dt).exp() }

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
    let m = n.max(3) as f32;
    let radius = aspect / 2.0 / (std::f32::consts::PI / m).tan() * 1.14;
    let step = std::f32::consts::TAU / n.max(1) as f32;
    let (ps, pc) = (p * 25f32.to_radians()).sin_cos();
    let dist = FOV_F / 2.0 + p * 0.80;
    let mut v: Vec<Panel> = (0..n).map(|i| {
        let (s, c) = ((i as f32 - rot) * step).sin_cos();
        let corner = |u: f32, y: f32| {
            let (x, z) = (radius * s + u * aspect * c, -radius * c + u * aspect * s);
            let (y2, z2) = (y * pc + z * ps, -y * ps + z * pc);
            let w = z2 + radius + dist;
            [x * FOV_F / aspect, y2 * FOV_F, 0.5 * w, w]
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
    #[test] fn turn_takes_short_way_round() { near(nearest_turn(3.0, 0, 4), 4.0); near(nearest_turn(0.0, 3, 4), -1.0); near(nearest_turn(9.0, 1, 4), 9.0); }
}
