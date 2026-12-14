//! The water's liquid, in 2D: FLIP (fluid-implicit-particle, as film and
//! Blender's liquid use). The drops carry the water; each step their speeds
//! go onto a grid, the grid is made incompressible (a pressure solve: the
//! water keeps its volume), and the drops take the grid's change in speed
//! back. Then:
//!
//! 1. each drop moves in steps of under its radius (none goes through a
//!    wall), walls holding it with friction and cling;
//! 2. drops on one spot are nudged apart (the grid only sees cells);
//! 3. surface tension: drops a little apart pull together (sheets and
//!    rivulets hold, spray gathers into drops).
//!
//! A body's front (`Film`) is a surface its drops land on and cover: they
//! run down it as liquid, slowed by its skin, held on at its sides and
//! dripping off its edges that face down.
//!
//! Walls are signed distance fields of the masks (`Field`): how far a point
//! is from the solid, smooth, with the direction out of it, so a drop slides
//! along a curve instead of catching on pixel steps. Distances are in
//! canvas pixels, speeds in pixels per frame (60 a second).

use crate::fluid::SphParticle;
use crate::tracker::CollisionMask;

// ---------------------------------------------------------------------------
// Where a mask is: its pixels to the canvas
// ---------------------------------------------------------------------------

/// A 2D affine map: (a x + b y + tx, c x + d y + ty)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Affine {
    #[inline]
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.b * y + self.tx, self.c * x + self.d * y + self.ty)
    }

    fn inverse(&self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-9 {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Affine { a, b, c, d, tx: -(a * self.tx + b * self.ty), ty: -(c * self.tx + d * self.ty) })
    }
}

/// A mask's pixels to the canvas and back, as an affine map fitted at its
/// middle (exact for a move, scale and turn; a 3D tilt's perspective is
/// left out, which a drop doesn't feel)
fn placement(m: &CollisionMask) -> Option<(Affine, Affine)> {
    let (w, h) = (m.width as f32, m.height as f32);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let (cx, cy) = (w * 0.5, h * 0.5);
    let o = m.local_to_world(cx, cy);
    let ex = m.local_to_world(cx + w * 0.5, cy);
    let ey = m.local_to_world(cx, cy + h * 0.5);
    let (a, c) = ((ex.0 - o.0) / (w * 0.5), (ex.1 - o.1) / (w * 0.5));
    let (b, d) = ((ey.0 - o.0) / (h * 0.5), (ey.1 - o.1) / (h * 0.5));
    let to_world = Affine { a, b, c, d, tx: o.0 - (a * cx + b * cy), ty: o.1 - (c * cx + d * cy) };
    let to_local = to_world.inverse()?;
    Some((to_world, to_local))
}

// ---------------------------------------------------------------------------
// A mask as a wall: its signed distance field
// ---------------------------------------------------------------------------

/// How many cells the longer side of a mask's distance field has
const FIELD_CELLS: f32 = 192.0;

/// A mask's signed distance field: at every cell, how far (its own pixels)
/// to the edge of its solid, positive outside it, negative inside. Rebuilt
/// only when its pixels change; a move only moves it.
pub struct Field {
    gw: usize,
    gh: usize,
    /// The mask's pixels per cell
    cell: f32,
    sdf: Vec<f32>,
    /// Open cells with solid on their left and their right (inside a container)
    enclosed: Vec<bool>,
    signature: u64,
    to_world: Affine,
    to_local: Affine,
    /// Canvas pixels per mask pixel
    scale: f32,
    /// Its edges (left, right, top, bottom) it's cut at: solid along them
    cut: [bool; 4],
}

/// Which of a field's edges (left, right, top, bottom) have solid on them
fn cut_edges(sdf: &[f32], gw: usize, gh: usize) -> [bool; 4] {
    let solid = |x: usize, y: usize| sdf[y * gw + x] < 0.0;
    [
        (0..gh).any(|y| solid(0, y)),
        (0..gh).any(|y| solid(gw - 1, y)),
        (0..gw).any(|x| solid(x, 0)),
        (0..gw).any(|x| solid(x, gh - 1)),
    ]
}

impl Field {
    pub fn new(m: &CollisionMask) -> Option<Field> {
        let (to_world, to_local) = placement(m)?;
        let cell = (m.width.max(m.height) as f32 / FIELD_CELLS).max(1.0);
        let gw = ((m.width as f32 / cell).ceil() as usize).max(1);
        let gh = ((m.height as f32 / cell).ceil() as usize).max(1);
        let (bits, signature) = sample(m, gw, gh, cell);
        let (sdf, enclosed) = distances(&bits, gw, gh);
        let scale = (to_world.a * to_world.d - to_world.b * to_world.c).abs().sqrt();
        let cut = cut_edges(&sdf, gw, gh);
        Some(Field { gw, gh, cell, sdf, enclosed, signature, to_world, to_local, scale, cut })
    }

    /// The same mask now: moved, and rebuilt when its pixels changed. False
    /// when it can't be placed (edge-on, empty)
    pub fn update(&mut self, m: &CollisionMask) -> bool {
        let Some((to_world, to_local)) = placement(m) else {
            return false;
        };
        let cell = (m.width.max(m.height) as f32 / FIELD_CELLS).max(1.0);
        let gw = ((m.width as f32 / cell).ceil() as usize).max(1);
        let gh = ((m.height as f32 / cell).ceil() as usize).max(1);
        let (bits, signature) = sample(m, gw, gh, cell);
        if gw != self.gw || gh != self.gh || cell != self.cell || signature != self.signature {
            let (sdf, enclosed) = distances(&bits, gw, gh);
            self.cut = cut_edges(&sdf, gw, gh);
            (self.gw, self.gh, self.cell, self.sdf, self.enclosed, self.signature) = (gw, gh, cell, sdf, enclosed, signature);
        }
        self.to_world = to_world;
        self.to_local = to_local;
        self.scale = (to_world.a * to_world.d - to_world.b * to_world.c).abs().sqrt();
        true
    }

    /// A canvas point in the mask's own pixels
    pub fn to_local(&self, x: f32, y: f32) -> (f32, f32) {
        self.to_local.apply(x, y)
    }

    /// The mask's own pixel on the canvas
    pub fn to_world(&self, lx: f32, ly: f32) -> (f32, f32) {
        self.to_world.apply(lx, ly)
    }

