//! 3D relief carving: a model's upper surface cut with a ball nose or an end mill.
//!
//! The model comes as triangles. They are dropped onto a grid of heights seen from
//! above (the highest surface over each grid point), which is all a 3-axis machine
//! can reach. A tool is then lowered onto that surface at each point of a zigzag
//! ("drop cutter"): the tip goes as low as it can without any part of the tool's
//! end going below the surface. Roughing does the same in depth levels, staying an
//! allowance above the surface; finishing follows the surface itself.
//!
//! Heights are measured from the model's highest point, which is Z0: every height
//! is zero or negative.

use serde_json::Value;

use crate::sim::{End, Stock, Taper};
use crate::path::{levels, Kind, Move, Segment, CLEARANCE};

/// A body as triangles, in millimetres.
pub struct Mesh {
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// How far the triangles may lie from the true surface, in mm.
    pub tolerance: f64,
}

impl Mesh {
    /// From the host's `model.mesh` reply.
    pub fn from_json(v: &Value, tolerance: f64) -> Result<Mesh, String> {
        let mut mesh = Mesh { positions: Vec::new(), triangles: Vec::new(), tolerance };
        mesh.add(v)?;
        if mesh.triangles.is_empty() {
            return Err("the model has no surface to carve".into());
        }
        Ok(mesh)
    }

    /// Adds the triangles of a reply: the whole mesh, or a page of one with points of its own.
    pub fn add(&mut self, v: &Value) -> Result<(), String> {
        let points = v["positions"].as_array().ok_or("the model's mesh has no points")?;
        let (base, n) = (self.positions.len() as u64, points.len() as u64);
        for p in points {
            let at = [0, 1, 2].map(|k| p[k].as_f64().unwrap_or(f64::NAN));
            if at.iter().any(|c| !c.is_finite()) {
                return Err("the model's mesh has a point that is not a number".into());
            }
            self.positions.push(at);
        }
        for t in v["triangles"].as_array().ok_or("the model's mesh has no triangles")? {
            match [t[0].as_u64(), t[1].as_u64(), t[2].as_u64()] {
                [Some(a), Some(b), Some(c)] if a < n && b < n && c < n => self.triangles.push([a, b, c].map(|i| (base + i) as u32)),
                _ => return Err("the model's mesh names a point it does not have".into()),
            }
        }
        Ok(())
    }

    /// A mesh of `total` triangles read a page at a time: `read` is given the first triangle
    /// wanted and answers with as many from there as fit in a reply, and the `next` to ask for
    /// (null at the end). `Err(n)` when that would take more than `most_pages` replies: about
    /// `n` triangles would not.
    pub fn from_pages<E>(total: usize, most_pages: usize, mut read: impl FnMut(u64) -> Result<Value, E>) -> Result<Result<Mesh, PagesError>, E> {
        let mut mesh = Mesh { positions: Vec::new(), triangles: Vec::with_capacity(total), tolerance: 0.0 };
        let (mut first, mut pages) = (0u64, 0);
        loop {
            let v = read(first)?;
            if let Err(e) = mesh.add(&v) {
                return Ok(Err(PagesError::Bad(e)));
            }
            pages += 1;
            match v["next"].as_u64() {
                Some(next) if next > first => first = next,
                _ => break,
            }
            // pages are smaller where neighbouring triangles share few points
            if pages * total > most_pages * mesh.triangles.len() {
                return Ok(Err(PagesError::TooMany(most_pages * mesh.triangles.len() / pages)));
            }
        }
        if mesh.triangles.len() != total || total == 0 {
            return Ok(Err(PagesError::Bad(format!("{} of its {total} triangles were read", mesh.triangles.len()))));
        }
        Ok(Ok(mesh))
    }

    /// Least and most of X, Y and Z.
    pub fn bounds(&self) -> [f64; 6] {
        let mut b = [f64::MAX, f64::MAX, f64::MAX, f64::MIN, f64::MIN, f64::MIN];
        for p in &self.positions {
            for k in 0..3 {
                b[k] = b[k].min(p[k]);
                b[k + 3] = b[k + 3].max(p[k]);
            }
        }
        b
    }
}

/// Why a mesh could not be read in pages.
#[derive(Debug, PartialEq)]
pub enum PagesError {
    /// It takes too many replies; about this many triangles would not.
    TooMany(usize),
    Bad(String),
}

/// The model's upper surface on a square grid: `h[j * nx + i]` is the height at
/// `(x0 + i * cell, y0 + j * cell)`, measured from the model's highest point.
pub struct HeightMap {
    pub x0: f64,
    pub y0: f64,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    pub h: Vec<f32>,
    /// The model's highest point, in the model's own Z.
    pub top: f64,
    /// The lowest the surface goes (zero or negative): the floor no cut goes below.
    pub floor: f64,
}

/// Grid spacing for a model of this size: 0.1 mm where that is at most `max_cells`
/// grid points, coarser for larger models.
pub fn cell_for(width: f64, height: f64, max_cells: usize) -> f64 {
    (width * height / max_cells as f64).sqrt().clamp(0.1, 1.0)
}

/// Drop the triangles onto a grid. `depth_limit` (0 = none) is the floor, below the stock's
/// surface: the surface is taken to be no lower than that, and where there is no model under
/// a grid point it is at the floor, whether that is above or below the model's widest point.
///
/// Each height is the surface at its point. Where the surface between grid points stands
/// above what the points around it say (a ridge, a crease or a wall's top edge falling between
/// them), those points are raised just enough that the surface across that grid square reaches
/// it, so a tool set down on the grid does not cut into it; a slope itself is not raised.
///
/// Heights are measured from `above` the model's highest point: 0 when the model's top is the
/// stock's, more when the stock's surface is that far above it.
pub fn height_map(mesh: &Mesh, cell: f64, depth_limit: f64, above: f64) -> Result<HeightMap, String> {
    let b = mesh.bounds();
    height_map_over(mesh, cell, depth_limit, above, [b[0], b[1], b[3], b[4]])
}

