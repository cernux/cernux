//! "Organize windows" for the separate-windows mode (DECISIONS D33): pure layout functions, in
//! physical pixels per monitor (each monitor has its own scale factor), tested below.
//!
//! * Grid per monitor: chosen from the number of windows and the monitor's shape (cells close to
//!   square, never below a useful terminal size, few empty slots), so an ultrawide monitor gets
//!   columns side by side and a portrait one rows. The last row's windows share its width.
//! * Several monitors: the main window's monitor first, the others from left to right; each takes
//!   a "comfortable" number of windows depending on its size, then all of them get denser evenly
//!   up to the minimum size; anything beyond that is cascaded.
//! * Windows that keep their place (placed by the user) are obstacles; the others go to the free
//!   cells of the least dense grid that has enough of them (also using the other monitors), then
//!   cascade at positions no other window starts at (never exactly on top of another one).

/// Useful minimum (about 80 × 20 characters) and comfortable cell sizes, in logical pixels.
pub const MIN_W: f64 = 480.0;
pub const MIN_H: f64 = 300.0;
pub const COMFY_W: f64 = 800.0;
pub const COMFY_H: f64 = 500.0;
/// Preferred cell shape (width / height) and the cost of an empty grid slot.
const TARGET_ASPECT: f64 = 1.0;
const EMPTY_COST: f64 = 0.3;
const CASCADE_STEP: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn area(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    pub fn overlap(&self, o: &Rect) -> f64 {
        let w = (self.x + self.w).min(o.x + o.w) - self.x.max(o.x);
        let h = (self.y + self.h).min(o.y + o.h) - self.y.max(o.y);
        if w > 0.0 && h > 0.0 {
            w * h
        } else {
            0.0
        }
    }

    /// Nearly the same place and size (two windows on top of each other).
    pub fn same_place(&self, o: &Rect, tol: f64) -> bool {
        (self.x - o.x).abs() <= tol && (self.y - o.y).abs() <= tol && (self.w - o.w).abs() <= tol && (self.h - o.h).abs() <= tol
    }
}

/// Where windows may go on one monitor (physical pixels) and its scale factor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub rect: Rect,
    pub scale: f64,
}

impl Area {
    fn min(&self) -> (f64, f64) {
        (MIN_W * self.scale, MIN_H * self.scale)
    }

    /// Windows that fit at a comfortable size (at least 1).
    pub fn comfortable(&self) -> usize {
        let c = (self.rect.w / (COMFY_W * self.scale)).floor() * (self.rect.h / (COMFY_H * self.scale)).floor();
        (c as usize).max(1)
    }

    /// Windows that fit at the minimum size (at least 1).
    pub fn capacity(&self) -> usize {
        let (mw, mh) = self.min();
        (((self.rect.w / mw).floor() * (self.rect.h / mh).floor()) as usize).max(1)
    }
}

/// Best grid (columns, rows) for `k` windows, or None if they do not fit at the minimum size.
pub fn grid(a: &Area, k: usize) -> Option<(usize, usize)> {
    if k == 0 {
        return Some((0, 0));
    }
    let (mw, mh) = a.min();
    let mut best: Option<(f64, usize, usize)> = None;
    for cols in 1..=k {
        let rows = k.div_ceil(cols);
        let empty = cols * rows - k;
        if empty >= cols {
            continue; // a whole empty row
        }
        let (w, h) = (a.rect.w / cols as f64, a.rect.h / rows as f64);
        if (w < mw || h < mh) && k > 1 {
            continue;
        }
        let cost = ((w / h) / TARGET_ASPECT).ln().abs() + EMPTY_COST * empty as f64;
        // Ties: more columns (terminals side by side).
        if best.is_none_or(|(c, _, _)| cost < c - 1e-9 || (cost - c).abs() <= 1e-9) {
            best = Some((cost, cols, rows));
        }
    }
    best.map(|(_, c, r)| (c, r))
}