    /// The field at a cell position (cells, fractional), outside the grid
    /// carried on by the distance to it
    fn at(&self, gx: f32, gy: f32) -> f32 {
        let (mx, my) = ((self.gw - 1) as f32, (self.gh - 1) as f32);
        let (cx, cy) = (gx.clamp(0.0, mx), gy.clamp(0.0, my));
        // Past an edge it's cut at (solid along it: a body cut off at the
        // bottom of its picture), it goes on beyond it, as at that edge;
        // past an open edge, open, further away
        let [left, right, top, bottom] = self.cut;
        let ox = if (gx < cx && left) || (gx > cx && right) { 0.0 } else { gx - cx };
        let oy = if (gy < cy && top) || (gy > cy && bottom) { 0.0 } else { gy - cy };
        let outside = (ox * ox + oy * oy).sqrt();
        let (x0, y0) = (cx.floor() as usize, cy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.gw - 1), (y0 + 1).min(self.gh - 1));
        let (fx, fy) = (cx - x0 as f32, cy - y0 as f32);
        let v = |x: usize, y: usize| self.sdf[y * self.gw + x];
        let top = v(x0, y0) + (v(x1, y0) - v(x0, y0)) * fx;
        let bottom = v(x0, y1) + (v(x1, y1) - v(x0, y1)) * fx;
        top + (bottom - top) * fy + outside
    }

    fn cell_of(&self, x: f32, y: f32) -> (f32, f32) {
        let (lx, ly) = self.to_local.apply(x, y);
        (lx / self.cell - 0.5, ly / self.cell - 0.5)
    }

    /// How far the canvas point is from the solid (canvas pixels; negative inside)
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        let (gx, gy) = self.cell_of(x, y);
        self.at(gx, gy) * self.cell * self.scale
    }

    /// The way out of the solid at a canvas point (unit, canvas)
    pub fn normal(&self, x: f32, y: f32) -> (f32, f32) {
        let (gx, gy) = self.cell_of(x, y);
        let (dx, dy) = (self.at(gx + 1.0, gy) - self.at(gx - 1.0, gy), self.at(gx, gy + 1.0) - self.at(gx, gy - 1.0));
        // A gradient turns with the inverse transpose of the map
        let t = &self.to_local;
        let (nx, ny) = (t.a * dx + t.c * dy, t.b * dx + t.d * dy);
        let len = (nx * nx + ny * ny).sqrt();
        if len < 1e-6 { (0.0, -1.0) } else { (nx / len, ny / len) }
    }

    /// Inside a container, for a drop that may be right against its wall
    /// (where the nearest cell can be the wall's own): the side of the wall
    /// it's on, looked at from a little off it
    pub fn enclosed_off_wall(&self, x: f32, y: f32) -> bool {
        let back = 1.5 * self.cell * self.scale - self.distance(x, y);
        if back <= 0.0 {
            return self.enclosed(x, y);
        }
        let (nx, ny) = self.normal(x, y);
        self.enclosed(x + nx * back, y + ny * back)
    }

    /// Inside a container: open, with the solid on its left and its right
    pub fn enclosed(&self, x: f32, y: f32) -> bool {
        let (gx, gy) = self.cell_of(x, y);
        let (ix, iy) = (gx.round(), gy.round());
        if ix < 0.0 || iy < 0.0 || ix >= self.gw as f32 || iy >= self.gh as f32 {
            return false;
        }
        self.enclosed[iy as usize * self.gw + ix as usize]
    }
}

/// The mask on a grid of cells (each cell its middle pixel), and a
/// signature of it (FNV-1a) to tell when it changed
fn sample(m: &CollisionMask, gw: usize, gh: usize, cell: f32) -> (Vec<bool>, u64) {
    let mut bits = Vec::with_capacity(gw * gh);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for gy in 0..gh {
        let ly = ((gy as f32 + 0.5) * cell) as u32;
        for gx in 0..gw {
            let lx = ((gx as f32 + 0.5) * cell) as u32;
            let solid = m.is_solid_local(lx, ly);
            bits.push(solid);
            hash = (hash ^ solid as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (bits, hash ^ ((gw as u64) << 32) ^ gh as u64)
}

/// Each cell's signed distance to the solid's edge (cells), and the open
/// cells between solid on the left and on the right
fn distances(bits: &[bool], gw: usize, gh: usize) -> (Vec<f32>, Vec<bool>) {
    let to_solid = squared_distances(bits, gw, gh, true);
    let to_open = squared_distances(bits, gw, gh, false);
    let sdf = bits
        .iter()
        .enumerate()
        .map(|(i, &solid)| {
            if solid {
                -(to_open[i].sqrt() - 0.5).max(0.0)
            } else {
                (to_solid[i].sqrt() - 0.5).clamp(0.0, 1e5)
            }
        })
        .collect();
    let mut enclosed = vec![false; gw * gh];
    for y in 0..gh {
        let row = &bits[y * gw..(y + 1) * gw];
        if let (Some(first), Some(last)) = (row.iter().position(|&s| s), row.iter().rposition(|&s| s)) {
            for x in first..=last {
                enclosed[y * gw + x] = !row[x];
            }
        }
    }
    (sdf, enclosed)
}

/// Squared distance from every cell to the nearest cell that is `solid`
/// (exact Euclidean: Felzenszwalb & Huttenlocher's two 1D passes)
fn squared_distances(bits: &[bool], gw: usize, gh: usize, solid: bool) -> Vec<f32> {
    const FAR: f32 = 1e10;
    let mut grid: Vec<f32> = bits.iter().map(|&b| if b == solid { 0.0 } else { FAR }).collect();
    let n = gw.max(gh);
    let (mut f, mut out, mut v, mut z) = (vec![0.0f32; n], vec![0.0f32; n], vec![0usize; n], vec![0.0f32; n + 1]);
    for x in 0..gw {
        for y in 0..gh {
            f[y] = grid[y * gw + x];
        }
        edt_1d(&f[..gh], &mut out[..gh], &mut v, &mut z);
        for y in 0..gh {
            grid[y * gw + x] = out[y];
        }
    }
    for y in 0..gh {
        f[..gw].copy_from_slice(&grid[y * gw..(y + 1) * gw]);
        edt_1d(&f[..gw], &mut out[..gw], &mut v, &mut z);
        grid[y * gw..(y + 1) * gw].copy_from_slice(&out[..gw]);
    }
    grid
}

/// One row of squared distances: the lower envelope of parabolas
fn edt_1d(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * q as f32 - 2.0 * p as f32);
            if s <= z[k] && k > 0 {
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let p = v[k];
        d[q] = (q as f32 - p as f32).powi(2) + f[p];
    }
}

// ---------------------------------------------------------------------------
// Walls
// ---------------------------------------------------------------------------

/// A solid the water meets
#[derive(Clone, Copy)]
pub enum Shape<'a> {
    /// A mask (the avatar, a jar)
    Mask(&'a Field),
    /// A target without a mask: an ellipse round its middle
    Ellipse { cx: f32, cy: f32, a: f32, b: f32 },
    /// An invisible floor: solid below `y` (the screen's bottom edge)
    Floor { y: f32 },
}

impl Shape<'_> {
    /// How far from it (canvas pixels; negative inside)
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        match self {
            Shape::Floor { y: floor } => floor - y,
            Shape::Mask(f) => f.distance(x, y),
            Shape::Ellipse { cx, cy, a, b } => {
                // Inigo Quilez's ellipse distance estimate
                let (px, py) = (x - cx, y - cy);
                let k0 = ((px / a).powi(2) + (py / b).powi(2)).sqrt();
                let k1 = ((px / (a * a)).powi(2) + (py / (b * b)).powi(2)).sqrt();
                if k1 < 1e-6 { -a.min(*b) } else { k0 * (k0 - 1.0) / k1 }
            }
        }
    }

    /// The way out of it (unit)
    pub fn normal(&self, x: f32, y: f32) -> (f32, f32) {
        match self {
            Shape::Floor { .. } => (0.0, -1.0),
            Shape::Mask(f) => f.normal(x, y),
            Shape::Ellipse { cx, cy, a, b } => {
                let (nx, ny) = ((x - cx) / (a * a), (y - cy) / (b * b));
                let len = (nx * nx + ny * ny).sqrt();
                if len < 1e-9 { (0.0, -1.0) } else { (nx / len, ny / len) }
            }
        }
    }
}