/// `height_map` on a grid over `area` (min x, min y, max x, max y) rather than the model's own
/// extents: where it reaches past the model, the grid is at the floor.
pub fn height_map_over(mesh: &Mesh, cell: f64, depth_limit: f64, above: f64, area: [f64; 4]) -> Result<HeightMap, String> {
    let b = mesh.bounds();
    if !(b[3] - b[0] > 2.0 * cell && b[4] - b[1] > 2.0 * cell) {
        return Err("the model is too small to carve".into());
    }
    let (w, d) = (area[2] - area[0], area[3] - area[1]);
    let (nx, ny) = ((w / cell).ceil() as usize + 1, (d / cell).ceil() as usize + 1);
    if nx * ny > 12_000_000 {
        return Err(format!("the model is too large to carve: {:.0} x {:.0} mm", w, d));
    }
    let (x0, y0, top) = (area[0], area[1], b[5] + above.max(0.0));
    let mut raw = vec![f32::NEG_INFINITY; nx * ny];
    let mut put = |i: usize, j: usize, z: f64| {
        let at = &mut raw[j * nx + i];
        *at = at.max((z - top) as f32);
    };
    let tri = |t: &[u32; 3]| [mesh.positions[t[0] as usize], mesh.positions[t[1] as usize], mesh.positions[t[2] as usize]];
    // the faces, at the grid points they cover
    for t in &mesh.triangles {
        let [a, b, c] = tri(t);
        let det = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if det.abs() < 1e-12 {
            continue; // seen edge on
        }
        let lo = |v: f64, o: f64| (((v - o) / cell) - 1e-9).ceil().max(0.0) as usize;
        let hi = |v: f64, o: f64, n: usize| ((((v - o) / cell) + 1e-9).floor().max(0.0) as usize).min(n - 1);
        let (i0, i1) = (lo(a[0].min(b[0]).min(c[0]), x0), hi(a[0].max(b[0]).max(c[0]), x0, nx));
        let (j0, j1) = (lo(a[1].min(b[1]).min(c[1]), y0), hi(a[1].max(b[1]).max(c[1]), y0, ny));
        for j in j0..=j1 {
            let py = y0 + j as f64 * cell;
            for i in i0..=i1 {
                let px = x0 + i as f64 * cell;
                let w1 = ((px - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (py - a[1])) / det;
                let w2 = ((b[0] - a[0]) * (py - a[1]) - (px - a[0]) * (b[1] - a[1])) / det;
                if w1 >= -1e-7 && w2 >= -1e-7 && w1 + w2 <= 1.0 + 1e-7 {
                    put(i, j, a[2] + w1 * (b[2] - a[2]) + w2 * (c[2] - a[2]));
                }
            }
        }
    }
    // The edges, between grid points: a ridge or a crease there, and all there is of a wall seen
    // from above. Where an edge stands above the surface across its grid square (from the square's
    // corners), the corners are raised so that it does not: on a small rise all four by the
    // excess, which keeps the slope they lie on; on a large one (a wall's top edge, or where no
    // face is seen) only the lowest corners, to the one level that does it, which keeps the top
    // beside it.
    let mut up = raw.clone();
    for t in &mesh.triangles {
        let [a, b, c] = tri(t);
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let n = ((p[0] - q[0]).hypot(p[1] - q[1]) / (cell / 4.0)).ceil().max(1.0) as usize;
            for k in 0..=n {
                let s = k as f64 / n as f64;
                let (x, y, z) = (p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1]), p[2] + s * (q[2] - p[2]));
                let z = (z - top) as f32;
                let (fx, fy) = (((x - x0) / cell).clamp(0.0, (nx - 1) as f64), ((y - y0) / cell).clamp(0.0, (ny - 1) as f64));
                let (i, j) = ((fx.floor() as usize).min(nx.saturating_sub(2)), (fy.floor() as usize).min(ny.saturating_sub(2)));
                let (u, v) = ((fx - i as f64) as f32, (fy - j as f64) as f32);
                let corners = [(i, j, (1.0 - u) * (1.0 - v)), (i + 1, j, u * (1.0 - v)), (i, j + 1, (1.0 - u) * v), (i + 1, j + 1, u * v)];
                let across: f32 = corners.iter().map(|&(ci, cj, w)| w * raw[cj * nx + ci]).sum();
                let excess = z - across;
                if excess <= 0.0 {
                    continue;
                }
                if excess.is_finite() && f64::from(excess) <= cell / 2.0 {
                    for (ci, cj, _) in corners {
                        let at = cj * nx + ci;
                        up[at] = up[at].max(raw[at] + excess);
                    }
                    continue;
                }
                // the lowest corners up to one level, the least that makes the square reach z
                let mut by: Vec<(f32, f32, usize)> = corners.iter().map(|&(ci, cj, w)| (raw[cj * nx + ci], w, cj * nx + ci)).collect();
                by.sort_by(|a, b| a.0.total_cmp(&b.0));
                let (mut under, mut rest) = (0.0f32, by.iter().filter(|c| c.0.is_finite()).map(|c| c.1 * c.0).sum::<f32>());
                for k in 0..4 {
                    if by[k].0.is_finite() {
                        rest -= by[k].1 * by[k].0;
                    }
                    under += by[k].1;
                    let level = if under > 1e-6 { (z - rest) / under } else { f32::INFINITY };
                    if k == 3 || level <= by[k + 1].0 {
                        for c in &by[..=k] {
                            up[c.2] = up[c.2].max(level.min(z));
                        }
                        break;
                    }
                }
            }
        }
    }
    let mut raw = up;
    // triangles cut the corners of a rounded surface by up to the tolerance they were made to:
    // the surface is taken that much higher, so the carving errs on the side of leaving wood
    let lift = mesh.tolerance as f32;
    for z in raw.iter_mut() {
        *z = (*z + lift).min(0.0);
    }
    let lowest = raw.iter().copied().filter(|z| z.is_finite()).fold(0.0f32, f32::min) as f64;
    // With no limit, the floor is the lowest surface seen from above: round a model, its widest point.
    // A limit is the floor, higher or lower than that: lower, the carving goes on down round the model's
    // outline, as carving from both sides needs where a model's sides stand straight (the band between its
    // widest point seen from the top and seen from the bottom is reached from neither side otherwise).
    let floor = if depth_limit > 0.0 { -depth_limit } else { lowest };
    // nothing below the floor
    let h = raw.iter().map(|&z| if z.is_finite() { z.max(floor as f32) } else { floor as f32 }).collect();
    Ok(HeightMap { x0, y0, cell, nx, ny, h, top, floor })
}