/// Cells for `k` windows on an area (top row first; the last row's windows share its width).
pub fn cells(a: &Area, k: usize) -> Vec<Rect> {
    let Some((cols, rows)) = grid(a, k) else { return vec![] };
    let mut out = Vec::with_capacity(k);
    let h = a.rect.h / rows.max(1) as f64;
    for r in 0..rows {
        let in_row = if r + 1 == rows { k - cols * (rows - 1) } else { cols };
        let w = a.rect.w / in_row as f64;
        for c in 0..in_row {
            out.push(Rect { x: (a.rect.x + c as f64 * w).round(), y: (a.rect.y + r as f64 * h).round(), w: w.floor(), h: h.floor() });
        }
    }
    out
}

/// How many of `n` windows each area takes: comfortable counts in order, then evenly denser up to
/// each area's capacity. The sum may be below `n` (the rest is cascaded).
pub fn distribute(areas: &[Area], n: usize) -> Vec<usize> {
    let mut counts = vec![0usize; areas.len()];
    let mut left = n;
    for (i, a) in areas.iter().enumerate() {
        let take = a.comfortable().min(left);
        counts[i] = take;
        left -= take;
    }
    while left > 0 {
        let pick = areas
            .iter()
            .enumerate()
            .filter(|(i, a)| counts[*i] < a.capacity())
            .min_by(|(i, a), (j, b)| {
                let ri = (counts[*i] + 1) as f64 / a.capacity() as f64;
                let rj = (counts[*j] + 1) as f64 / b.capacity() as f64;
                ri.partial_cmp(&rj).unwrap_or(std::cmp::Ordering::Equal).then(i.cmp(j))
            })
            .map(|(i, _)| i);
        let Some(i) = pick else { break };
        counts[i] += 1;
        left -= 1;
    }
    counts
}

/// Cascade positions on the first area for windows that do not fit anywhere: each one starts at
/// a place where no window in `taken` (or an earlier cascade position) starts.
fn cascade(a: &Area, count: usize, taken: &[Rect]) -> Vec<Rect> {
    let (w, h) = ((a.rect.w * 0.6).max(MIN_W * a.scale).min(a.rect.w), (a.rect.h * 0.6).max(MIN_H * a.scale).min(a.rect.h));
    let step = CASCADE_STEP * a.scale;
    let tol = step / 2.0;
    let mut out: Vec<Rect> = Vec::with_capacity(count);
    let mut i = 0usize;
    while out.len() < count {
        // Diagonal steps; after 12, a new diagonal starting further right.
        let (d, lane) = (i % 12, i / 12);
        let x = (a.rect.x + step * d as f64 + step * 3.0 * lane as f64).min(a.rect.x + (a.rect.w - w).max(0.0));
        let y = (a.rect.y + step * d as f64).min(a.rect.y + (a.rect.h - h).max(0.0));
        let busy = taken.iter().chain(out.iter()).any(|r| (r.x - x).abs() < tol && (r.y - y).abs() < tol);
        if !busy || i > 12 * 40 {
            out.push(Rect { x: x.round(), y: y.round(), w: w.floor(), h: h.floor() });
        }
        i += 1;
    }
    out
}

/// Grid cells only (no cascade) for `k` windows over the areas.
fn grid_cells(areas: &[Area], k: usize) -> Vec<Rect> {
    let counts = distribute(areas, k);
    areas.iter().zip(&counts).flat_map(|(a, &c)| cells(a, c)).collect()
}

#[cfg_attr(not(test), allow(dead_code))]
/// Target places for `n` windows in order (areas[0] = the main window's monitor).
pub fn layout(areas: &[Area], n: usize) -> Vec<Rect> {
    if areas.is_empty() || n == 0 {
        return vec![];
    }
    let mut out = grid_cells(areas, n);
    let rest = n - out.len();
    let placed = out.clone();
    out.extend(cascade(&areas[0], rest, &placed));
    out
}