/// A wall: its shape, which drops it holds (by their `drip_behavior`),
/// and how it treats water on it
#[derive(Clone, Copy)]
pub struct Wall<'a> {
    pub shape: Shape<'a>,
    pub holds: fn(u8) -> bool,
    /// The share of its speed along the wall a drop touching it loses each frame
    pub friction: f32,
    /// How hard it pulls a drop touching it (pixels/frame²): water clings to skin
    pub adhesion: f32,
}

/// A body's front that its drops land on and cover (seen from the front,
/// the body is a surface, not only an outline): a drop arriving on it loses
/// most of its speed; on it, the water runs down slowed by the skin, held
/// on near the body's edges, except where they face down: there it drips off
#[derive(Clone, Copy)]
pub struct Film<'a> {
    pub shape: Shape<'a>,
    pub holds: fn(u8) -> bool,
    /// The share of its speed water on it loses each frame (the skin's drag)
    pub drag: f32,
    /// How hard its edges hold the water on (pixels/frame²)
    pub cling: f32,
    /// The share of its speed a drop loses landing on it
    pub landing: f32,
}

// ---------------------------------------------------------------------------
// The liquid
// ---------------------------------------------------------------------------

/// A grid cell, in drop radii (about two drops to a cell at rest)
const CELL: f32 = 2.5;
/// The most cells the grid has (a liquid spread far gets bigger cells)
const MOST_CELLS: usize = 160_000;
/// FLIP's share of the drops' new speed (the rest is PIC, the grid's own):
/// lively water at 0 viscosity, calmer with the slider
const FLIP_PER_VISCOSITY: f32 = 0.12;
/// How far a body's cling reaches, in drop radii: a sheet leaving a
/// shoulder is drawn round it rather than flung straight off
const CLING_REACH: f32 = 3.0;
/// How fast water packed too tight spreads back out (a share of its excess
/// per frame): the volume kept
const SPREAD: f32 = 0.3;
/// The pressure solve
const PCG_ITERATIONS: usize = 100;
const PCG_TOLERANCE: f64 = 1e-4;
/// Drops closer than this (in radii) are nudged apart: no two on one spot
const SEPARATION: f32 = 1.5;
/// The fastest a drop goes (pixels/frame)
pub const MAX_SPEED: f32 = 30.0;
/// How far past its radius a wall pushes a drop back out (pixels)
const WALL_MARGIN: f32 = 1.0;
/// Surface tension: drops between rest spacing (2 radii) and this many
/// radii apart pull together, hardest midway
const TENSION_REACH: f32 = 4.0;
/// Its pull at the slider's 1, per neighbour (pixels/frame²)
const TENSION_STRENGTH: f32 = 0.15;

/// The water's settings
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// A drop's radius: how close a wall gets, half the rest spacing (canvas pixels)
    pub radius: f32,
    /// How far the drops' middles keep from a mask's edge (canvas pixels)
    pub wall_gap: f32,
    /// Pixels/frame², down
    pub gravity: f32,
    /// The redeem's Viscosity slider (0 to 2)
    pub viscosity: f32,
    /// The redeem's Splash slider (0 to 1): FLIP's share of the drops' new
    /// speed, the rest the grid's own (PIC). High: lively, splashing
    /// water; low: calm, syrupy
    pub splash: f32,
    /// The redeem's Pressure slider (0 to 1.8): how much of the solved
    /// pressure is applied. 1: water can't be squeezed; less: squishy, it
    /// compresses as it piles up; more: springy, it rebounds
    pub pressure: f32,
    /// The redeem's Surface Tension slider (0 to 3): how hard the water
    /// holds together (sheets, rivulets, drops gathering)
    pub tension: f32,
}

/// What each drop met this frame
#[derive(Clone, Copy, Debug, Default)]
pub struct Met {
    /// It's resting on the invisible floor (not counted as a wall it met)
    pub floor: bool,
    /// The walls (by their index) it touched: bit i for wall i
    pub walls: u8,
    /// Its speed just before it first touched one this frame
    pub speed_before: f32,
}

/// Drops near each other: a grid of `h` cells, each drop's neighbours listed
struct Neighbours {
    start: Vec<u32>,
    list: Vec<u32>,
}

impl Neighbours {
    fn find(pos: &[(f32, f32)], h: f32) -> Neighbours {
        let n = pos.len();
        let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in pos {
            minx = minx.min(x);
            miny = miny.min(y);
            maxx = maxx.max(x);
            maxy = maxy.max(y);
        }
        // Cells at least `h` across (a drop's neighbours are in the 3 x 3 round
        // it), wider when the drops are spread far: at most 1024 a side
        let size = h.max((maxx - minx) / 1024.0).max((maxy - miny) / 1024.0);
        let nx = ((maxx - minx) / size) as usize + 1;
        let ny = ((maxy - miny) / size) as usize + 1;
        let cell = |x: f32, y: f32| {
            let cx = (((x - minx) / size) as usize).min(nx - 1);
            let cy = (((y - miny) / size) as usize).min(ny - 1);
            (cx, cy)
        };
        // Counting sort of the drops by cell
        let mut count = vec![0u32; nx * ny + 1];
        let cells: Vec<(usize, usize)> = pos.iter().map(|&(x, y)| cell(x, y)).collect();
        for &(cx, cy) in &cells {
            count[cy * nx + cx + 1] += 1;
        }
        for i in 1..count.len() {
            count[i] += count[i - 1];
        }
        let mut fill = count.clone();
        let mut sorted = vec![0u32; n];
        for (i, &(cx, cy)) in cells.iter().enumerate() {
            let c = cy * nx + cx;
            sorted[fill[c] as usize] = i as u32;
            fill[c] += 1;
        }
        let h2 = h * h;
        let mut start = Vec::with_capacity(n + 1);
        let mut list = Vec::with_capacity(n * 8);
        for (i, &(cx, cy)) in cells.iter().enumerate() {
            start.push(list.len() as u32);
            let (px, py) = pos[i];
            for gy in cy.saturating_sub(1)..=(cy + 1).min(ny - 1) {
                for gx in cx.saturating_sub(1)..=(cx + 1).min(nx - 1) {
                    let c = gy * nx + gx;
                    for &j in &sorted[count[c] as usize..count[c + 1] as usize] {
                        if j as usize != i {
                            let (dx, dy) = (pos[j as usize].0 - px, pos[j as usize].1 - py);
                            if dx * dx + dy * dy < h2 {
                                list.push(j);
                            }
                        }
                    }
                }
            }
        }
        start.push(list.len() as u32);
        Neighbours { start, list }
    }

