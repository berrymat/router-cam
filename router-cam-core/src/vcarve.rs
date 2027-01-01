//! V-carving: a V-shaped bit cuts a shape to its edges by running down the
//! middle of it, deeper where the shape is wide and rising to the surface in
//! the corners.
//!
//! For each point of the boundary the tool sits at the centre of the largest
//! circle that touches the boundary there and stays inside the shape; its
//! depth is that circle's radius over tan(half the bit's angle), which puts
//! the cone's rim on the boundary. Following the boundary this way traces the
//! shape's middle line once from each side, so a stretch that lies along one
//! already cut is left out (`once`): the tool lifts and carries on where the
//! path is new.
//!
//! A shape wider than the bit can cut (`max_r`) is cut along its edge at full
//! depth and its middle is left standing: this does not clear flat areas.

use cavalier_contours::polyline::Polyline;

use crate::path::{levels, ring_of, Kind, Move, Segment, CLEARANCE};

type P = [f64; 2];

const SHARP: f64 = 0.44; // radians (25 deg): a tighter turn than this is a real corner
const FAN: f64 = 0.05; // radians between tool positions swung round an inside corner
const SIMPLIFY: f64 = 0.004; // mm a dropped point may lie off the path

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn len(a: P) -> f64 {
    a[0].hypot(a[1])
}

/// The boundary as segments; the shape is on the left of each.
struct Edge {
    a: P,
    b: P,
    dir: P,
    len: f64,
    n: P,
}

/// Radius of the largest circle touching the boundary at `p`, centred along
/// `n`, that no edge enters. `skip` are edges that end at or contain `p`.
fn inscribed(p: P, n: P, edges: &[Edge], skip: [usize; 2], max_r: f64) -> f64 {
    let mut r = max_r;
    for (i, e) in edges.iter().enumerate() {
        // the edge's start point (every vertex is some edge's start)
        let d = sub(e.a, p);
        let along = dot(d, n);
        if along > 1e-9 {
            r = r.min(dot(d, d) / (2.0 * along));
        }
        if i == skip[0] || i == skip[1] {
            continue;
        }
        // the circle touching the edge's line
        let mut m = e.n;
        let mut h = dot(sub(p, e.a), m);
        if h < 0.0 {
            m = [-m[0], -m[1]];
            h = -h;
        }
        let k = 1.0 - dot(n, m);
        if h < 1e-9 || k < 1e-12 {
            continue;
        }
        let rt = h / k;
        if rt < r {
            let touch = [p[0] + rt * n[0] - rt * m[0], p[1] + rt * n[1] - rt * m[1]];
            let u = dot(sub(touch, e.a), e.dir);
            if u >= 0.0 && u <= e.len {
                r = rt;
            }
        }
    }
    r
}

/// A place on the boundary: `s` mm along an edge.
#[derive(Clone, Copy)]
struct Station {
    edge: usize,
    s: f64,
}

struct Tracer<'a> {
    edges: &'a [Edge],
    first: usize,
    count: usize,
    max_r: f64,
}