/// Places for `count` windows around the windows that keep their place (`kept`): the free cells
/// (covered less than 30 % by kept windows) of the least dense grid that has enough of them, from
/// "kept + count" windows up to what the monitors can hold; then the grid with the most free cells
/// plus cascade. With nothing kept this is the plain layout.
pub fn assign_free(areas: &[Area], kept: &[Rect], count: usize) -> Vec<Rect> {
    if areas.is_empty() || count == 0 {
        return vec![];
    }
    let cap: usize = areas.iter().map(|a| a.capacity()).sum();
    let first_k = kept.len() + count;
    let mut best: Vec<Rect> = Vec::new();
    for k in first_k..=cap.max(first_k) {
        let free: Vec<Rect> = grid_cells(areas, k).into_iter().filter(|c| kept.iter().all(|r| c.overlap(r) < 0.3 * c.area())).collect();
        if free.len() >= count {
            return free.into_iter().take(count).collect();
        }
        if free.len() > best.len() {
            best = free;
        }
    }
    best.truncate(count);
    let taken: Vec<Rect> = kept.iter().chain(best.iter()).copied().collect();
    let rest = count - best.len();
    best.extend(cascade(&areas[0], rest, &taken));
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(w: f64, h: f64, scale: f64) -> Area {
        Area { rect: Rect { x: 0.0, y: 0.0, w, h }, scale }
    }

    #[test]
    fn grids_follow_the_monitor_shape() {
        // Full HD minus a 280 px sidebar and the taskbar.
        let fhd = area(1640.0, 1040.0, 1.0);
        assert_eq!(grid(&fhd, 1), Some((1, 1)));
        assert_eq!(grid(&fhd, 2), Some((2, 1)), "side by side");
        assert_eq!(grid(&fhd, 3), Some((3, 1)));
        assert_eq!(grid(&fhd, 4), Some((2, 2)));
        assert_eq!(grid(&fhd, 5), Some((3, 2)));
        assert_eq!(grid(&fhd, 6), Some((3, 2)));
        assert_eq!(grid(&fhd, 9), Some((3, 3)));
        assert_eq!(grid(&fhd, 10), None, "below the minimum size");
        // Ultrawide 3440×1440 minus the sidebar: columns.
        let uw = area(3160.0, 1400.0, 1.0);
        assert_eq!(grid(&uw, 3), Some((3, 1)));
        assert_eq!(grid(&uw, 4), Some((4, 1)));
        assert_eq!(grid(&uw, 6), Some((3, 2)));
        assert_eq!(grid(&uw, 8), Some((4, 2)));
        // Super ultrawide 5120×1440: six side by side.
        let suw = area(4840.0, 1400.0, 1.0);
        assert_eq!(grid(&suw, 6), Some((6, 1)));
        // 4K at 150 % (physical pixels, scale 1.5): like a 2560×1440 screen.
        let k4 = area(3420.0, 2100.0, 1.5);
        assert_eq!(grid(&k4, 4), Some((2, 2)));
        // Portrait: rows.
        let portrait = area(1080.0, 1880.0, 1.0);
        assert_eq!(grid(&portrait, 2), Some((1, 2)));
    }

    #[test]
    fn cells_fill_the_area_without_holes() {
        let fhd = area(1640.0, 1040.0, 1.0);
        let c = cells(&fhd, 5);
        assert_eq!(c.len(), 5);
        // Last row: 2 windows sharing the full width.
        assert_eq!((c[3].w, c[4].w), (820.0, 820.0));
        assert_eq!(c[4].x + c[4].w, 1640.0);
        let total: f64 = c.iter().map(|r| r.area()).sum();
        assert!((total - fhd.rect.area()).abs() / fhd.rect.area() < 0.01);
        for (i, a) in c.iter().enumerate() {
            for b in &c[i + 1..] {
                assert_eq!(a.overlap(b), 0.0);
            }
        }
    }

    #[test]
    fn several_monitors_comfortable_first_then_denser_then_cascade() {
        let main = area(1640.0, 1040.0, 1.0); // comfortable 4, capacity 9
        let uw = Area { rect: Rect { x: 1920.0, y: 0.0, w: 3440.0, h: 1400.0 }, scale: 1.0 }; // comfortable 8, capacity 28
        assert_eq!((main.comfortable(), main.capacity()), (4, 9));
        assert_eq!((uw.comfortable(), uw.capacity()), (8, 28));
        assert_eq!(distribute(&[main, uw], 3), vec![3, 0]);
        assert_eq!(distribute(&[main, uw], 6), vec![4, 2]);
        assert_eq!(distribute(&[main, uw], 12), vec![4, 8]);
        // Beyond comfortable: both get denser, relative to what each can hold.
        let d = distribute(&[main, uw], 18);
        assert_eq!(d.iter().sum::<usize>(), 18);
        assert!(d[1] > d[0], "{d:?}");
        assert_eq!(distribute(&[main, uw], 40), vec![9, 28], "full: 3 cascaded");
        let l = layout(&[main, uw], 40);
        assert_eq!(l.len(), 40);
        assert!(l[37..].iter().all(|r| r.x < 1640.0), "cascade on the main monitor");
        assert!(l[9..37].iter().all(|r| r.x >= 1920.0), "the others on the ultrawide");
    }

    #[test]
    fn new_windows_take_free_cells_only() {
        let fhd = area(1640.0, 1040.0, 1.0);
        let all = layout(&[fhd], 4); // 2×2
        // One window kept top-left: the 3 others go to the 3 other cells.
        let kept = vec![all[0]];
        let got = assign_free(&[fhd], &kept, 3);
        assert_eq!(got, all[1..].to_vec());
        // Nothing kept: the plain layout.
        assert_eq!(assign_free(&[fhd], &[], 4), all);
        // A kept window on the left half: new windows fill the right half (denser grid if needed).
        let left = Rect { x: 0.0, y: 0.0, w: 820.0, h: 1040.0 };
        let got = assign_free(&[fhd], &[left], 3);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|r| r.overlap(&left) < 0.3 * r.area()), "{got:?}");
        for (i, a) in got.iter().enumerate() {
            for b in &got[i + 1..] {
                assert_eq!(a.overlap(b), 0.0);
            }
        }
    }

    #[test]
    fn full_screen_cascades_never_start_where_another_window_starts() {
        let fhd = area(1640.0, 1040.0, 1.0);
        // The screen covered by kept windows: cascade, at distinct places.
        let kept = layout(&[fhd], 3);
        let got = assign_free(&[fhd], &kept, 4);
        assert_eq!(got.len(), 4);
        let all: Vec<Rect> = kept.iter().chain(got.iter()).copied().collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(!((a.x - b.x).abs() < 16.0 && (a.y - b.y).abs() < 16.0), "same start: {a:?} {b:?}");
            }
        }
        // One window at a time (as when connections open one after another): each new one starts
        // somewhere else.
        let mut taken = kept.clone();
        for _ in 0..6 {
            let r = assign_free(&[fhd], &taken, 1)[0];
            assert!(taken.iter().all(|t| !((t.x - r.x).abs() < 16.0 && (t.y - r.y).abs() < 16.0)), "{r:?}");
            taken.push(r);
        }
    }

    #[test]
    fn a_full_monitor_sends_new_windows_to_the_next_one() {
        let main = area(1640.0, 1040.0, 1.0);
        let second = Area { rect: Rect { x: 1920.0, y: 0.0, w: 1920.0, h: 1040.0 }, scale: 1.0 };
        let kept = layout(&[main], 3); // the main monitor full
        let got = assign_free(&[main, second], &kept, 2);
        assert!(got.iter().all(|r| r.x >= 1920.0), "{got:?}");
    }

    #[test]
    fn same_place_detection() {
        let a = Rect { x: 100.0, y: 100.0, w: 800.0, h: 600.0 };
        assert!(a.same_place(&Rect { x: 110.0, y: 95.0, w: 800.0, h: 610.0 }, 24.0));
        assert!(!a.same_place(&Rect { x: 400.0, y: 100.0, w: 800.0, h: 600.0 }, 24.0));
    }
}