    #[inline]
    fn of(&self, i: usize) -> &[u32] {
        &self.list[self.start[i] as usize..self.start[i + 1] as usize]
    }
}

/// The four corners round grid point (gx, gy) of a `w` x `h` array, and
/// their bilinear weights
#[inline]
fn corners(gx: f32, gy: f32, w: usize, h: usize) -> [(usize, f32); 4] {
    let gx = gx.clamp(0.0, w as f32 - 1.001);
    let gy = gy.clamp(0.0, h as f32 - 1.001);
    let (i, j) = (gx as usize, gy as usize);
    let (fx, fy) = (gx - i as f32, gy - j as f32);
    let k = j * w + i;
    [(k, (1.0 - fx) * (1.0 - fy)), (k + 1, fx * (1.0 - fy)), (k + w, (1.0 - fx) * fy), (k + w + 1, fx * fy)]
}

#[inline]
fn bilinear(a: &[f32], gx: f32, gy: f32, w: usize, h: usize) -> f32 {
    corners(gx, gy, w, h).iter().map(|&(k, wt)| a[k] * wt).sum()
}

/// Spreads known values (`known`) of a `w` x `h` array into the unknown ones
/// beside them, `layers` deep: the grid's speed carried a little past the water
fn extrapolate(a: &mut [f32], known: &mut [bool], w: usize, h: usize, layers: usize) {
    for _ in 0..layers {
        let was = known.to_vec();
        for j in 0..h {
            for i in 0..w {
                let k = j * w + i;
                if was[k] {
                    continue;
                }
                let (mut sum, mut count) = (0.0f32, 0);
                if i > 0 && was[k - 1] { sum += a[k - 1]; count += 1; }
                if i + 1 < w && was[k + 1] { sum += a[k + 1]; count += 1; }
                if j > 0 && was[k - w] { sum += a[k - w]; count += 1; }
                if j + 1 < h && was[k + w] { sum += a[k + w]; count += 1; }
                if count > 0 {
                    a[k] = sum / count as f32;
                    known[k] = true;
                }
            }
        }
    }
}

/// The water's grid (a MAC grid: speeds across each cell's sides)
struct Grid {
    nx: usize,
    ny: usize,
    dx: f32,
    ox: f32,
    oy: f32,
    /// Speed across the vertical sides ((nx + 1) x ny) and horizontal ones (nx x (ny + 1))
    u: Vec<f32>,
    v: Vec<f32>,
    solid: Vec<bool>,
    fluid: Vec<bool>,
    /// The water in each cell, in drops
    count: Vec<f32>,
}

impl Grid {
    /// Over the drops `pos` (with a margin), cells `dx` across; solid where a
    /// wall of `walls` is
    fn new(pos: &[(f32, f32)], dx: f32, walls: &[&Wall]) -> Grid {
        let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in pos {
            minx = minx.min(x);
            miny = miny.min(y);
            maxx = maxx.max(x);
            maxy = maxy.max(y);
        }
        let mut dx = dx;
        let (w, h) = (maxx - minx, maxy - miny);
        // Bigger cells for a liquid spread far
        while ((w / dx) as usize + 7) * ((h / dx) as usize + 7) > MOST_CELLS {
            dx *= 1.25;
        }
        let nx = (w / dx) as usize + 7;
        let ny = (h / dx) as usize + 7;
        let (ox, oy) = (minx - 3.0 * dx, miny - 3.0 * dx);
        let mut solid = vec![false; nx * ny];
        if !walls.is_empty() {
            // Only the cells within two of a drop matter (the rest are air the
            // water never reaches this step)
            let mut near = vec![false; nx * ny];
            for &(x, y) in pos {
                let (ci, cj) = (((x - ox) / dx) as usize, ((y - oy) / dx) as usize);
                for j in cj.saturating_sub(2)..(cj + 3).min(ny) {
                    for i in ci.saturating_sub(2)..(ci + 3).min(nx) {
                        near[j * nx + i] = true;
                    }
                }
            }
            for c in 0..nx * ny {
                if near[c] {
                    let (x, y) = (ox + ((c % nx) as f32 + 0.5) * dx, oy + ((c / nx) as f32 + 0.5) * dx);
                    solid[c] = walls.iter().any(|wall| wall.shape.distance(x, y) < 0.0);
                }
            }
        }
        Grid {
            nx,
            ny,
            dx,
            ox,
            oy,
            u: vec![0.0; (nx + 1) * ny],
            v: vec![0.0; nx * (ny + 1)],
            solid,
            fluid: vec![false; nx * ny],
            count: vec![0.0; nx * ny],
        }
    }