impl Tracer<'_> {
    fn prev(&self, i: usize) -> usize {
        self.first + (i - self.first + self.count - 1) % self.count
    }
    fn next(&self, i: usize) -> usize {
        self.first + (i - self.first + 1) % self.count
    }
    /// The turn at the start of edge `i`: positive is a corner of the shape,
    /// negative is the boundary turning away from it.
    fn turn(&self, i: usize) -> f64 {
        let (a, b) = (self.edges[self.prev(i)].dir, self.edges[i].dir);
        cross(a, b).atan2(dot(a, b))
    }
    /// How far from a slightly turned vertex the boundary is treated as a curve.
    /// Such a vertex is where a curve was flattened, not a corner; taking the
    /// edges as they are would dip the tool towards every facet. Rounding g of an
    /// edge beside a turn t moves the cut about g*t/2, so g is held to 0.04/t.
    fn blend(&self, t: f64, a: usize, b: usize) -> f64 {
        if t > 1e-6 && t < SHARP {
            (self.edges[a].len / 2.0).min(self.edges[b].len / 2.0).min(0.04 / t)
        } else {
            0.0
        }
    }
    fn place(&self, p: P, n: P, skip: [usize; 2]) -> [f64; 3] {
        let r = inscribed(p, n, self.edges, skip, self.max_r);
        [p[0] + r * n[0], p[1] + r * n[1], r]
    }
    /// The tool position (x, y, radius) for a place on the boundary.
    fn sample(&self, at: Station) -> [f64; 3] {
        let i = at.edge;
        let e = &self.edges[i];
        let p = [e.a[0] + e.dir[0] * at.s, e.a[1] + e.dir[1] * at.s];
        let (t0, t1) = (self.turn(i), self.turn(self.next(i)));
        let (g0, g1) = (self.blend(t0, self.prev(i), i), self.blend(t1, i, self.next(i)));
        let (from_start, from_end) = (at.s, e.len - at.s);
        // lean the normal towards the neighbouring edge's, reaching the bisector at the vertex
        let (lean, skip) = if from_start < g0 && from_start <= from_end {
            (-t0 / 2.0 * (1.0 - from_start / g0), [self.prev(i), i])
        } else if from_end < g1 {
            (t1 / 2.0 * (1.0 - from_end / g1), [i, self.next(i)])
        } else {
            (0.0, [i, i])
        };
        let n = [e.n[0] * lean.cos() - e.n[1] * lean.sin(), e.n[0] * lean.sin() + e.n[1] * lean.cos()];
        self.place(p, n, skip)
    }
    /// Halfway along the boundary between two places on the same or adjoining edges.
    fn between(&self, a: Station, b: Station) -> (Station, f64) {
        if a.edge == b.edge {
            return (Station { edge: a.edge, s: (a.s + b.s) / 2.0 }, b.s - a.s);
        }
        let rest = self.edges[a.edge].len - a.s;
        let half = (rest + b.s) / 2.0;
        let mid = if half <= rest { Station { edge: a.edge, s: a.s + half } } else { Station { edge: b.edge, s: half - rest } };
        (mid, rest + b.s)
    }
    /// Add positions between two neighbours wherever the path is not straight there.
    fn fill(&self, a: Station, qa: [f64; 3], b: Station, qb: [f64; 3], depth: u32, out: &mut Vec<[f64; 3]>) {
        let (mid, span) = self.between(a, b);
        if depth >= 10 || span < 0.004 {
            return;
        }
        let qm = self.sample(mid);
        let off = (0..3).map(|k| (qm[k] - (qa[k] + qb[k]) / 2.0).powi(2)).sum::<f64>().sqrt();
        if off > 0.008 {
            self.fill(a, qa, mid, qm, depth + 1, out);
            out.push(qm);
            self.fill(mid, qm, b, qb, depth + 1, out);
        }
    }
}