/// The grid points of `m` that lie inside closed `rings` (each a list of points, first again
/// last): inside one ring, or an odd number of them. A point on a ring's edge may fall either way.
pub fn within(m: &HeightMap, rings: &[Vec<[f64; 2]>]) -> Vec<bool> {
    let mut mask = vec![false; m.nx * m.ny];
    for j in 0..m.ny {
        let y = m.y0 + j as f64 * m.cell;
        // where this row crosses the rings
        let mut xs: Vec<f64> = Vec::new();
        for ring in rings {
            for w in ring.windows(2) {
                let (p, q) = (w[0], w[1]);
                if (p[1] <= y) != (q[1] <= y) {
                    xs.push(p[0] + (y - p[1]) / (q[1] - p[1]) * (q[0] - p[0]));
                }
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for pair in xs.chunks(2).filter(|c| c.len() == 2) {
            let a = ((pair[0] - m.x0) / m.cell).ceil().max(0.0) as usize;
            let b = ((pair[1] - m.x0) / m.cell).floor();
            if b < 0.0 {
                continue;
            }
            for i in a..=(b as usize).min(m.nx - 1) {
                mask[j * m.nx + i] = true;
            }
        }
    }
    mask
}

/// Where a tool's axis may stand to keep to a boundary drawn as closed `rings`: the grid
/// points inside it (`within`) that are at least `inset` from its line. A negative `inset`
/// lets the axis that far beyond the line. Distances are to the line itself, not to the grid.
pub fn allowed(m: &HeightMap, rings: &[Vec<[f64; 2]>], inset: f64) -> Vec<bool> {
    let mut mask = within(m, rings);
    let reach = inset.abs();
    if reach < 1e-9 {
        return mask;
    }
    // each grid point near the line: is it within `reach` of it?
    let mut near = vec![false; mask.len()];
    for ring in rings {
        for w in ring.windows(2) {
            let (p, q) = (w[0], w[1]);
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let len2 = dx * dx + dy * dy;
            let lo = |a: f64, b: f64, o: f64| ((a.min(b) - reach - o) / m.cell).floor().max(0.0);
            let hi = |a: f64, b: f64, o: f64, n: usize| ((a.max(b) + reach - o) / m.cell).ceil().min(n as f64 - 1.0);
            let (i0, i1, j0, j1) = (lo(p[0], q[0], m.x0), hi(p[0], q[0], m.x0, m.nx), lo(p[1], q[1], m.y0), hi(p[1], q[1], m.y0, m.ny));
            if i0 > i1 || j0 > j1 {
                continue;
            }
            for j in j0 as usize..=j1 as usize {
                let y = m.y0 + j as f64 * m.cell;
                for i in i0 as usize..=i1 as usize {
                    let x = m.x0 + i as f64 * m.cell;
                    let t = if len2 > 0.0 { (((x - p[0]) * dx + (y - p[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    if (x - p[0] - t * dx).hypot(y - p[1] - t * dy) < reach {
                        near[j * m.nx + i] = true;
                    }
                }
            }
        }
    }
    for (k, n) in mask.iter_mut().zip(&near) {
        // kept clear of the line inside it, or let out past it
        *k = if inset > 0.0 { *k && !*n } else { *k || *n };
    }
    mask
}

/// One tool and how it is used.
#[derive(Clone, Copy)]
pub struct Cut {
    pub diameter: f64,
    /// A ball nose; otherwise a flat end mill.
    pub ball: bool,
    /// A tapered ball nose (`ball` is set too): its ball, and the cone up to `diameter`.
    pub taper: Option<Taper>,
    /// The spacing of the passes, as a share of the diameter (of the ball's, with a taper).
    pub stepover: f64,
    pub stepdown: f64,
}

impl Cut {
    pub fn end(&self) -> End {
        match self.taper {
            Some(t) => t.end(),
            None if self.ball => End::Ball,
            None => End::Flat,
        }
    }
    /// The diameter of the part that cuts: a tapered tool's ball.
    pub fn tip_diameter(&self) -> f64 {
        self.taper.map_or(self.diameter, |t| 2.0 * t.tip)
    }
    /// How far from its axis the tool can touch wood when its tip is at most `depth` down.
    pub fn reach(&self, depth: f64) -> f64 {
        match self.taper {
            Some(_) => self.end().reach(depth, self.diameter / 2.0),
            None => self.diameter / 2.0,
        }
    }
}

/// The end of a tool as grid offsets from its axis: how far each part of the end
/// is above the tip.
pub struct Cutter {
    /// Lowest first, so that the search can stop once the rest is too high to touch.
    offsets: Vec<(isize, isize, f32)>,
    /// Which of `offsets` lie within two grid steps of the tool's edge, where its side is steepest.
    rim: Vec<bool>,
    /// The highest of the surface anywhere near each tile of `TILE` x `TILE` grid points: no
    /// part of a tool set down in that tile meets anything higher.
    near: Vec<f32>,
    tiles_x: usize,
    /// The grid squares wholly under the tool, by the offset of their lowest corner from the
    /// axis (`(ci + n) + (cj + n) * (2n + 1)`): the most the end falls below a straight line
    /// between its heights at the corners (infinite for a square across the tool's edge), the
    /// lowest it is over the square, and its height above the tip at `SUB` x `SUB` points across
    /// it (infinite beyond the tool's edge).
    squares: Vec<Option<(f32, f32, Box<[f32]>)>>,
    n: isize,
    /// The answers so far, by grid point (NaN: not worked out yet): the check that follows
    /// the cuts asks for the same points again.
    known: std::cell::RefCell<Vec<f32>>,
}

const TILE: usize = 8;
/// Points along each side of a grid square, corners included, at which the tool is tried between
/// grid points.
const SUB: usize = 7;

/// For each tile of `tile` x `tile` points of a grid of heights, the highest within `reach`
/// points of it or a little more.
fn highest_near(h: &[f32], nx: usize, ny: usize, tile: usize, reach: usize) -> Vec<f32> {
    let (tiles_x, tiles_y) = (nx.div_ceil(tile), ny.div_ceil(tile));
    let mut tops = vec![f32::NEG_INFINITY; tiles_x * tiles_y];
    for (j, row) in h.chunks(nx).enumerate() {
        for (i, z) in row.iter().enumerate() {
            let at = &mut tops[j / tile * tiles_x + i / tile];
            *at = at.max(*z);
        }
    }
    let k = reach.div_ceil(tile);
    let mut near = tops.clone();
    for j in 0..tiles_y {
        for i in 0..tiles_x {
            for jj in j.saturating_sub(k)..=(j + k).min(tiles_y - 1) {
                for ii in i.saturating_sub(k)..=(i + k).min(tiles_x - 1) {
                    near[j * tiles_x + i] = near[j * tiles_x + i].max(tops[jj * tiles_x + ii]);
                }
            }
        }
    }
    near
}

impl Cutter {
    pub fn new(cut: &Cut, m: &HeightMap) -> Cutter {
        let cell = m.cell;
        let full = cut.diameter / 2.0;
        // a tapered tool is wide only high above its tip: no wider here than where it can touch
        let (end, r) = (cut.end(), cut.reach(-m.floor));
        let n = (r / cell).floor() as isize;
        let mut offsets = Vec::new();
        for dj in -n..=n {
            for di in -n..=n {
                let d = ((di * di + dj * dj) as f64).sqrt() * cell;
                if d <= r + 1e-9 {
                    offsets.push((di, dj, end.lift(d * d, full) as f32));
                }
            }
        }
        // The squares between grid points, for `search` to try the tool across them.
        let at = |x: f64, y: f64| end.lift(x * x + y * y, full);
        let side = (2 * n + 1) as usize;
        let mut squares = vec![None; side * side];
        for cj in -n..n {
            for ci in -n..n {
                let (x, y) = (ci as f64 * cell, cj as f64 * cell);
                let near = x.abs().min((x + cell).abs()) * (x * (x + cell) > 0.0) as u8 as f64;
                let near = near.powi(2) + (y.abs().min((y + cell).abs()) * (y * (y + cell) > 0.0) as u8 as f64).powi(2);
                if near >= r * r {
                    continue; // wholly outside the tool
                }
                let far = x.abs().max((x + cell).abs()).powi(2) + y.abs().max((y + cell).abs()).powi(2);
                // points beyond the tool's edge are no part of it
                let lift_at = |x: f64, y: f64| if x * x + y * y <= r * r { at(x, y) } else { f64::INFINITY };
                let corner = [lift_at(x, y), lift_at(x + cell, y), lift_at(x, y + cell), lift_at(x + cell, y + cell)];
                let (mut lifts, mut most, mut low) = (Vec::with_capacity(SUB * SUB), 0.0f64, f64::INFINITY);
                for b in 0..SUB {
                    for a in 0..SUB {
                        let (u, v) = (a as f64 / (SUB - 1) as f64, b as f64 / (SUB - 1) as f64);
                        let lift = lift_at(x + u * cell, y + v * cell);
                        let line = corner[0] * (1.0 - u) * (1.0 - v) + corner[1] * u * (1.0 - v) + corner[2] * (1.0 - u) * v + corner[3] * u * v;
                        if lift.is_finite() {
                            most = most.max(line - lift);
                            low = low.min(lift);
                        }
                        lifts.push(lift as f32);
                    }
                }
                if far > r * r {
                    most = f64::INFINITY; // across the edge: tried point by point
                }
                squares[(ci + n) as usize + (cj + n) as usize * side] = Some((most as f32, low as f32, lifts.into_boxed_slice()));
            }
        }
        offsets.sort_by(|a, b| a.2.total_cmp(&b.2));
        let rim = offsets.iter().map(|o| (((o.0 * o.0 + o.1 * o.1) as f64).sqrt() + 2.0) * cell > r).collect();
        let (tiles_x, near) = (m.nx.div_ceil(TILE), highest_near(&m.h, m.nx, m.ny, TILE, n as usize));
        Cutter { offsets, near, tiles_x, squares, n, rim, known: std::cell::RefCell::new(vec![f32::NAN; m.nx * m.ny]) }
    }

    /// How many of the tool's points are tried, on average, to set it down on this surface:
    /// from about 2000 places spread over it.
    pub fn effort(&self, m: &HeightMap) -> f64 {
        let step = (m.nx * m.ny / 2000).max(1);
        // (a step that shares no factor with a row's length, so the places are not all in a line)
        let places = (0..m.nx * m.ny).step_by(step | 1);
        let n = places.len();
        places.map(|at| self.search(m, at % m.nx, at / m.nx).1).sum::<usize>() as f64 / n as f64
    }

    /// The lowest the tip can go with the tool's axis on grid point (i, j).
    fn drop(&self, m: &HeightMap, i: usize, j: usize) -> f64 {
        let at = j * m.nx + i;
        let known = self.known.borrow()[at];
        if !known.is_nan() {
            return known as f64;
        }
        let z = self.search(m, i, j).0;
        self.known.borrow_mut()[at] = z;
        z as f64
    }

    /// The answer of `drop`, and how many of the tool's points it took.
    fn search(&self, m: &HeightMap, i: usize, j: usize) -> (f32, usize) {
        let highest = self.near[j / TILE * self.tiles_x + i / TILE];
        let mut z = m.floor as f32;
        let mut tried = self.offsets.len();
        let (mut touch, mut edge) = (None, (f32::NEG_INFINITY, None));
        for (k, (di, dj, lift)) in self.offsets.iter().enumerate() {
            if highest - lift <= z {
                tried = k;
                break;
            }
            let (ii, jj) = (i as isize + di, j as isize + dj);
            if ii >= 0 && jj >= 0 && (ii as usize) < m.nx && (jj as usize) < m.ny {
                let at = m.h[jj as usize * m.nx + ii as usize] - lift;
                if at > z {
                    (z, touch) = (at, Some((*di, *dj)));
                }
                if self.rim[k] && at > edge.0 {
                    edge = (at, Some((*di, *dj)));
                }
            }
        }
        // Then across the grid squares round the point where the tool touches (two deep), and the
        // four round the point near its edge that comes closest: the surface there taken as running straight
        // between the corners' heights, and the tool's end as it is, curving up between them (on a
        // steep slope a ball's side rises a long way across one square, more than a straight line
        // between its heights at the corners).
        let Some(first) = touch else { return (z, tried) };
        let near_edge = edge.1.filter(|e| *e != first);
        let (n, side) = (self.n, (2 * self.n + 1) as usize);
        let h = |di: isize, dj: isize| {
            let (ii, jj) = (i as isize + di, j as isize + dj);
            (ii >= 0 && jj >= 0 && (ii as usize) < m.nx && (jj as usize) < m.ny).then(|| m.h[jj as usize * m.nx + ii as usize])
        };
        let round = |(di, dj): (isize, isize), deep: isize| (-deep..deep).flat_map(move |b| (-deep..deep).map(move |a| (di + a, dj + b)));
        for (ci, cj) in round(first, 2).chain(near_edge.into_iter().flat_map(|e| round(e, 1))) {
            if ci < -n || cj < -n || ci >= n || cj >= n {
                continue;
            }
            let Some((most, low, lifts)) = &self.squares[(ci + n) as usize + (cj + n) as usize * side] else { continue };
            let (Some(a), Some(b), Some(c), Some(d)) = (h(ci, cj), h(ci + 1, cj), h(ci, cj + 1), h(ci + 1, cj + 1)) else { continue };
            let gap = (a - lifts[0]).max(b - lifts[SUB - 1]).max(c - lifts[SUB * (SUB - 1)]).max(d - lifts[SUB * SUB - 1]);
            // (the surface across the square is no higher than its highest corner)
            if gap + most <= z || a.max(b).max(c).max(d) - low <= z {
                continue;
            }
            // (a square's points lie together and need no search: trying them all takes about as
            // long as trying a row of them among the tool's own points)
            tried += SUB;
            for y in 0..SUB {
                let v = y as f32 / (SUB - 1) as f32;
                let (left, right) = (a + v * (c - a), b + v * (d - b));
                for x in 0..SUB {
                    let u = x as f32 / (SUB - 1) as f32;
                    z = z.max(left + u * (right - left) - lifts[y * SUB + x]);
                }
            }
        }
        (z, tried)
    }
}

/// Leave out points that lie within `tol` of the straight line between their neighbours kept,
/// both square to it and in height at the point's own X and Y.
fn thin(pts: &[[f64; 3]], tol: f64) -> Vec<[f64; 3]> {
    kept(pts.len(), |k| pts[k], tol).iter().zip(pts).filter(|(k, _)| **k).map(|(_, p)| *p).collect()
}

/// Which of `len` points `thin` keeps. `pt` gives them one by one, so they need not all be held.
fn kept(len: usize, pt: impl Fn(usize) -> [f64; 3], tol: f64) -> Vec<bool> {
    if len < 3 {
        return vec![true; len];
    }
    let mut keep = vec![false; len];
    keep[0] = true;
    keep[len - 1] = true;
    let mut stack = Vec::new();
    let mut from = 0;
    if len > 5000 {
        // A long zigzag is taken a pass at a time: where it turns sharply, seen from above, the
        // point is kept in any case, and looking for that over the whole line is slow.
        let way = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0], b[1] - a[1]);
        let (mut here, mut came) = (pt(1), way(pt(0), pt(1)));
        for k in 1..len - 1 {
            let next = pt(k + 1);
            let goes = way(here, next);
            if came.0 * goes.0 + came.1 * goes.1 < 0.8 * came.0.hypot(came.1) * goes.0.hypot(goes.1) {
                keep[k] = true;
                stack.push((from, k));
                from = k;
            }
            (here, came) = (next, goes);
        }
    }
    stack.push((from, len - 1));
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (p, q) = (pt(a), pt(b));
        let d = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let l2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        let over = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
        let h2 = d[0] * d[0] + d[1] * d[1];
        // (the distance squared: no root to take for each point)
        let (mut worst, mut at) = (0.0, a);
        for k in a + 1..b {
            let c = pt(k);
            let v = [c[0] - p[0], c[1] - p[1], c[2] - p[2]];
            let t = ((v[0] * d[0] + v[1] * d[1] + v[2] * d[2]) * over).clamp(0.0, 1.0);
            let e = (v[0] - t * d[0]).powi(2) + (v[1] - t * d[1]).powi(2) + (v[2] - t * d[2]).powi(2);
            // On a steep slope a point close to the line can still be well above or below it at
            // its own X and Y, and the height there is what the tool cuts to: that counts too.
            let e = if h2 > 1e-12 {
                let s = ((v[0] * d[0] + v[1] * d[1]) / h2).clamp(0.0, 1.0);
                e.max((v[2] - s * d[2]).powi(2))
            } else {
                e
            };
            if e > worst {
                worst = e;
                at = k;
            }
        }
        if worst > tol * tol {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    keep
}

/// A feed from `p` to `q`; one that goes down steeper than 45 degrees is a ramp, so it is
/// fed more slowly.
fn feed(p: [f64; 3], q: [f64; 3]) -> Move {
    let (dz, dxy) = (q[2] - p[2], (q[0] - p[0]).hypot(q[1] - p[1]));
    let kind = if dz >= -1e-9 || -dz <= dxy {
        Kind::Feed
    } else if dxy < 1e-9 {
        Kind::Plunge
    } else {
        Kind::Ramp
    };
    Move { x: q[0], y: q[1], z: q[2], kind }
}

/// A boundary the carving keeps to. For the finishing and the roughing tool: the grid points
/// its axis may stand on (see `allowed`), and the lines its axis follows along the boundary's
/// edge, so that the carving reaches the edge between the passes too.
pub struct Keep<'a> {
    pub finish: &'a [bool],
    pub rough: &'a [bool],
    pub finish_edge: &'a [Vec<[f64; 2]>],
    pub rough_edge: &'a [Vec<[f64; 2]>],
}

/// A place of the tool's tip: its grid point (column, row) and its height.
type Place = (u32, u32, f32);

/// A place on a boundary's edge, with the grid points round it: columns `i.0..=i.1` of rows
/// `j.0..=j.1`.
type EdgePoint = ([f64; 2], (usize, usize), (usize, usize));

/// The stretches of `rings` that lie on the model beside grid points the tool may stand on,
/// as points a grid step apart.
fn edge_runs(m: &HeightMap, mask: &[bool], rings: &[Vec<[f64; 2]>]) -> Vec<Vec<EdgePoint>> {
    let mut runs = Vec::new();
    // The grid lines either side of a place. On a grid line (to a thousandth of a step) it is
    // that line and the one each side: which side of the boundary a grid point exactly on it
    // falls is a matter of rounding.
    let span = |f: f64, n: usize| -> Option<(usize, usize)> {
        let (lo, hi) = ((f - 1e-3).floor(), (f + 1e-3).ceil());
        (hi >= 0.0 && lo <= (n - 1) as f64).then(|| (lo.max(0.0) as usize, (hi as usize).min(n - 1)))
    };
    for ring in rings {
        let mut run: Vec<EdgePoint> = Vec::new();
        let mut put = |p: [f64; 2], run: &mut Vec<EdgePoint>| {
            let near = span((p[0] - m.x0) / m.cell, m.nx).zip(span((p[1] - m.y0) / m.cell, m.ny));
            match near.filter(|(i, j)| (j.0..=j.1).any(|j| (i.0..=i.1).any(|i| mask[j * m.nx + i]))) {
                Some((i, j)) => run.push((p, i, j)),
                None if !run.is_empty() => runs.push(std::mem::take(run)),
                None => {}
            }
        };
        for (k, w) in ring.windows(2).enumerate() {
            let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            let steps = ((len / m.cell).ceil() as usize).max(1);
            for n in (if k == 0 { 0 } else { 1 })..=steps {
                let t = n as f64 / steps as f64;
                put([w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])], &mut run);
            }
        }
        if !run.is_empty() {
            runs.push(run);
        }
    }
    runs.retain(|r| r.len() > 1);
    runs
}

/// A cut along `pts` that the tool ramps into instead of coming straight down. `wood` is how
/// high wood stands under the tool at each point before the cut, and `most` the furthest the
/// line is under it anywhere. The tool starts on the wood
/// and goes along the line, at each point no more than `slope` times the way it has gone
/// below the wood there (and never below the line's own heights), until that is as deep as
/// the line goes into the wood anywhere; then the whole line is cut once. So the tool is never
/// further into the wood that stood before the cut than `slope` times the way it has gone.
/// A closed line (first point again last) is ramped round, as often as it takes. An open
/// one is started a ramp's length along and ramped back to its beginning (turning at the
/// ends if it is shorter than the ramp), so only that first stretch is gone over twice.
fn ramped_wood(n: usize, pt: impl Fn(usize) -> [f64; 3], wood: impl Fn(usize) -> f64, most: f64, slope: f64, approach_z: f64) -> Segment {
    let closed = n > 2 && (pt(0)[0] - pt(n - 1)[0]).hypot(pt(0)[1] - pt(n - 1)[1]) < 1e-9;
    let step = |a: usize, b: usize| (pt(b)[0] - pt(a)[0]).hypot(pt(b)[1] - pt(a)[1]);
    let length: f64 = (1..n).map(|k| step(k - 1, k)).sum();
    // where the ramp starts: an open line's point a ramp's length from its beginning
    let mut at = 0;
    if !closed {
        let mut along = 0.0;
        while at + 1 < n && along < most / slope {
            along += step(at, at + 1);
            at += 1;
        }
    }
    let mut down: Vec<[f64; 3]> = vec![[pt(at)[0], pt(at)[1], pt(at)[2].max(wood(at))]];
    let (mut forward, mut gone) = (false, 0.0f64);
    // (a line of no length cannot be ramped along: the tool comes straight down)
    while length > 1e-9 && slope * gone < most - 1e-9 {
        let next = if closed {
            (at + 1) % (n - 1)
        } else {
            if (forward && at == n - 1) || (!forward && at == 0) {
                forward = !forward;
            }
            if forward { at + 1 } else { at - 1 }
        };
        gone += step(at, next);
        at = next;
        down.push([pt(at)[0], pt(at)[1], pt(at)[2].max(wood(at) - slope * gone)]);
    }
    // down: now the whole line at its own heights
    let ahead = if closed { n } else { at + n };
    let rest = |k: usize| match k {
        k if closed => pt((at + k) % (n - 1)),
        k if k <= at => pt(at - k),
        k => pt(k - at),
    };
    let keep = kept(ahead, rest, 0.01);
    let down = thin(&down, 0.01);
    let mut moves = vec![Move { x: down[0][0], y: down[0][1], z: down[0][2], kind: Kind::Plunge }];
    for w in down.windows(2) {
        let kind = if w[1][2] < w[0][2] - 1e-9 { Kind::Ramp } else { Kind::Feed };
        moves.push(Move { x: w[1][0], y: w[1][1], z: w[1][2], kind });
    }
    moves.reserve_exact(keep.iter().filter(|k| **k).count());
    let mut last = rest(0);
    for k in (1..ahead).filter(|k| keep[*k]) {
        let p = rest(k);
        moves.push(feed(last, p));
        last = p;
    }
    Segment { approach_z, moves, link: false }
}

/// `ramped_wood` where the wood stands level at `top` all along the line (the level before,
/// when roughing). Where the line starts above `top` there is nothing to cut at its start,
/// and the ramp is measured from there: so from its start the tool never comes down faster
/// than `slope`.
fn ramped(pts: &[[f64; 3]], top: f64, slope: f64, approach_z: f64) -> Segment {
    let n = pts.len();
    let closed = n > 2 && (pts[0][0] - pts[n - 1][0]).hypot(pts[0][1] - pts[n - 1][1]) < 1e-9;
    let lowest = pts.iter().fold(f64::MAX, |z, p| z.min(p[2]));
    let mut top = top;
    loop {
        // the point the ramp would start at
        let (mut at, mut along) = (0, 0.0);
        while !closed && at + 1 < n && along < (top - lowest) / slope {
            along += (pts[at + 1][0] - pts[at][0]).hypot(pts[at + 1][1] - pts[at][1]);
            at += 1;
        }
        if pts[at][2] <= top {
            break;
        }
        top = pts[at][2];
    }
    ramped_wood(n, |k| pts[k], |_| top, (top - lowest).max(0.0), slope, approach_z)
}

pub struct Carve {
    pub rough: Vec<Segment>,
    pub finish: Vec<Segment>,
    /// The deepest the finishing tool's tip goes below the model's top (positive).
    pub deepest: f64,
    /// The height of the ridges a ball leaves between passes on a level surface.
    pub scallop: f64,
    /// The spacing of the finishing passes, in mm.
    pub pass: f64,
    /// When there is roughing: the most wood it leaves over the finishing tool's tip along
    /// the tool's axis, anywhere on the finishing cuts.
    pub bite: Option<f64>,
}

/// Roughing in depth levels and one finishing pass over the whole height map.
///
/// Passes run along X, or along Y with `along_y`, back and forth. Roughing stays
/// `allowance` above the surface and cuts, at each level, only where the level
/// before left wood above it; it is left out when the finishing tool can take the
/// whole depth in one of its own depth steps.
pub fn carve(m: &HeightMap, finish: &Cut, rough: &Cut, allowance: f64, along_y: bool) -> Result<Carve, String> {
    carve_with(m, finish, rough, &Cutter::new(finish, m), &Cutter::new(rough, m), allowance, along_y, None)
}

/// `carve` with the tools' ends given, so the check afterwards (`gouge_with`) need not work
/// out again what they found. `keep` holds the carving to a boundary.
#[allow(clippy::too_many_arguments)]
pub fn carve_with(
    m: &HeightMap,
    finish: &Cut,
    rough: &Cut,
    fc: &Cutter,
    rc: &Cutter,
    allowance: f64,
    along_y: bool,
    keep: Option<&Keep>,
) -> Result<Carve, String> {
    for c in [finish, rough] {
        if !(0.02..=0.9).contains(&c.stepover) {
            return Err("the stepover must be between 0.02 and 0.9 of the tool diameter".into());
        }
        if let Some(t) = c.taper.filter(|t| t.tip < m.cell) {
            return Err(format!("a ball tip of {} mm radius is too fine for a model this large, which is followed on a {} mm grid; use one with a larger tip", t.tip, (m.cell * 100.0).round() / 100.0));
        }
        if c.diameter / 2.0 < m.cell {
            return Err(format!("a {} mm tool is too thin for a model this large", c.diameter));
        }
    }
    // (u, v): u counts along a pass, v across the passes
    let (nu, nv) = if along_y { (m.ny, m.nx) } else { (m.nx, m.ny) };
    let node = |u: usize, v: usize| if along_y { (v, u) } else { (u, v) };
    let xy = |u: usize, v: usize| {
        let (i, j) = node(u, v);
        [m.x0 + i as f64 * m.cell, m.y0 + j as f64 * m.cell]
    };
    let lines = |step: usize| -> Vec<usize> {
        let mut out: Vec<usize> = (0..nv).step_by(step).collect();
        if out[out.len() - 1] != nv - 1 {
            out.push(nv - 1);
        }
        out
    };

    // finishing: every pass joined to the next along the surface, as one cut
    let kf = ((finish.stepover * finish.tip_diameter() / m.cell).round() as usize).max(1);
    let tip = |u: usize, v: usize| {
        let (i, j) = node(u, v);
        fc.drop(m, i, j).min(0.0)
    };
    // may the tool's axis stand on this grid point?
    let ok = |mask: Option<&[bool]>, u: usize, v: usize| {
        mask.map_or(true, |k| {
            let (i, j) = node(u, v);
            k[j * m.nx + i]
        })
    };
    let (fm, rm) = (keep.map(|k| k.finish), keep.map(|k| k.rough));
    // the stretches of a pass where `wanted` holds, in the order the pass is cut
    let stretches = |n: usize, wanted: &dyn Fn(usize) -> bool| -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut u = 0;
        while u < nu {
            if wanted(u) {
                let from = u;
                while u + 1 < nu && wanted(u + 1) {
                    u += 1;
                }
                out.push((from, u));
            }
            u += 1;
        }
        if n % 2 == 1 {
            out.reverse();
        }
        out
    };
    // The way from where the pass before ended, (eu, on line `before`), to grid point `from` of
    // line `v`: on along the old line's end, then along the new line. None if it is far, or
    // leaves where the tool may go.
    let way = |mask: Option<&[bool]>, eu: usize, before: usize, from: usize, v: usize, k: usize| -> Option<Vec<(usize, usize)>> {
        if eu.abs_diff(from) > 3 * k {
            return None;
        }
        let mut out: Vec<(usize, usize)> = (before + 1..v).map(|vv| (eu, vv)).collect();
        if eu <= from {
            out.extend((eu..from).map(|uu| (uu, v)));
        } else {
            out.extend((from + 1..=eu).rev().map(|uu| (uu, v)));
        }
        out.iter().all(|(uu, vv)| ok(mask, *uu, *vv)).then_some(out)
    };

    // the finishing cuts as lines of points; they become cuts once it is known what roughing leaves
    // (a big model has over a million of them, so each is only its grid point and its height)
    let mut finish_runs: Vec<(usize, usize)> = Vec::new();
    let mut edge_cuts: Vec<Vec<[f64; 3]>> = Vec::new();
    let place = |u: usize, v: usize, z: f64| -> Place {
        let (i, j) = node(u, v);
        (i as u32, j as u32, z as f32)
    };
    let mut deepest = 0.0f64;
    let fl = lines(kf);
    let mut points: Vec<Place> = Vec::with_capacity(if keep.is_none() { fl.len() * nu + nv } else { 0 });
    {
        let mut from_point = 0; // where in `points` the run standing begins
        let mut end: Option<(usize, usize)> = None; // (u, index into fl) where the run stands
        let flush = |points: &mut Vec<Place>, from: &mut usize, out: &mut Vec<(usize, usize)>| {
            if points.len() > *from + 1 {
                out.push((*from, points.len()));
            } else {
                points.truncate(*from);
            }
            *from = points.len();
        };
        for (n, v) in fl.iter().enumerate() {
            for (a, b) in stretches(n, &|u| ok(fm, u, *v)) {
                let (from, to) = if n % 2 == 0 { (a, b) } else { (b, a) };
                // each pass is joined to the next along the surface where it can be
                match end.filter(|(_, en)| en + 1 == n).and_then(|(eu, en)| way(fm, eu, fl[en], from, *v, kf)) {
                    Some(steps) => {
                        for (uu, vv) in steps {
                            points.push(place(uu, vv, tip(uu, vv)));
                        }
                    }
                    None => flush(&mut points, &mut from_point, &mut finish_runs),
                }
                let us: Vec<usize> = if from <= to { (from..=to).collect() } else { (to..=from).rev().collect() };
                for u in us {
                    let z = tip(u, *v);
                    deepest = deepest.max(-z);
                    points.push(place(u, *v, z));
                }
                end = Some((to, n));
            }
        }
        flush(&mut points, &mut from_point, &mut finish_runs);
    }
    // the highest of what the grid points round a place on the boundary's edge allow
    let round = |f: &dyn Fn(usize, usize) -> f64, i: (usize, usize), j: (usize, usize)| {
        let mut z = f64::NEG_INFINITY;
        for jj in j.0..=j.1 {
            for ii in i.0..=i.1 {
                z = z.max(f(ii, jj));
            }
        }
        z
    };
    if let Some(k) = keep {
        // last, once along the boundary's edge
        for run in edge_runs(m, k.finish, k.finish_edge) {
            let pts: Vec<[f64; 3]> = run.iter().map(|(p, i, j)| [p[0], p[1], round(&|i, j| fc.drop(m, i, j).min(0.0), *i, *j)]).collect();
            deepest = pts.iter().fold(deepest, |d, p| d.max(-p[2]));
            edge_cuts.push(pts);
        }
    }
    if finish_runs.is_empty() && edge_cuts.is_empty() {
        return Err("the boundary leaves the tool nowhere to go on the model; draw it larger, or let the tool's centre run on the line".into());
    }

    // roughing
    let mut rough_segs = Vec::new();
    if deepest > finish.stepdown + 1e-9 || rough.diameter != finish.diameter || rough.end() != finish.end() {
        let kr = ((rough.stepover * rough.tip_diameter() / m.cell).round() as usize).max(1);
        let above = |u: usize, v: usize| {
            let (i, j) = node(u, v);
            (rc.drop(m, i, j) + allowance).min(0.0)
        };
        let rl = lines(kr);
        // where the tool may not go, nothing is to be cut
        let zr: Vec<Vec<f64>> = rl.iter().map(|v| (0..nu).map(|u| if ok(rm, u, *v) { above(u, *v) } else { 0.0 }).collect()).collect();
        // along the boundary's edge: (place, the height the roughing leaves there)
        let edges: Vec<Vec<[f64; 3]>> = keep
            .map(|k| edge_runs(m, k.rough, k.rough_edge))
            .unwrap_or_default()
            .iter()
            .map(|run| run.iter().map(|(p, i, j)| [p[0], p[1], round(&|i, j| (rc.drop(m, i, j) + allowance).min(0.0), *i, *j)]).collect())
            .collect();
        let most = zr.iter().flatten().chain(edges.iter().flatten().map(|p| &p[2])).fold(0.0f64, |a, z| a.min(*z));
        if most < -0.05 {
            let mut z_prev = 0.0;
            for z in levels(-most, rough.stepdown) {
                let mut run: Vec<[f64; 3]> = Vec::new();
                let mut end: Option<(usize, usize)> = None; // (u, index into rl) where the run stands
                let flush = |run: &mut Vec<[f64; 3]>, out: &mut Vec<Segment>| {
                    if run.len() > 1 {
                        // wood stands up to the level before here: come down to the stock's top fast, then cut in
                        out.push(ramped(run, z_prev, rough.stepdown / (3.0 * rough.tip_diameter()), (z_prev + CLEARANCE).max(0.0)));
                    }
                    run.clear();
                };
                for (n, v) in rl.iter().enumerate() {
                    // the stretches of this pass with wood above them that the level before left
                    // (more than a hundredth of a millimetre of it)
                    for (a, b) in stretches(n, &|u| zr[n][u] < z_prev - 0.01) {
                        // one sample to each side, so the cut begins and ends on wood already at this height
                        let a = if a > 0 && ok(rm, a - 1, *v) { a - 1 } else { a };
                        let b = if b + 1 < nu && ok(rm, b + 1, *v) { b + 1 } else { b };
                        let (from, to) = if n % 2 == 0 { (a, b) } else { (b, a) };
                        // carry on from the pass before when it ended close by, along the surface
                        match end.filter(|(_, en)| en + 1 == n).and_then(|(eu, en)| way(rm, eu, rl[en], from, *v, kr)) {
                            Some(steps) => {
                                for (uu, vv) in steps {
                                    let p = xy(uu, vv);
                                    run.push([p[0], p[1], above(uu, vv).max(z)]);
                                }
                            }
                            None => flush(&mut run, &mut rough_segs),
                        }
                        let us: Vec<usize> = if from <= to { (from..=to).collect() } else { (to..=from).rev().collect() };
                        for uu in us {
                            let p = xy(uu, *v);
                            run.push([p[0], p[1], zr[n][uu].max(z)]);
                        }
                        end = Some((to, n));
                    }
                }
                flush(&mut run, &mut rough_segs);
                // then along the boundary's edge, where wood still stands above this level
                for edge in &edges {
                    let mut n = 0;
                    while n < edge.len() {
                        if edge[n][2] < z_prev - 1e-6 {
                            let from = n.saturating_sub(1);
                            while n + 1 < edge.len() && edge[n + 1][2] < z_prev - 1e-6 {
                                n += 1;
                            }
                            let to = (n + 1).min(edge.len() - 1);
                            let pts: Vec<[f64; 3]> = edge[from..=to].iter().map(|p| [p[0], p[1], p[2].max(z)]).collect();
                            // ramped in from the level before
                            rough_segs.push(ramped(&pts, z_prev, rough.stepdown / (3.0 * rough.tip_diameter()), (z_prev + CLEARANCE).max(0.0)));
                        }
                        n += 1;
                    }
                }
                z_prev = z;
            }
        }
    }
    // What roughing leaves, as a board cut by its moves: the finishing cuts are ramped into
    // from the wood that stands under the tool, not from the top of the stock. With no
    // roughing the wood stands at the stock's top everywhere.
    let r = finish.reach(-m.floor);
    let cone = finish.taper.map(|_| finish.end());
    let left = (!rough_segs.is_empty()).then(|| {
        let grow = r.max(rough.diameter / 2.0) + 1.0;
        let rect = [m.x0 - grow, m.y0 - grow, m.x0 + (m.nx - 1) as f64 * m.cell + grow, m.y0 + (m.ny - 1) as f64 * m.cell + grow];
        let mut wood = Stock::new(rect, 1.0 - m.floor, 250_000);
        let end = rough.end();
        for s in &rough_segs {
            for w in s.moves.windows(2) {
                wood.sweep(end, rough.diameter / 2.0, [w[0].x, w[0].y, w[0].z], [w[1].x, w[1].y, w[1].z]);
            }
        }
        wood
    });
    let slope = finish.stepdown / (3.0 * finish.tip_diameter());
    let (mut finish_segs, mut bite) = (Vec::new(), left.as_ref().map(|_| 0.0f64));
    // the highest wood anywhere near each tile of the board: quick to look up, and never less
    // than the wood under a tool that stands in the tile
    const FINE: usize = 2;
    let (tw, tops) = left.as_ref().map_or((1, Vec::new()), |w| (w.nx.div_ceil(FINE), highest_near(&w.h, w.nx, w.ny, FINE, (r / w.cell).ceil() as usize)));
    let cell_of = |w: &Stock, p: [f64; 3]| {
        let at = |v: f64, o: f64, n: usize| (((v - o) / w.cell).max(0.0) as usize).min(n - 1);
        (at(p[0], w.x0, w.nx), at(p[1], w.y0, w.ny))
    };
    let under = |p: [f64; 3]| -> f32 {
        let Some(w) = &left else { return 0.0 };
        let (i, j) = cell_of(w, p);
        // the highest wood under the tool: the cells wholly under it, their middles
        // within the radius less most of a cell
        let reach = (r - 0.7 * w.cell).max(0.0);
        let k = (reach / w.cell).ceil() as isize + 1;
        let mut top = w.h[j * w.nx + i];
        for jj in (j as isize - k).max(0)..=(j as isize + k).min(w.ny as isize - 1) {
            let dy = w.y0 + (jj as f64 + 0.5) * w.cell - p[1];
            if dy.abs() > reach {
                continue;
            }
            // the cells of this row within reach
            let half = (reach * reach - dy * dy).sqrt();
            // a tapered tool's cone is above wood its ball is beside: what counts is how
            // high the tool stands when it rests on the wood
            if let Some(end) = cone {
                let y = jj as usize * w.nx;
                for i in (p[0] - half - w.x0).max(0.0).div_euclid(w.cell) as usize..w.nx {
                    let dx = w.x0 + (i as f64 + 0.5) * w.cell - p[0];
                    if dx > half {
                        break;
                    }
                    if dx >= -half {
                        top = top.max(w.h[y + i] - end.lift(dx * dx + dy * dy, r) as f32);
                    }
                }
                continue;
            }
            let a = (((p[0] - half - w.x0) / w.cell - 0.5).ceil().max(0.0)) as usize;
            let b = ((p[0] + half - w.x0) / w.cell - 0.5).floor().min(w.nx as f64 - 1.0);
            if b >= a as f64 {
                for h in &w.h[jj as usize * w.nx + a..=jj as usize * w.nx + b as usize] {
                    top = top.max(*h);
                }
            }
        }
        top
    };
    // the most a line of points is under the wood, looking closely only where that could be more
    // than was found so far
    let most_under = |n: usize, pt: &dyn Fn(usize) -> [f64; 3], bite: &mut Option<f64>| -> f64 {
        let mut most = 0.0f64;
        for k in 0..n {
            let p = pt(k);
            if let (Some(w), Some(b)) = (&left, bite.as_mut()) {
                let (i, j) = cell_of(w, p);
                *b = b.max(f64::from(w.h[j * w.nx + i]) - p[2]);
                if f64::from(tops[j / FINE * tw + i / FINE]) - p[2] <= most {
                    continue;
                }
            }
            most = most.max(f64::from(under(p)) - p[2]);
        }
        most
    };
    for (from, to) in finish_runs {
        let run = &points[from..to];
        let pt = |k: usize| {
            let (i, j, z) = run[k];
            [m.x0 + f64::from(i) * m.cell, m.y0 + f64::from(j) * m.cell, f64::from(z)]
        };
        let most = most_under(run.len(), &pt, &mut bite);
        finish_segs.push(ramped_wood(run.len(), pt, |k| f64::from(under(pt(k))), most, slope, CLEARANCE));
    }
    for run in &edge_cuts {
        let most = most_under(run.len(), &|k| run[k], &mut bite);
        finish_segs.push(ramped_wood(run.len(), |k| run[k], |k| f64::from(under(run[k])), most, slope, CLEARANCE));
    }
    let pass = kf as f64 * m.cell;
    let r = finish.tip_diameter() / 2.0;
    let scallop = if finish.ball { r - (r * r - pass * pass / 4.0).max(0.0).sqrt() } else { 0.0 };
    Ok(Carve { rough: rough_segs, finish: finish_segs, deepest, scallop, pass, bite })
}

/// How far below where the height map lets it go a tool's tip gets, at worst, along
/// these cuts (zero or less when it never does). `lift` is added to the surface:
/// the roughing allowance. Each cutting move is tried at steps of half a grid cell.
pub fn gouge(m: &HeightMap, cut: &Cut, lift: f64, segs: &[Segment]) -> f64 {
    gouge_with(m, &Cutter::new(cut, m), lift, segs)
}

pub fn gouge_with(m: &HeightMap, c: &Cutter, lift: f64, segs: &[Segment]) -> f64 {
    let mut worst = f64::NEG_INFINITY;
    for s in segs {
        for w in s.moves.windows(2) {
            let (p, q) = (w[0], w[1]);
            let n = ((q.x - p.x).hypot(q.y - p.y) / (m.cell / 2.0)).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let (x, y, z) = (p.x + t * (q.x - p.x), p.y + t * (q.y - p.y), p.z + t * (q.z - p.z));
                let (fi, fj) = ((x - m.x0) / m.cell, (y - m.y0) / m.cell);
                // only on grid points, where the surface under the tool is known
                if (fi - fi.round()).abs() > 1e-6 || (fj - fj.round()).abs() > 1e-6 || fi < -0.5 || fj < -0.5 {
                    continue;
                }
                let (i, j) = (fi.round() as usize, fj.round() as usize);
                if i < m.nx && j < m.ny {
                    worst = worst.max((c.drop(m, i, j) + lift).min(0.0) - z);
                }
            }
        }
    }
    worst
}