    /// (x, y) in cells
    #[inline]
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.ox) / self.dx, (y - self.oy) / self.dx)
    }

    #[inline]
    fn is_solid(&self, i: isize, j: isize) -> bool {
        i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny && self.solid[j as usize * self.nx + i as usize]
    }

    #[inline]
    fn is_fluid(&self, i: isize, j: isize) -> bool {
        i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny && self.fluid[j as usize * self.nx + i as usize]
    }

    /// The grid's speed at (x, y)
    fn speed(&self, u: &[f32], v: &[f32], x: f32, y: f32) -> (f32, f32) {
        let (gx, gy) = self.at(x, y);
        (bilinear(u, gx, gy - 0.5, self.nx + 1, self.ny), bilinear(v, gx - 0.5, gy, self.nx, self.ny + 1))
    }

    /// The drops' speeds onto the grid; which cells hold water
    fn take(&mut self, pos: &[(f32, f32)], vel: &[(f32, f32)]) {
        let (nx, ny) = (self.nx, self.ny);
        let mut wu = vec![0.0f32; self.u.len()];
        let mut wv = vec![0.0f32; self.v.len()];
        for (&(x, y), &(vx, vy)) in pos.iter().zip(vel) {
            let (gx, gy) = self.at(x, y);
            for (k, w) in corners(gx, gy - 0.5, nx + 1, ny) {
                self.u[k] += vx * w;
                wu[k] += w;
            }
            for (k, w) in corners(gx - 0.5, gy, nx, ny + 1) {
                self.v[k] += vy * w;
                wv[k] += w;
            }
            for (k, w) in corners(gx - 0.5, gy - 0.5, nx, ny) {
                self.count[k] += w;
            }
            let (ci, cj) = ((gx as usize).min(nx - 1), (gy as usize).min(ny - 1));
            if !self.solid[cj * nx + ci] {
                self.fluid[cj * nx + ci] = true;
            }
        }
        for (a, w) in self.u.iter_mut().zip(&wu) {
            if *w > 1e-6 { *a /= w; }
        }
        for (a, w) in self.v.iter_mut().zip(&wv) {
            if *w > 1e-6 { *a /= w; }
        }
    }

    /// No water goes across a wall's side
    fn stop_at_walls(&mut self) {
        let (nx, ny) = (self.nx, self.ny);
        for j in 0..ny {
            for i in 0..=nx {
                if self.is_solid(i as isize - 1, j as isize) || self.is_solid(i as isize, j as isize) {
                    self.u[j * (nx + 1) + i] = 0.0;
                }
            }
        }
        for j in 0..=ny {
            for i in 0..nx {
                if self.is_solid(i as isize, j as isize - 1) || self.is_solid(i as isize, j as isize) {
                    self.v[j * nx + i] = 0.0;
                }
            }
        }
    }

    /// Incompressible: the pressure that takes the water's divergence away
    /// (and spreads water packed past `rest` drops a cell back out), applied
    fn project(&mut self, rest: f32, pressure: f32) {
        let (nx, ny) = (self.nx, self.ny);
        let n = nx * ny;
        // The system: each water cell's open sides (diagonal) and its water
        // neighbours (-1, to the right and below)
        let mut diag = vec![0.0f64; n];
        let mut right = vec![0.0f64; n];
        let mut below = vec![0.0f64; n];
        let mut b = vec![0.0f64; n];
        for j in 0..ny {
            for i in 0..nx {
                let c = j * nx + i;
                if !self.fluid[c] {
                    continue;
                }
                let (ii, jj) = (i as isize, j as isize);
                let mut open = 0.0;
                for (a, bb) in [(ii - 1, jj), (ii + 1, jj), (ii, jj - 1), (ii, jj + 1)] {
                    if !self.is_solid(a, bb) {
                        open += 1.0;
                    }
                }
                diag[c] = open;
                if self.is_fluid(ii + 1, jj) {
                    right[c] = -1.0;
                }
                if self.is_fluid(ii, jj + 1) {
                    below[c] = -1.0;
                }
                let div = self.u[j * (nx + 1) + i + 1] - self.u[j * (nx + 1) + i] + self.v[(j + 1) * nx + i] - self.v[j * nx + i];
                let excess = (self.count[c] / rest - 1.0).clamp(0.0, 1.0);
                b[c] = (-div + excess * self.dx * SPREAD) as f64;
            }
        }
        // The water's cells, in raster order
        let cells: Vec<usize> = (0..n).filter(|&c| self.fluid[c]).collect();
        // MIC(0): the preconditioner
        let mut pre = vec![0.0f64; n];
        for &c in &cells {
            {
                let (i, j) = (c % nx, c / nx);
                let (mut e, l, u) = (diag[c], if i > 0 { c - 1 } else { c }, if j > 0 { c - nx } else { c });
                let (ri, bi) = (if i > 0 { right[l] * pre[l] } else { 0.0 }, if j > 0 { below[u] * pre[u] } else { 0.0 });
                e -= ri * ri + bi * bi;
                let tau = 0.97;
                let li = if i > 0 { right[l] * below[l] * pre[l] * pre[l] } else { 0.0 };
                let uj = if j > 0 { below[u] * right[u] * pre[u] * pre[u] } else { 0.0 };
                e -= tau * (li + uj);
                if e < 0.25 * diag[c] {
                    e = diag[c];
                }
                pre[c] = if e > 1e-12 { 1.0 / e.sqrt() } else { 0.0 };
            }
        }
        // (vectors over all cells, zero off the water: only the water's are touched)
        let apply = |r: &[f64], q: &mut [f64], z: &mut [f64]| {
            for &c in &cells {
                let (i, j) = (c % nx, c / nx);
                let mut t = r[c];
                if i > 0 { t -= right[c - 1] * pre[c - 1] * q[c - 1]; }
                if j > 0 { t -= below[c - nx] * pre[c - nx] * q[c - nx]; }
                q[c] = t * pre[c];
            }
            for &c in cells.iter().rev() {
                let (i, j) = (c % nx, c / nx);
                let mut t = q[c];
                if i + 1 < nx { t -= right[c] * pre[c] * z[c + 1]; }
                if j + 1 < ny { t -= below[c] * pre[c] * z[c + nx]; }
                z[c] = t * pre[c];
            }
        };
        let multiply = |s: &[f64], out: &mut [f64]| {
            for &c in &cells {
                let (i, j) = (c % nx, c / nx);
                let mut t = diag[c] * s[c];
                if i + 1 < nx { t += right[c] * s[c + 1]; }
                if i > 0 { t += right[c - 1] * s[c - 1]; }
                if j + 1 < ny { t += below[c] * s[c + nx]; }
                if j > 0 { t += below[c - nx] * s[c - nx]; }
                out[c] = t;
            }
        };
        let dot = |a: &[f64], b: &[f64]| -> f64 { cells.iter().map(|&c| a[c] * b[c]).sum() };
        // Conjugate gradients
        let mut p = vec![0.0f64; n];
        let mut r = b;
        let largest = cells.iter().fold(0.0f64, |m, &c| m.max(r[c].abs()));
        if largest > 1e-9 {
            let mut q = vec![0.0f64; n];
            let mut z = vec![0.0f64; n];
            apply(&r, &mut q, &mut z);
            let mut s = z.clone();
            let mut sigma = dot(&z, &r);
            let tolerance = PCG_TOLERANCE * largest.max(1.0);
            for _ in 0..PCG_ITERATIONS {
                multiply(&s, &mut z);
                let sz = dot(&s, &z);
                if sz.abs() < 1e-30 {
                    break;
                }
                let alpha = sigma / sz;
                for &c in &cells {
                    p[c] += alpha * s[c];
                    r[c] -= alpha * z[c];
                }
                if cells.iter().fold(0.0f64, |m, &c| m.max(r[c].abs())) < tolerance {
                    break;
                }
                apply(&r, &mut q, &mut z);
                let sigma_new = dot(&z, &r);
                let beta = sigma_new / sigma;
                for &c in &cells {
                    s[c] = z[c] + beta * s[c];
                }
                sigma = sigma_new;
            }
        }
        // The pressure applied
        let pr = |i: isize, j: isize| -> f32 {
            if i >= 0 && j >= 0 && (i as usize) < nx && (j as usize) < ny { p[j as usize * nx + i as usize] as f32 * pressure } else { 0.0 }
        };
        for j in 0..ny {
            for i in 0..=nx {
                let (ii, jj) = (i as isize, j as isize);
                if self.is_solid(ii - 1, jj) || self.is_solid(ii, jj) {
                    continue;
                }
                if self.is_fluid(ii - 1, jj) || self.is_fluid(ii, jj) {
                    self.u[j * (nx + 1) + i] -= pr(ii, jj) - pr(ii - 1, jj);
                }
            }
        }
        for j in 0..=ny {
            for i in 0..nx {
                let (ii, jj) = (i as isize, j as isize);
                if self.is_solid(ii, jj - 1) || self.is_solid(ii, jj) {
                    continue;
                }
                if self.is_fluid(ii, jj - 1) || self.is_fluid(ii, jj) {
                    self.v[j * nx + i] -= pr(ii, jj) - pr(ii, jj - 1);
                }
            }
        }
    }

    /// The sides beside water (and not a wall's): where the grid's speed is known
    fn known(&self) -> (Vec<bool>, Vec<bool>) {
        let (nx, ny) = (self.nx, self.ny);
        let mut ku = vec![false; self.u.len()];
        let mut kv = vec![false; self.v.len()];
        for j in 0..ny {
            for i in 0..=nx {
                let (ii, jj) = (i as isize, j as isize);
                ku[j * (nx + 1) + i] = (self.is_fluid(ii - 1, jj) || self.is_fluid(ii, jj)) && !self.is_solid(ii - 1, jj) && !self.is_solid(ii, jj);
            }
        }
        for j in 0..=ny {
            for i in 0..nx {
                let (ii, jj) = (i as isize, j as isize);
                kv[j * nx + i] = (self.is_fluid(ii, jj - 1) || self.is_fluid(ii, jj)) && !self.is_solid(ii, jj - 1) && !self.is_solid(ii, jj);
            }
        }
        (ku, kv)
    }
}