/// Tool positions (x, y, radius) round one loop of the boundary, in order.
fn trace(loop_edges: std::ops::Range<usize>, edges: &[Edge], max_r: f64, step: f64) -> Vec<[f64; 3]> {
    let t = Tracer { edges, first: loop_edges.start, count: loop_edges.len(), max_r };
    let mut out: Vec<[f64; 3]> = Vec::new();
    // the last place sampled and its position; None after a corner, where a new stretch starts
    let mut last: Option<(Station, [f64; 3])> = None;
    let visit = |at: Station, forced: Option<[f64; 3]>, out: &mut Vec<[f64; 3]>, last: &mut Option<(Station, [f64; 3])>| {
        let q = forced.unwrap_or_else(|| t.sample(at));
        if let Some((a, qa)) = *last {
            t.fill(a, qa, at, q, 0, out);
        }
        out.push(q);
        *last = Some((at, q));
    };
    for i in loop_edges.clone() {
        let e = &edges[i];
        let t0 = t.turn(i);
        let p = t.prev(i);
        if t0 >= SHARP {
            // a corner: the tool comes up to the surface
            let tip = [e.a[0], e.a[1], 0.0];
            visit(Station { edge: p, s: edges[p].len }, Some(tip), &mut out, &mut last);
            last = Some((Station { edge: i, s: 0.0 }, tip));
        } else if t0 <= -FAN {
            // the boundary turns away: swing the tool round the vertex
            visit(Station { edge: p, s: edges[p].len }, None, &mut out, &mut last);
            let n0 = edges[p].n;
            let steps = (-t0 / FAN).ceil() as usize;
            for k in 1..steps {
                let a = t0 * k as f64 / steps as f64;
                let n = [n0[0] * a.cos() - n0[1] * a.sin(), n0[0] * a.sin() + n0[1] * a.cos()];
                out.push(t.place(e.a, n, [p, i]));
            }
            last = None;
            visit(Station { edge: i, s: 0.0 }, None, &mut out, &mut last);
        }
        let m = (e.len / step).ceil().max(1.0) as usize;
        for j in 0..m {
            visit(Station { edge: i, s: e.len * (j as f64 + 0.5) / m as f64 }, None, &mut out, &mut last);
        }
    }
    // close the loop: from the last place round to the first
    if let Some((a, qa)) = last {
        let b = Station { edge: loop_edges.start, s: edges[loop_edges.start].len / (2.0 * (edges[loop_edges.start].len / step).ceil().max(1.0)) };
        if t.turn(loop_edges.start) > -FAN && t.turn(loop_edges.start) < SHARP {
            let qb = t.sample(b);
            t.fill(a, qa, b, qb, 0, &mut out);
        }
    }
    out
}

/// Drop points that lie on the straight line between their neighbours.
fn simplify(pts: &[[f64; 3]]) -> Vec<[f64; 3]> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = vec![pts[0]];
    let mut anchor = 0;
    for i in 2..pts.len() {
        let (a, b) = (pts[anchor], pts[i]);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let l2 = ab.iter().map(|v| v * v).sum::<f64>();
        let off = (anchor + 1..i).any(|k| {
            let ap = [pts[k][0] - a[0], pts[k][1] - a[1], pts[k][2] - a[2]];
            let t = if l2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / l2).clamp(0.0, 1.0) } else { 0.0 };
            (0..3).map(|j| (ap[j] - t * ab[j]).powi(2)).sum::<f64>().sqrt() > SIMPLIFY
        });
        if off {
            out.push(pts[i - 1]);
            anchor = i - 1;
        }
    }
    out.push(pts[pts.len() - 1]);
    out
}

const SAME: f64 = 0.02; // mm: a stretch this close to one already cut, in x, y and depth, is that cut again
const NEAR_BEHIND: f64 = 0.1; // mm of path just behind the tool that does not count as "already cut"
const BRIDGE: f64 = 0.5; // mm: cut again across a repeat shorter than this, sooner than lift for it
const CELL: f64 = 1.0;

/// The stretches kept so far, by the 1 mm squares they pass through.
#[derive(Default)]
struct Kept {
    segs: Vec<([f64; 3], [f64; 3], usize, f64)>, // from, to, which path, distance along it at the end
    grid: std::collections::HashMap<(i64, i64), Vec<usize>>,
}