/// Walls hold the drops they hold (none within `gap` of a mask's edge, nor
/// its radius `r` of the floor), with friction
/// and cling over `dt` frames; what each drop touched goes in `met`
fn hold(drops: &mut [SphParticle], met: &mut [Met], walls: &[Wall], r: f32, gap: f32, dt: f32) {
    for (i, p) in drops.iter_mut().enumerate() {
        hold_one(p, &mut met[i], walls, r, gap, dt);
    }
}

fn hold_one(p: &mut SphParticle, met: &mut Met, walls: &[Wall], r: f32, gap: f32, dt: f32) {
    {
        for (w, wall) in walls.iter().enumerate() {
            if !(wall.holds)(p.drip_behavior) {
                continue;
            }
            let d = wall.shape.distance(p.x, p.y);
            let off = if matches!(wall.shape, Shape::Floor { .. }) { r } else { gap };
            if wall.adhesion > 0.0 && dt > 0.0 && d < off + r * (CLING_REACH - 1.0) {
                // Drawn to it: full on it, none at the cling's reach
                let (nx, ny) = wall.shape.normal(p.x, p.y);
                let pull = wall.adhesion * dt * (1.0 - (d - off) / (r * (CLING_REACH - 1.0))).clamp(0.0, 1.0);
                p.vx -= nx * pull;
                p.vy -= ny * pull;
            }
            if d < off + (r * 0.25).max(WALL_MARGIN) {
                let (nx, ny) = wall.shape.normal(p.x, p.y);
                if d < off + WALL_MARGIN {
                    // Out to its gap and a pixel's margin (the distance
                    // field is a little coarser than the mask's pixels)
                    p.x += nx * (off + WALL_MARGIN - d);
                    p.y += ny * (off + WALL_MARGIN - d);
                }
                if matches!(wall.shape, Shape::Floor { .. }) {
                    met.floor = true;
                } else {
                    if met.walls == 0 {
                        met.speed_before = (p.vx * p.vx + p.vy * p.vy).sqrt();
                    }
                    met.walls |= 1 << w.min(7);
                }
                // Its speed into the wall is gone, along it slowed by friction
                let along = p.vx * nx + p.vy * ny;
                let (tx, ty) = (p.vx - along * nx, p.vy - along * ny);
                let keep = (1.0 - wall.friction).powf(dt);
                let out = along.max(0.0);
                p.vx = tx * keep + nx * out;
                p.vy = ty * keep + ny * out;
            }
        }
    }
}