impl Kept {
    fn add(&mut self, a: [f64; 3], b: [f64; 3], path: usize, end_at: f64) {
        let cell = |v: f64| (v / CELL).floor() as i64;
        for gx in cell(a[0].min(b[0]) - SAME)..=cell(a[0].max(b[0]) + SAME) {
            for gy in cell(a[1].min(b[1]) - SAME)..=cell(a[1].max(b[1]) + SAME) {
                self.grid.entry((gx, gy)).or_default().push(self.segs.len());
            }
        }
        self.segs.push((a, b, path, end_at));
    }
    /// Is `p`, on a move heading `dir`, on a stretch already kept? The path just
    /// behind it does not count, unless the tool has turned back along it.
    fn has(&self, p: [f64; 3], dir: [f64; 3], path: usize, at: f64) -> bool {
        let Some(near) = self.grid.get(&((p[0] / CELL).floor() as i64, (p[1] / CELL).floor() as i64)) else {
            return false;
        };
        near.iter().any(|&i| {
            let (a, b, of, end_at) = self.segs[i];
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            if of == path && at - end_at < NEAR_BEHIND && ab[0] * dir[0] + ab[1] * dir[1] + ab[2] * dir[2] > 0.0 {
                return false;
            }
            let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let l2 = ab.iter().map(|v| v * v).sum::<f64>();
            let t = if l2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / l2).clamp(0.0, 1.0) } else { 0.0 };
            (0..3).map(|j| (ap[j] - t * ab[j]).powi(2)).sum::<f64>() <= SAME * SAME
        })
    }
}

/// Cut closed paths (x, y, z) into open runs that leave out every stretch
/// lying along one cut before it, in this path or an earlier one.
fn once(paths: &[Vec<[f64; 3]>]) -> Vec<Vec<[f64; 3]>> {
    let mut kept = Kept::default();
    let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
    for (path, pts) in paths.iter().enumerate() {
        let mut run: Vec<[f64; 3]> = Vec::new();
        // repeats met since the last new stretch: (from, to, distance along at the end)
        let mut pending: Vec<([f64; 3], [f64; 3], f64)> = Vec::new();
        let mut pending_len = 0.0;
        let mut at = 0.0;
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let l = (0..3).map(|j| (b[j] - a[j]).powi(2)).sum::<f64>().sqrt();
            let start = at;
            at += l;
            if l < 1e-9 {
                continue;
            }
            let n = (l / 0.1).ceil() as usize;
            let repeat = (0..=n).all(|i| {
                let t = i as f64 / n as f64;
                kept.has([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])], [b[0] - a[0], b[1] - a[1], b[2] - a[2]], path, start + t * l)
            });
            if repeat {
                pending.push((a, b, at));
                pending_len += l;
                if pending_len > BRIDGE && run.len() > 1 {
                    runs.push(std::mem::take(&mut run));
                }
                continue;
            }
            if pending_len <= BRIDGE && !run.is_empty() {
                // a short repeat in the middle of new path: cut across it
                for (pa, pb, end_at) in pending.drain(..) {
                    kept.add(pa, pb, path, end_at);
                    run.push(pb);
                }
            } else {
                run.clear();
            }
            pending.clear();
            pending_len = 0.0;
            if run.is_empty() {
                run.push(a);
            }
            run.push(b);
            kept.add(a, b, path, at);
        }
        if run.len() > 1 {
            runs.push(run);
        }
    }
    runs
}

pub struct VCarve {
    pub segments: Vec<Segment>,
    /// Deepest the tool goes, mm (positive).
    pub depth: f64,
    /// The shape is wider than the bit could carve: its middle is left standing.
    pub too_wide: bool,
}

/// V-carve the shape inside `outer`, leaving `islands` standing.
///
/// `angle` is the bit's included angle in degrees; `max_r` half the widest
/// cut allowed (from the bit's diameter and the depth limit); `step` the
/// spacing of tool positions along the boundary.
pub fn vcarve(outer: &Polyline<f64>, islands: &[Polyline<f64>], angle: f64, max_r: f64, stepdown: f64, step: f64) -> Result<VCarve, String> {
    vcarve_from(outer, islands, angle, max_r, stepdown, step, 0.0)
}