/// Moves the water `frames` frames on (1 = a 60th of a second): FLIP. The
/// drops carry the water; each substep their speeds go onto a grid, the
/// grid is made incompressible (a pressure solve), and the drops take the
/// grid's change in speed back
pub fn simulate(drops: &mut [SphParticle], frames: f32, settings: &Settings, walls: &[Wall], film: Option<&Film>) -> Vec<Met> {
    let n = drops.len();
    let mut met = vec![Met::default(); n];
    if n == 0 || frames <= 0.0 {
        return met;
    }
    let r = settings.radius.max(1.0);
    let gap = settings.wall_gap.max(0.0);
    // The longest move between two looks at the walls
    let stride = 0.9 * gap.clamp(0.5 * r, r);
    let g = settings.gravity;
    let dx = CELL * r;
    let flip = (settings.splash.clamp(0.0, 0.99) - settings.viscosity.clamp(0.0, 2.0) * FLIP_PER_VISCOSITY).clamp(0.0, 0.99);

    // Steps: the grid's, no drop crossing more than a cell in one; within
    // each, moves of under a radius (no drop goes through a wall)
    let fastest = (drops.iter().map(|p| (p.vx * p.vx + p.vy * p.vy).sqrt()).fold(0.0f32, f32::max) + g.abs() * frames).min(MAX_SPEED);
    let substeps = ((fastest * frames) / dx).ceil().clamp(1.0, 4.0) as usize;
    let dt = frames / substeps as f32;

    let mut on_grid: Vec<usize> = Vec::with_capacity(n);
    // The drops already on a body's front (from the last frame: `touching`)
    let mut landed: Vec<bool> = drops.iter().map(|p| p.touching).collect();
    for _ in 0..substeps {
        // Gravity; the water on a body's front
        for (i, p) in drops.iter_mut().enumerate() {
            p.vy += g * dt;
            if let Some(f) = film {
                if !(f.holds)(p.drip_behavior) {
                    continue;
                }
                let d = f.shape.distance(p.x, p.y);
                if d >= 0.0 {
                    continue;
                }
                // Landing on it: it hit the body
                if !landed[i] {
                    landed[i] = true;
                    p.vx *= 1.0 - f.landing;
                    p.vy *= 1.0 - f.landing;
                }
                // Running down it, the skin dragging
                let keep = (1.0 - f.drag).clamp(0.0, 1.0).powf(dt);
                p.vx *= keep;
                p.vy *= keep;
                // Held on near its edges (round a shoulder, an arm's side),
                // not where they face down (it drips off there)
                let reach = CLING_REACH * 2.0 * r;
                if -d < reach && f.cling > 0.0 {
                    let (nx, ny) = f.shape.normal(p.x, p.y);
                    let held = (1.0 - ny.max(0.0)) * (1.0 + d / reach);
                    let pull = f.cling * dt * held;
                    p.vx -= nx * pull;
                    p.vy -= ny * pull;
                    // Not off over a side it's held at
                    let out = p.vx * nx + p.vy * ny;
                    if out > 0.0 {
                        p.vx -= nx * out * held;
                        p.vy -= ny * out * held;
                    }
                }
            }
        }

        // The drops in the water: not inside a wall that lets them through
        // (a film over a body's front, a drop spilled past a jar)
        on_grid.clear();
        for (i, p) in drops.iter().enumerate() {
            let passing = walls.iter().any(|w| !(w.holds)(p.drip_behavior) && w.shape.distance(p.x, p.y) < 0.0);
            if !passing {
                on_grid.push(i);
            }
        }
        // A drop alone (spray, no water near it) flies on its own: the
        // grid is only over the water
        if on_grid.len() > 1 {
            let pos: Vec<(f32, f32)> = on_grid.iter().map(|&i| (drops[i].x, drops[i].y)).collect();
            let near = Neighbours::find(&pos, 2.0 * dx);
            let mut k = 0;
            on_grid.retain(|_| {
                k += 1;
                !near.of(k - 1).is_empty()
            });
        }
        // A wall is the grid's where it holds most of that water
        let grid_walls: Vec<&Wall> = walls
            .iter()
            .filter(|w| 2 * on_grid.iter().filter(|&&i| (w.holds)(drops[i].drip_behavior)).count() >= on_grid.len())
            .collect();

        if !on_grid.is_empty() {
            let pos: Vec<(f32, f32)> = on_grid.iter().map(|&i| (drops[i].x, drops[i].y)).collect();
            // The speed they had before gravity this substep: FLIP's change includes it
            let vel: Vec<(f32, f32)> = on_grid.iter().map(|&i| (drops[i].vx, drops[i].vy - g * dt)).collect();
            let mut grid = Grid::new(&pos, dx, &grid_walls);
            grid.take(&pos, &vel);
            grid.stop_at_walls();
            let (mut old_u, mut old_v) = (grid.u.clone(), grid.v.clone());
            for a in grid.v.iter_mut() {
                *a += g * dt;
            }
            grid.stop_at_walls();
            // Drops at rest are `2r` apart, hexagonally packed: this many a cell
            let rest = grid.dx * grid.dx / (2.0 * 3f32.sqrt() * r * r);
            grid.project(rest, settings.pressure.clamp(0.0, 1.8));
            let (ku, kv) = grid.known();
            let (nx, ny) = (grid.nx, grid.ny);
            let (mut a, mut b) = (ku.clone(), kv.clone());
            extrapolate(&mut grid.u, &mut a, nx + 1, ny, 3);
            extrapolate(&mut grid.v, &mut b, nx, ny + 1, 3);
            let (mut a, mut b) = (ku, kv);
            extrapolate(&mut old_u, &mut a, nx + 1, ny, 3);
            extrapolate(&mut old_v, &mut b, nx, ny + 1, 3);
            // The drops take the grid's change (FLIP) and its speed (PIC)
            for (k, &i) in on_grid.iter().enumerate() {
                let (x, y) = pos[k];
                let (pu, pv) = grid.speed(&grid.u, &grid.v, x, y);
                let (ou, ov) = grid.speed(&old_u, &old_v, x, y);
                let (fu, fv) = (vel[k].0 + pu - ou, vel[k].1 + pv - ov);
                drops[i].vx = flip * fu + (1.0 - flip) * pu;
                drops[i].vy = flip * fv + (1.0 - flip) * pv;
            }
        }

        // Moved, each drop in moves of under its radius (by its own speed:
        // none goes through a wall), the walls holding the drops they hold
        for (i, p) in drops.iter_mut().enumerate() {
            let speed = (p.vx * p.vx + p.vy * p.vy).sqrt();
            if speed > MAX_SPEED {
                p.vx *= MAX_SPEED / speed;
                p.vy *= MAX_SPEED / speed;
            }
            let moves = ((speed.min(MAX_SPEED) * dt) / stride).ceil().clamp(1.0, 16.0) as usize;
            let dm = dt / moves as f32;
            for _ in 0..moves {
                p.x += p.vx * dm;
                p.y += p.vy * dm;
                hold_one(p, &mut met[i], walls, r, gap, dm);
            }
        }

        // No two drops on one spot: the grid only sees cells, so nudge drops
        // closer than SEPARATION radii apart
        if on_grid.len() > 1 {
            let pos: Vec<(f32, f32)> = on_grid.iter().map(|&i| (drops[i].x, drops[i].y)).collect();
            let reach = SEPARATION * r;
            let near = Neighbours::find(&pos, reach);
            let mut nudge = vec![(0.0f32, 0.0f32); pos.len()];
            for k in 0..pos.len() {
                for &j in near.of(k) {
                    let j = j as usize;
                    let (ddx, ddy) = (pos[k].0 - pos[j].0, pos[k].1 - pos[j].1);
                    let d = (ddx * ddx + ddy * ddy).sqrt();
                    let (ux, uy) = if d > 1e-4 { (ddx / d, ddy / d) } else if k < j { (1.0, 0.0) } else { (-1.0, 0.0) };
                    let push = (reach - d) * 0.25;
                    nudge[k].0 += ux * push;
                    nudge[k].1 += uy * push;
                }
            }
            for (k, &i) in on_grid.iter().enumerate() {
                let (mx, my) = nudge[k];
                let len = (mx * mx + my * my).sqrt();
                let most = 0.5 * r;
                let s = if len > most { most / len } else { 1.0 };
                drops[i].x += mx * s;
                drops[i].y += my * s;
            }
        }

        // Surface tension: drops a little apart pull together, so sheets and
        // rivulets hold and spray gathers into drops
        if settings.tension > 0.0 && n > 1 {
            let pos: Vec<(f32, f32)> = drops.iter().map(|p| (p.x, p.y)).collect();
            let reach = TENSION_REACH * r;
            let near = Neighbours::find(&pos, reach);
            let pull_at = settings.tension.clamp(0.0, 3.0) * TENSION_STRENGTH * dt;
            for i in 0..n {
                let (mut ax, mut ay) = (0.0f32, 0.0f32);
                for &j in near.of(i) {
                    let j = j as usize;
                    let (ddx, ddy) = (pos[j].0 - pos[i].0, pos[j].1 - pos[i].1);
                    let d = (ddx * ddx + ddy * ddy).sqrt();
                    if d > 2.0 * r && d < reach {
                        let t = (d - 2.0 * r) / (reach - 2.0 * r);
                        let pull = (std::f32::consts::PI * t).sin();
                        ax += ddx / d * pull;
                        ay += ddy / d * pull;
                    }
                }
                drops[i].vx += ax * pull_at;
                drops[i].vy += ay * pull_at;
            }
        }

        // (the nudge kept off the walls too: a few times, so a drop in a
        // corner pushed off one wall isn't left in the other)
        for _ in 0..3 {
            hold(drops, &mut met, walls, r, gap, 0.0);
        }
    }
    met
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop_at(x: f32, y: f32) -> SphParticle {
        SphParticle::new(x, y, 0.0, 0.0, 10.0)
    }

    fn settle(drops: &mut Vec<SphParticle>, walls: &[Wall], frames: usize) {
        let s = Settings { radius: 5.0, wall_gap: 5.0, gravity: 0.5, viscosity: 0.5, splash: 0.95, pressure: 1.0, tension: 0.0 };
        for _ in 0..frames {
            simulate(drops, 1.0, &s, walls, None);
        }
    }

    /// A box of open space in a solid: a tank
    fn tank() -> Field {
        let t = crate::types::SourceTransform { pos_x: 0.0, pos_y: 0.0, scale_x: 1.0, scale_y: 1.0, ..Default::default() };
        let mut m = CollisionMask::new(200, 200, t);
        for y in 0..200 {
            for x in 0..200 {
                m.set_solid_local(x, y, !(x >= 20 && x < 180 && y < 180));
            }
        }
        Field::new(&m).unwrap()
    }

    #[test]
    fn a_distance_field_measures_from_the_edge() {
        let f = tank();
        assert!(f.distance(100.0, 100.0) > 70.0, "the middle is far from the walls: {}", f.distance(100.0, 100.0));
        assert!((f.distance(30.0, 100.0) - 10.0).abs() < 2.5, "10 px from the left wall: {}", f.distance(30.0, 100.0));
        assert!(f.distance(10.0, 100.0) < -5.0, "inside the wall is negative: {}", f.distance(10.0, 100.0));
        let (nx, ny) = f.normal(25.0, 100.0);
        assert!(nx > 0.9 && ny.abs() < 0.3, "out of the left wall is right: {:?}", (nx, ny));
        let (_, ny) = f.normal(100.0, 175.0);
        assert!(ny < -0.9, "out of the floor is up");
        assert!(f.enclosed(100.0, 100.0) && !f.enclosed(10.0, 100.0));
    }

    #[test]
    fn water_in_a_tank_settles_level_and_keeps_its_volume() {
        let f = tank();
        let walls = [Wall { shape: Shape::Mask(&f), holds: |_| true, friction: 0.05, adhesion: 0.0 }];
        // A block of water on the left (115 px wide, 200 tall), let go: a dam break
        let mut drops: Vec<SphParticle> = (0..240).map(|i| drop_at(26.0 + (i % 12) as f32 * 10.0, 172.0 - (i / 12) as f32 * 10.0)).collect();
        settle(&mut drops, &walls, 600);
        for p in &drops {
            assert!(f.distance(p.x, p.y) > 3.0, "a drop in the wall at {:?}", (p.x, p.y));
        }
        let top = |from: f32, to: f32| drops.iter().filter(|p| p.x > from && p.x < to).map(|p| p.y).fold(f32::MAX, f32::min);
        let (left, right) = (top(25.0, 60.0), top(140.0, 175.0));
        eprintln!("surface left {left} right {right}");
        assert!((left - right).abs() < 15.0, "level, not a heap: left {left} right {right}");
        // Its area kept: 240 drops packed 10 px apart (hexagonal: 86.6 px²
        // each) over the 150 px between the walls' edges is ~139 px deep; a
        // squashed liquid would sit much lower
        let depth = 180.0 - drops.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        eprintln!("{depth} px deep");
        assert!(depth > 120.0 && depth < 160.0, "the water kept its volume: {depth} px deep");
        let still = drops.iter().map(|p| (p.vx * p.vx + p.vy * p.vy).sqrt()).fold(0.0f32, f32::max);
        assert!(still < 2.0, "at rest: fastest drop {still} px/frame");
    }

    /// A mask solid up to its frame's edge (a body cut off at the bottom of
    /// its picture) goes on past it; open edges stay open
    #[test]
    fn a_mask_cut_at_its_edge_goes_on_past_it() {
        let t = crate::types::SourceTransform { pos_x: 0.0, pos_y: 0.0, scale_x: 1.0, scale_y: 1.0, ..Default::default() };
        let mut m = CollisionMask::new(200, 200, t);
        // A body: a head rounding off at y 50, down to the picture's bottom, cut there
        let body = |m: &mut CollisionMask, bottom: u32| {
            for y in 50..bottom {
                let half = if y < 90 { 40.0 * (1.0 - ((90 - y) as f32 / 40.0).powi(2)).sqrt() } else { 40.0 };
                for x in (100.0 - half) as u32..(100.0 + half) as u32 {
                    m.set_solid_local(x, y, true);
                }
            }
        };
        body(&mut m, 200);
        let f = Field::new(&m).unwrap();
        assert!(f.distance(100.0, 260.0) < -20.0, "below the cut, still the body: {}", f.distance(100.0, 260.0));
        assert!(f.distance(100.0, -40.0) > 60.0, "above its top, open: {}", f.distance(100.0, -40.0));
        assert!(f.distance(20.0, 260.0) > 20.0, "beside it, below the cut, open: {}", f.distance(20.0, 260.0));
    }

    /// Water poured on the invisible floor stays on it, spreads, and isn't
    /// counted as meeting a wall
    #[test]
    fn the_floor_holds_the_water() {
        let walls = [Wall { shape: Shape::Floor { y: 300.0 }, holds: |_| true, friction: 0.04, adhesion: 0.0 }];
        let mut drops: Vec<SphParticle> = (0..60).map(|i| SphParticle::new(150.0 + (i % 6) as f32 * 10.0, 100.0 - (i / 6) as f32 * 10.0, 0.0, 4.0, 10.0)).collect();
        let s = Settings { radius: 5.0, wall_gap: 5.0, gravity: 0.5, viscosity: 0.5, splash: 0.95, pressure: 1.0, tension: 0.0 };
        let mut met = Vec::new();
        for _ in 0..300 {
            met = simulate(&mut drops, 1.0, &s, &walls, None);
        }
        for p in &drops {
            assert!(p.y <= 300.0 - 4.0, "a drop through the floor: {:?}", (p.x, p.y));
        }
        assert!(met.iter().any(|m| m.floor), "resting on the floor");
        assert!(met.iter().all(|m| m.walls == 0), "the floor isn't a wall met");
    }

    #[test]
    fn two_drops_on_one_spot_move_apart() {
        let mut drops = vec![drop_at(100.0, 100.0), drop_at(100.5, 100.0)];
        let s = Settings { radius: 5.0, wall_gap: 5.0, gravity: 0.0, viscosity: 0.5, splash: 0.95, pressure: 1.0, tension: 0.0 };
        simulate(&mut drops, 1.0, &s, &[], None);
        assert!((drops[0].x - drops[1].x).abs() > 1.0);
    }

    #[test]
    fn water_runs_off_a_round_body() {
        let body = Shape::Ellipse { cx: 100.0, cy: 200.0, a: 60.0, b: 60.0 };
        let walls = [Wall { shape: body, holds: |_| true, friction: 0.1, adhesion: 0.05 }];
        let mut drops = vec![SphParticle::new(115.0, 100.0, 0.0, 2.0, 10.0)];
        let s = Settings { radius: 5.0, wall_gap: 5.0, gravity: 0.5, viscosity: 0.5, splash: 0.95, pressure: 1.0, tension: 0.0 };
        let mut lowest_inside = f32::MAX;
        for _ in 0..240 {
            simulate(&mut drops, 1.0, &s, &walls, None);
            lowest_inside = lowest_inside.min(body.distance(drops[0].x, drops[0].y));
        }
        assert!(lowest_inside > 3.0, "never through the body: {lowest_inside}");
        assert!(drops[0].y > 260.0, "it ran down and off: {:?}", (drops[0].x, drops[0].y));
    }
}