/// `vcarve` with the whole carve `start` lower, through wood that is still
/// there: the bit's cone reaches the drawn edge `start` below the surface and
/// cuts past it above that, and the passes begin at the real surface. This is
/// the plug of an inlay. The moves' heights are from the real surface.
pub fn vcarve_from(outer: &Polyline<f64>, islands: &[Polyline<f64>], angle: f64, max_r: f64, stepdown: f64, step: f64, start: f64) -> Result<VCarve, String> {
    if !(angle >= 10.0 && angle <= 170.0) {
        return Err(format!("a V-bit angle of {angle} degrees cannot be carved; use 10 to 170"));
    }
    if max_r <= 0.0 {
        return Err("the depth limit leaves nothing to carve".into());
    }
    let slope = (angle.to_radians() / 2.0).tan(); // radius per depth
    let mut edges: Vec<Edge> = Vec::new();
    let mut loops = Vec::new();
    let rings = std::iter::once(ring_of(outer, true)).chain(islands.iter().map(|i| ring_of(i, false)));
    for ring in rings {
        let start = edges.len();
        for w in ring.windows(2) {
            let d = sub(w[1], w[0]);
            let l = len(d);
            if l > 1e-9 {
                let dir = [d[0] / l, d[1] / l];
                edges.push(Edge { a: w[0], b: w[1], dir, len: l, n: [-dir[1], dir[0]] });
            }
        }
        if edges.len() - start < 3 {
            return Err("a shape to carve has no area".into());
        }
        // join up exactly after dropping tiny edges
        for i in start..edges.len() {
            let nxt = if i + 1 == edges.len() { start } else { i + 1 };
            edges[i].b = edges[nxt].a;
        }
        loops.push(start..edges.len());
    }

    let mut paths: Vec<Vec<[f64; 3]>> = Vec::new();
    let (mut deepest, mut widest) = (0.0f64, 0.0f64);
    for l in &loops {
        let mut pts = trace(l.clone(), &edges, max_r, step);
        if pts.len() < 2 {
            continue;
        }
        // start where the cut is shallowest, so the first plunge is the smallest
        let s = (0..pts.len()).min_by(|&a, &b| pts[a][2].total_cmp(&pts[b][2])).unwrap_or(0);
        pts.rotate_left(s);
        let first = pts[0];
        pts.push(first);
        for p in pts.iter_mut() {
            widest = widest.max(p[2]);
            p[2] = -p[2] / slope; // radius -> z
            deepest = deepest.max(-p[2]);
            p[2] -= start;
        }
        paths.push(pts);
    }
    if deepest <= 1e-6 {
        return Err("the shape is too small to carve".into());
    }

    let runs = once(&paths);
    let mut segments = Vec::new();
    let mut above = 0.0; // the level the pass before reached
    let deepest = deepest + start;
    for level in levels(deepest, stepdown.max(0.01)) {
        for pts in &runs {
            // this pass only has work where the full depth is below the last pass
            let n = pts.len();
            let need = |i: usize| pts[i][2] < above - 1e-6;
            let mut i = 0;
            while i < n {
                if !need(i) {
                    i += 1;
                    continue;
                }
                // from the point before the first that needs cutting to the point after the last
                let begin = i.saturating_sub(1);
                while i < n && need(i) {
                    i += 1;
                }
                let part: Vec<[f64; 3]> = (begin..=i.min(n - 1)).map(|k| [pts[k][0], pts[k][1], pts[k][2].max(level)]).collect();
                if part.len() < 2 {
                    continue;
                }
                let part = simplify(&part);
                let mut moves = vec![Move { x: part[0][0], y: part[0][1], z: part[0][2], kind: Kind::Plunge }];
                moves.extend(part[1..].iter().map(|p| Move { x: p[0], y: p[1], z: p[2], kind: Kind::Feed }));
                segments.push(Segment { approach_z: CLEARANCE, moves, link: false });
            }
        }
        above = level;
    }
    Ok(VCarve { segments, depth: deepest, too_wide: widest >= max_r - 1e-6 })
}
