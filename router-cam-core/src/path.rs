//! 2.5D toolpaths: profile, pocket and drill. Millimetres, Z0 = top of stock.
//!
//! An operation returns Segments: a run of moves the machine reaches by a rapid
//! at safe height, a rapid down to `approach_z`, then the moves in order. A
//! segment with `link` carries on from where the last one ended, at depth.

use cavalier_contours::core::math::Vector2;
use cavalier_contours::polyline::{PlineSource, PlineSourceMut, PlineVertex, Polyline};
use cavalier_contours::shape_algorithms::{Shape, ShapeOffsetOptions};

use crate::sketch::dist;

pub const TOL: f64 = 0.005; // arc flattening
pub const CLEARANCE: f64 = 2.0; // rapid down to this far above the surface being entered

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Feed,
    Plunge,
    Ramp,
    Rapid,
}

#[derive(Debug, Clone, Copy)]
pub struct Move {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub approach_z: f64,
    pub moves: Vec<Move>,
    pub link: bool,
}

pub struct Tabs {
    pub count: usize,
    pub width: f64,
    pub height: f64,
}

pub type Ring = Vec<[f64; 2]>; // closed: first == last

pub fn levels(depth: f64, stepdown: f64) -> Vec<f64> {
    let n = (depth / stepdown - 1e-9).ceil().max(1.0) as usize;
    (1..=n).map(|i| -depth * i as f64 / n as f64).collect()
}

pub fn signed_area(p: &[[f64; 2]]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1]).sum::<f64>() / 2.0
}

fn perimeter(ring: &Ring) -> f64 {
    ring.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// A polyline with arcs as a closed ring of points running the wanted way.
pub fn ring_of(pl: &Polyline<f64>, ccw: bool) -> Ring {
    let flat = pl.arcs_to_approx_lines(TOL).unwrap_or_else(|| pl.clone());
    let mut pts: Ring = Vec::with_capacity(flat.vertex_count() + 1);
    for v in flat.iter_vertexes() {
        let v: PlineVertex<f64> = v;
        if pts.last().map_or(true, |l| dist(*l, [v.x, v.y]) > 1e-9) {
            pts.push([v.x, v.y]);
        }
    }
    if pts.len() > 1 && dist(pts[0], pts[pts.len() - 1]) < 1e-9 {
        pts.pop();
    }
    if (signed_area(&pts) > 0.0) != ccw {
        pts.reverse();
    }
    let first = pts[0];
    pts.push(first);
    pts
}

/// The tool-centre paths one radius outside or inside a counter-clockwise loop.
pub fn offset_loops(pl: &Polyline<f64>, r: f64, outside: bool) -> Vec<Polyline<f64>> {
    // cavalier_contours: a positive offset of a counter-clockwise loop goes inward
    pl.parallel_offset(if outside { -r } else { r })
}

/// Start the ring at its point nearest `p`, adding a vertex there.
pub fn rotate_to(ring: &Ring, p: [f64; 2]) -> Ring {
    let mut best = (f64::MAX, 0usize, ring[0]);
    for i in 0..ring.len() - 1 {
        let (a, b) = (ring[i], ring[i + 1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
        let q = [a[0] + t * dx, a[1] + t * dy];
        let d = dist(p, q);
        if d < best.0 {
            best = (d, i, q);
        }
    }
    let (_, i, start) = best;
    let mut out: Ring = vec![start];
    let body = ring[i + 1..ring.len() - 1].iter().chain(ring[..=i].iter()).chain(std::iter::once(&start));
    for q in body {
        if dist(*q, out[out.len() - 1]) > 1e-9 {
            out.push(*q);
        }
    }
    if dist(out[0], out[out.len() - 1]) > 1e-9 {
        out.push(start);
    } else {
        let n = out.len();
        out[n - 1] = start;
    }
    out
}

/// One lap of a closed ring at `z_cut`, entered from `z_start`.
///
/// With `ramp_len` the tool descends along the first stretch of the lap and
/// then recuts that stretch at full depth; with 0 it plunges straight down.
/// `s0` is where on the ring the lap starts. `tabs` are (from, to) distances
/// along the ring where the tool stays at or above `tab_z`.
/// Returns the points and the distance along the ring where it ended.
pub fn contour(
    ring: &Ring,
    z_start: f64,
    z_cut: f64,
    ramp_len: f64,
    s0: f64,
    tabs: &[(f64, f64)],
    tab_z: Option<f64>,
) -> (Vec<[f64; 3]>, f64) {
    let seg: Vec<f64> = ring.windows(2).map(|w| dist(w[0], w[1])).collect();
    let mut cum = vec![0.0];
    for d in &seg {
        cum.push(cum[cum.len() - 1] + d);
    }
    let p = cum[cum.len() - 1];
    let ramp_len = ramp_len.clamp(0.0, p);
    let total = p + ramp_len;

    let xy = |s: f64| -> [f64; 2] {
        let s = s.rem_euclid(p);
        let (mut lo, mut hi) = (0usize, cum.len() - 1);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if cum[mid] <= s {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let t = if seg[lo] > 0.0 { (s - cum[lo]) / seg[lo] } else { 0.0 };
        [ring[lo][0] + t * (ring[lo + 1][0] - ring[lo][0]), ring[lo][1] + t * (ring[lo + 1][1] - ring[lo][1])]
    };
    let in_tab = |s: f64| -> bool {
        if tab_z.is_none() {
            return false;
        }
        let s = s.rem_euclid(p);
        tabs.iter().any(|(a, b)| (*a <= s && s < *b) || (*a <= s + p && s + p < *b))
    };
    let z_at = |s_rel: f64, probe: f64| -> f64 {
        let z = if ramp_len == 0.0 || s_rel >= ramp_len { z_cut } else { z_start + (z_cut - z_start) * s_rel / ramp_len };
        match tab_z {
            Some(tz) if in_tab(probe) => z.max(tz),
            _ => z,
        }
    };

    let mut stops = vec![0.0, total, ramp_len];
    for n in 0..3 {
        for c in &cum[..cum.len() - 1] {
            let s = c + n as f64 * p - s0;
            if s > 0.0 && s < total {
                stops.push(s);
            }
        }
        if tab_z.is_some() {
            for (a, b) in tabs {
                for edge in [a, b] {
                    let s = edge + n as f64 * p - s0;
                    if s > 0.0 && s < total {
                        stops.push(s);
                    }
                }
            }
        }
    }
    stops.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut merged = vec![stops[0]];
    for s in &stops[1..] {
        if s - merged[merged.len() - 1] > 1e-7 {
            merged.push(*s);
        }
    }

    let eps = 1e-6;
    let mut pts: Vec<[f64; 3]> = Vec::new();
    let start = xy(s0);
    if ramp_len == 0.0 || in_tab(s0 + eps) {
        pts.push([start[0], start[1], z_start]);
    }
    for s in merged {
        let q = xy(s0 + s);
        let before = if s > 0.0 { Some(z_at(s, s0 + s - eps)) } else { None };
        let after = if s < total { Some(z_at(s, s0 + s + eps)) } else { None };
        for z in [before, after].into_iter().flatten() {
            let same = pts.last().map_or(false, |l| (l[2] - z).abs() <= 1e-9 && dist([l[0], l[1]], q) <= 1e-9);
            if !same {
                pts.push([q[0], q[1], z]);
            }
        }
    }
    (pts, (s0 + total).rem_euclid(p))
}

fn to_moves(pts: &[[f64; 3]], skip_first: bool) -> Vec<Move> {
    let mut moves = Vec::with_capacity(pts.len());
    for (i, q) in pts.iter().enumerate() {
        let kind = if i == 0 {
            Kind::Plunge
        } else {
            let prev = pts[i - 1];
            let dz = q[2] - prev[2];
            let dxy = dist([q[0], q[1]], [prev[0], prev[1]]);
            if dz >= -1e-9 {
                Kind::Feed
            } else if dxy < 1e-9 {
                Kind::Plunge
            } else {
                Kind::Ramp
            }
        };
        if !(i == 0 && skip_first) {
            moves.push(Move { x: q[0], y: q[1], z: q[2], kind });
        }
    }
    moves
}

fn tab_spans(perimeter: f64, tabs: &Tabs, tool_d: f64) -> Result<Vec<(f64, f64)>, String> {
    if tabs.count == 0 {
        return Ok(Vec::new());
    }
    let span = tabs.width + tool_d; // the tool removes its own diameter from the tab
    if tabs.count as f64 * span > perimeter * 0.8 {
        return Err("the tabs do not fit on this outline; use fewer or narrower tabs".into());
    }
    let pitch = perimeter / tabs.count as f64;
    Ok((0..tabs.count).map(|i| ((i as f64 + 0.5) * pitch - span / 2.0, (i as f64 + 0.5) * pitch + span / 2.0)).collect())
}

/// How sharp inside corners are treated: a round tool leaves its own radius in
/// them, so a square-cornered part will not seat. A dogbone runs the tool into
/// the corner along its bisector; a T-bone along the longer of the corner's two
/// edges, so only the shorter wall is cut into.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Corners {
    AsCut,
    Dogbone,
    Tbone,
}

/// One corner to relieve: where the tool's centre sits in the corner, a radius
/// from both walls, and how far it then runs out and back.
#[derive(Debug, Clone, Copy)]
pub struct Relief {
    pub corner: [f64; 2],
    pub centre: [f64; 2],
    pub end: [f64; 2],
}

/// The corners of a loop a tool of radius `r` cannot reach: those between two
/// straight edges that turn 30 to 150 degrees towards the side the tool is on
/// (`inside` the loop, or outside it).
pub fn reliefs(pl: &Polyline<f64>, inside: bool, r: f64, style: Corners) -> Vec<Relief> {
    let n = pl.vertex_count();
    if style == Corners::AsCut || n < 3 || !pl.is_closed() {
        return Vec::new();
    }
    let ccw = pl.area() > 0.0;
    let mut out = Vec::new();
    for i in 0..n {
        let (a, v, b) = (pl.at((i + n - 1) % n), pl.at(i), pl.at((i + 1) % n));
        if a.bulge.abs() > 1e-9 || v.bulge.abs() > 1e-9 {
            continue; // an arc meets this corner
        }
        let (l1, l2) = (dist([a.x, a.y], [v.x, v.y]), dist([v.x, v.y], [b.x, b.y]));
        if l1 < 1e-6 || l2 < 1e-6 {
            continue;
        }
        let (u1, u2) = ([(v.x - a.x) / l1, (v.y - a.y) / l1], [(b.x - v.x) / l2, (b.y - v.y) / l2]);
        let turn = (u1[0] * u2[1] - u1[1] * u2[0]).atan2(u1[0] * u2[0] + u1[1] * u2[1]);
        // a left turn of a counter-clockwise loop is a corner the inside cannot reach into
        if (turn > 0.0) != (ccw == inside) {
            continue;
        }
        let deg = turn.abs().to_degrees();
        if !(30.0..=150.0).contains(&deg) {
            continue;
        }
        let half = (std::f64::consts::PI - turn.abs()) / 2.0; // half the corner's own angle
        let (bx, by) = (u2[0] - u1[0], u2[1] - u1[1]);
        let bl = bx.hypot(by);
        let reach = r / half.sin();
        let centre = [v.x + bx / bl * reach, v.y + by / bl * reach];
        let end = match style {
            Corners::Dogbone => [centre[0] - bx / bl * (reach - r), centre[1] - by / bl * (reach - r)],
            _ => {
                let t = r / half.tan();
                let w = if l1 >= l2 { u1 } else { [-u2[0], -u2[1]] };
                [centre[0] + w[0] * t, centre[1] + w[1] * t]
            }
        };
        out.push(Relief { corner: [v.x, v.y], centre, end });
    }
    out
}

/// Add each relief the ring passes through as a run out and back; says how many.
/// A corner the tool's path does not reach (too narrow a place) gets none.
fn relieve(ring: &mut Ring, rel: &[Relief]) -> usize {
    let mut made = 0;
    for c in rel {
        if let Some(i) = (0..ring.len() - 1).find(|i| dist(ring[*i], c.centre) < 2e-3) {
            let at = ring[i];
            ring.insert(i + 1, c.end);
            ring.insert(i + 2, at);
            made += 1;
        }
    }
    made
}

/// Cut along one side of a counter-clockwise loop, climb cutting, in passes.
pub fn profile(
    pl: &Polyline<f64>,
    outside: bool,
    tool_d: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
    tabs: Option<&Tabs>,
) -> Result<Vec<Segment>, String> {
    profile_at(pl, tool_d / 2.0, outside, tool_d, depth, stepdown, ramp_len, tabs)
}

/// Cut along a counter-clockwise loop with the tool's centre `offset` outside
/// or inside it (0: on the line itself), climb cutting, in passes. `tool_d` is
/// only what the tool takes off a tab's length. A V-bit run this way a little
/// outside an edge chamfers it; any tool run on the line engraves it.
#[allow(clippy::too_many_arguments)]
pub fn profile_at(
    pl: &Polyline<f64>,
    offset: f64,
    outside: bool,
    tool_d: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
    tabs: Option<&Tabs>,
) -> Result<Vec<Segment>, String> {
    profile_relieved(pl, offset, outside, tool_d, depth, stepdown, ramp_len, tabs, &[]).map(|r| r.0)
}

/// `profile_at` with corner reliefs (from `reliefs`) added where the path passes
/// them. Also returns how many were made.
#[allow(clippy::too_many_arguments)]
pub fn profile_relieved(
    pl: &Polyline<f64>,
    offset: f64,
    outside: bool,
    tool_d: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
    tabs: Option<&Tabs>,
    rel: &[Relief],
) -> Result<(Vec<Segment>, usize), String> {
    let mut made = 0;
    let loops = if offset.abs() < 1e-6 { vec![pl.clone()] } else { offset_loops(pl, offset, outside) };
    if loops.is_empty() {
        return Err("the tool does not fit inside this shape".into());
    }
    let mut out = Vec::new();
    for l in &loops {
        // climb: clockwise round the outside of a part, counter-clockwise inside a hole
        let mut ring = ring_of(l, !outside);
        made += relieve(&mut ring, rel);
        let per = perimeter(&ring);
        let (spans, tab_z) = match tabs {
            Some(t) if t.count > 0 => (tab_spans(per, t, tool_d)?, Some(-depth + t.height)),
            _ => (Vec::new(), None),
        };
        let mut pts: Vec<[f64; 3]> = Vec::new();
        let (mut s, mut z_prev) = (0.0, 0.0);
        for z in levels(depth, stepdown) {
            let (lap, end) = contour(&ring, z_prev, z, ramp_len, s, &spans, tab_z);
            let skip = pts.last().map_or(false, |l| l == &lap[0]);
            pts.extend_from_slice(if skip { &lap[1..] } else { &lap[..] });
            s = end;
            z_prev = z;
        }
        out.push(Segment { approach_z: CLEARANCE, moves: to_moves(&pts, false), link: false });
    }
    Ok((out, made))
}

fn v2(p: [f64; 2]) -> Vector2<f64> {
    Vector2::new(p[0], p[1])
}

/// Is the tool centre allowed at `p`: inside the pocket, a radius clear of its
/// wall and of every island?
fn clear_at(outer: &Polyline<f64>, islands: &[Polyline<f64>], r: f64, p: [f64; 2]) -> bool {
    let far = |pl: &Polyline<f64>| pl.closest_point(v2(p), 1e-5).map_or(false, |c| c.distance >= r - 1e-4);
    outer.winding_number(v2(p)) != 0 && far(outer) && islands.iter().all(|i| i.winding_number(v2(p)) == 0 && far(i))
}

/// Clear the inside of a counter-clockwise loop, leaving any islands standing,
/// with offset rings worked from the middle outwards.
pub fn pocket(
    outer: &Polyline<f64>,
    islands: &[Polyline<f64>],
    tool_d: f64,
    stepover: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
) -> Result<Vec<Segment>, String> {
    pocket_inset(outer, islands, 0.0, tool_d, stepover, depth, stepdown, ramp_len)
}

/// A pocket whose wall stands `inset` in from the loop and out from the
/// islands: the flat middle of a shape whose edges a V-bit cuts.
#[allow(clippy::too_many_arguments)]
pub fn pocket_inset(
    outer: &Polyline<f64>,
    islands: &[Polyline<f64>],
    inset: f64,
    tool_d: f64,
    stepover: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
) -> Result<Vec<Segment>, String> {
    pocket_relieved(outer, islands, inset, tool_d, stepover, depth, stepdown, ramp_len, &[]).map(|r| r.0)
}

/// `pocket_inset` with corner reliefs added to the pass along the wall.
#[allow(clippy::too_many_arguments)]
pub fn pocket_relieved(
    outer: &Polyline<f64>,
    islands: &[Polyline<f64>],
    inset: f64,
    tool_d: f64,
    stepover: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
    rel: &[Relief],
) -> Result<(Vec<Segment>, usize), String> {
    if !(0.05..=0.5).contains(&stepover) {
        return Err("the pocket stepover must be between 0.05 and 0.5 of the tool diameter".into());
    }
    let r = tool_d / 2.0;
    let step = stepover * tool_d;
    let mut plines = vec![outer.clone()];
    for i in islands {
        let mut cw = i.clone();
        if cw.area() > 0.0 {
            cw.invert_direction_mut();
        }
        plines.push(cw);
    }
    let shape = Shape::from_plines(plines);

    let mut rings: Vec<(usize, Ring)> = Vec::new();
    let mut k = 0usize;
    loop {
        let off = shape.parallel_offset(inset + r + k as f64 * step, ShapeOffsetOptions::new());
        if off.ccw_plines.is_empty() && off.cw_plines.is_empty() {
            break;
        }
        for l in &off.ccw_plines {
            rings.push((k, ring_of(&l.polyline, true)));
        }
        for l in &off.cw_plines {
            rings.push((k, ring_of(&l.polyline, false)));
        }
        k += 1;
        if k > 100_000 {
            return Err("the pocket is too large for this stepover".into());
        }
    }
    if rings.is_empty() {
        return Err("the tool does not fit in this pocket".into());
    }
    rings.sort_by(|a, b| b.0.cmp(&a.0));
    let mut made = 0;
    for (k, ring) in rings.iter_mut() {
        if *k == 0 {
            made += relieve(ring, rel);
        }
    }

    let mut out = Vec::new();
    let mut z_prev = 0.0;
    for z in levels(depth, stepdown) {
        let mut pos: Option<[f64; 2]> = None;
        for (_, ring) in &rings {
            let ring = match pos {
                Some(p) => rotate_to(ring, p),
                None => ring.clone(),
            };
            let start = ring[0];
            let linked = pos.map_or(false, |p| {
                let d = dist(p, start);
                let n = (d / 0.25).ceil().max(1.0) as usize;
                d <= 2.5 * step
                    && (0..=n).all(|i| {
                        let t = i as f64 / n as f64;
                        clear_at(outer, islands, inset + r, [p[0] + t * (start[0] - p[0]), p[1] + t * (start[1] - p[1])])
                    })
            });
            let seg = if linked {
                let (pts, _) = contour(&ring, z, z, 0.0, 0.0, &[], None);
                let mut moves = vec![Move { x: pts[0][0], y: pts[0][1], z: pts[0][2], kind: Kind::Feed }];
                moves.extend(to_moves(&pts, true));
                Segment { approach_z: z, moves, link: true }
            } else {
                let (pts, _) = contour(&ring, z_prev, z, ramp_len, 0.0, &[], None);
                Segment { approach_z: z_prev + CLEARANCE, moves: to_moves(&pts, false), link: false }
            };
            let last = seg.moves[seg.moves.len() - 1];
            pos = Some([last.x, last.y]);
            out.push(seg);
        }
        z_prev = z;
    }
    Ok((out, made))
}

/// How far apart, at most, the rings of a pocket may lie for a tool with rounded corners to
/// leave its floor flat, where `flat` is how far from its axis it still cuts (as good as) flat.
/// The wood between two rings is furthest from them in the corners, the further the sharper:
/// there it is half of `step / sin(half the corner)` away.
pub fn floor_step(outer: &Polyline<f64>, islands: &[Polyline<f64>], flat: f64) -> f64 {
    let mut sharpest = 1.0f64;
    for (l, ccw) in std::iter::once((outer, true)).chain(islands.iter().map(|i| (i, false))) {
        // with the pocket on its left, a corner of the pocket is a turn to the left
        let mut ring = ring_of(l, ccw);
        ring.dedup_by(|a, b| dist(*a, *b) < 1e-6);
        if ring.len() < 4 {
            continue;
        }
        ring.push(ring[1]); // (it ends where it starts)
        for w in ring.windows(3) {
            let (a, b) = ([w[1][0] - w[0][0], w[1][1] - w[0][1]], [w[2][0] - w[1][0], w[2][1] - w[1][1]]);
            let turn = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
            if turn > 0.0 {
                sharpest = sharpest.min(((std::f64::consts::PI - turn) / 2.0).sin());
            }
        }
    }
    flat * (2.0 * sharpest).min(1.0)
}

/// Does flat clearing leave wood standing where a mating part needs room?
///
/// The flat middle of a V-carved shape is the shape inset by `inset`; an end
/// mill of radius `rc` clears what it can reach of it, and the V-bit running
/// along its edge cuts low enough within `band` of that edge. Counts sample
/// points (0.5 mm apart) further in than `band` that the end mill misses:
/// narrow necks and the tips of sharp corners.
pub fn left_standing(outer: &Polyline<f64>, islands: &[Polyline<f64>], inset: f64, band: f64, rc: f64) -> usize {
    if band >= rc {
        return 0; // whatever the end mill misses is within its own radius of the edge
    }
    let mut plines = vec![outer.clone()];
    for i in islands {
        let mut cw = i.clone();
        if cw.area() > 0.0 {
            cw.invert_direction_mut();
        }
        plines.push(cw);
    }
    let shape = Shape::from_plines(plines);
    let all = |off: f64| -> Vec<Polyline<f64>> {
        let o = shape.parallel_offset(off, ShapeOffsetOptions::new());
        o.ccw_plines.iter().chain(o.cw_plines.iter()).map(|l| l.polyline.clone()).collect()
    };
    let reach = all(inset + rc); // where the end mill's centre goes
    let mut bad = 0;
    for l in all(inset + band + 0.02) {
        let ring = ring_of(&l, true);
        for w in ring.windows(2) {
            let n = (dist(w[0], w[1]) / 0.5).ceil().max(1.0) as usize;
            for k in 0..n {
                let t = k as f64 / n as f64;
                let p = [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])];
                let near = reach.iter().filter_map(|c| c.closest_point(v2(p), 1e-5)).map(|c| c.distance).fold(f64::MAX, f64::min);
                if near > rc + 0.05 {
                    bad += 1;
                }
            }
        }
    }
    bad
}

struct Piece {
    k: usize,
    pts: Vec<[f64; 2]>,
    closed: bool,
}

/// The stretches of a ring where `needed` holds, each lengthened by `lead` at both ends.
fn stretches(ring: &Ring, k: usize, lead: f64, needed: &dyn Fn([f64; 2]) -> bool) -> Vec<Piece> {
    let mut cum = vec![0.0];
    for w in ring.windows(2) {
        cum.push(cum[cum.len() - 1] + dist(w[0], w[1]));
    }
    let p = cum[cum.len() - 1];
    if p < 1e-6 {
        return Vec::new();
    }
    let xy = |s: f64| -> [f64; 2] {
        let s = s.rem_euclid(p);
        let i = cum.partition_point(|c| *c <= s).clamp(1, cum.len() - 1) - 1;
        let l = cum[i + 1] - cum[i];
        let t = if l > 0.0 { (s - cum[i]) / l } else { 0.0 };
        [ring[i][0] + t * (ring[i + 1][0] - ring[i][0]), ring[i][1] + t * (ring[i + 1][1] - ring[i][1])]
    };
    let n = (p / 0.25).ceil().max(8.0) as usize;
    let h = p / n as f64;
    let flags: Vec<bool> = (0..n).map(|i| needed(xy(i as f64 * h))).collect();
    if flags.iter().all(|f| !f) {
        return Vec::new();
    }
    if flags.iter().all(|f| *f) {
        return vec![Piece { k, pts: ring.clone(), closed: true }];
    }
    // where it changes between two samples, to a hundredth of a millimetre
    let edge = |mut off: f64, mut on: f64| -> f64 {
        for _ in 0..6 {
            let mid = (off + on) / 2.0;
            if needed(xy(mid)) {
                on = mid;
            } else {
                off = mid;
            }
        }
        on
    };
    let first = (0..n).find(|i| flags[*i] && !flags[(i + n - 1) % n]).unwrap();
    let mut spans: Vec<(f64, f64)> = Vec::new();
    let mut i = first;
    while i < first + n {
        if flags[i % n] {
            let mut j = i;
            while flags[(j + 1) % n] {
                j += 1;
            }
            let a = edge((i as f64 - 1.0) * h, i as f64 * h) - lead;
            let b = edge((j as f64 + 1.0) * h, j as f64 * h) + lead;
            match spans.last_mut() {
                Some(l) if a <= l.1 => l.1 = b,
                _ => spans.push((a, b)),
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    if spans.len() > 1 && spans[spans.len() - 1].1 - p >= spans[0].0 {
        let last = spans.pop().unwrap();
        spans[0].0 = last.0 - p;
    }
    if spans.len() == 1 && spans[0].1 - spans[0].0 >= p {
        return vec![Piece { k, pts: ring.clone(), closed: true }];
    }
    spans
        .into_iter()
        .map(|(a, b)| {
            let mut at: Vec<f64> = Vec::new();
            for turn in -2..=2 {
                for c in &cum[..cum.len() - 1] {
                    let s = c + turn as f64 * p;
                    if s > a + 1e-6 && s < b - 1e-6 {
                        at.push(s);
                    }
                }
            }
            at.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let mut pts = vec![xy(a)];
            pts.extend(at.into_iter().map(xy));
            pts.push(xy(b));
            Piece { k, pts, closed: false }
        })
        .collect()
}

/// Rest machining: what a pocket's tool of diameter `big_d` could not reach,
/// cut with a thinner tool.
///
/// The big tool clears everything within its radius of where its centre can
/// go. The thin tool follows its own offset rings, but only along the
/// stretches where it would cut wood the big tool left: inside corners, necks
/// too narrow for the big tool and parts it could not enter at all. Each
/// stretch starts and ends in space the big tool has cleared. Stretches that
/// lie together (one corner, one neck) are cut together, from the cleared side
/// towards the wall. Returns the cuts and how many such places there are.
#[allow(clippy::too_many_arguments)]
pub fn rest(
    outer: &Polyline<f64>,
    islands: &[Polyline<f64>],
    big_d: f64,
    tool_d: f64,
    stepover: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
) -> Result<(Vec<Segment>, usize), String> {
    rest_inset(outer, islands, 0.0, big_d, tool_d, stepover, depth, stepdown, ramp_len)
}

/// `rest` for a floor whose wall stands `inset` in from the loop and out from the
/// islands: what a flat clearing tool left of the flat middle of a V-carved shape.
#[allow(clippy::too_many_arguments)]
pub fn rest_inset(
    outer: &Polyline<f64>,
    islands: &[Polyline<f64>],
    inset: f64,
    big_d: f64,
    tool_d: f64,
    stepover: f64,
    depth: f64,
    stepdown: f64,
    ramp_len: f64,
) -> Result<(Vec<Segment>, usize), String> {
    if !(0.05..=0.5).contains(&stepover) {
        return Err("the rest tool's stepover must be between 0.05 and 0.5 of its diameter".into());
    }
    let (rb, r) = (big_d / 2.0, tool_d / 2.0);
    if r > rb - 0.05 {
        return Err("the rest tool must be thinner than the pocket's own tool".into());
    }
    let step = stepover * tool_d;
    let mut plines = vec![outer.clone()];
    for i in islands {
        let mut cw = i.clone();
        if cw.area() > 0.0 {
            cw.invert_direction_mut();
        }
        plines.push(cw);
    }
    let shape = Shape::from_plines(plines);
    let big = shape.parallel_offset(inset + rb, ShapeOffsetOptions::new());
    let reach: Vec<&Polyline<f64>> = big.ccw_plines.iter().chain(big.cw_plines.iter()).map(|l| &l.polyline).collect();
    // The thin tool at p cuts new wood when some of it lies further than the big tool's
    // radius from where the big tool's centre went.
    let needed = |p: [f64; 2]| -> bool {
        if clear_at(outer, islands, inset + rb, p) {
            return false;
        }
        let d = reach.iter().filter_map(|c| c.closest_point(v2(p), 1e-5)).map(|c| c.distance).fold(f64::MAX, f64::min);
        d + r > rb + 0.02
    };

    // a ring further than the big tool's radius from every wall lies where the big tool went
    let rings_out = ((rb - r) / step).ceil() as usize;
    let lead = r.min(1.0);
    let mut pieces: Vec<Piece> = Vec::new();
    for k in 0..=rings_out {
        let off = shape.parallel_offset(inset + r + k as f64 * step, ShapeOffsetOptions::new());
        for l in &off.ccw_plines {
            pieces.extend(stretches(&ring_of(&l.polyline, true), k, lead, &needed));
        }
        for l in &off.cw_plines {
            pieces.extend(stretches(&ring_of(&l.polyline, false), k, lead, &needed));
        }
    }
    if pieces.is_empty() {
        return Ok((Vec::new(), 0));
    }

    // stretches on neighbouring rings that run side by side belong to one place
    let samples: Vec<Vec<[f64; 2]>> = pieces
        .iter()
        .map(|pc| {
            let mut out = Vec::new();
            for w in pc.pts.windows(2) {
                let n = (dist(w[0], w[1]) / (step / 2.0)).ceil().max(1.0) as usize;
                out.extend((0..n).map(|i| {
                    let t = i as f64 / n as f64;
                    [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])]
                }));
            }
            out.push(pc.pts[pc.pts.len() - 1]);
            out
        })
        .collect();
    let boxes: Vec<[f64; 4]> = samples
        .iter()
        .map(|s| s.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, q| [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])]))
        .collect();
    let near = 1.6 * step;
    let mut group: Vec<usize> = (0..pieces.len()).collect();
    fn root(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    for i in 0..pieces.len() {
        for j in i + 1..pieces.len() {
            if pieces[i].k.abs_diff(pieces[j].k) != 1 {
                continue;
            }
            let (a, b) = (boxes[i], boxes[j]);
            if a[0] > b[2] + near || b[0] > a[2] + near || a[1] > b[3] + near || b[1] > a[3] + near {
                continue;
            }
            if samples[i].iter().any(|p| samples[j].iter().any(|q| dist(*p, *q) <= near)) {
                let (ri, rj) = (root(&mut group, i), root(&mut group, j));
                group[ri] = rj;
            }
        }
    }
    let mut places: Vec<Vec<usize>> = Vec::new();
    let mut seen: Vec<usize> = Vec::new();
    for i in 0..pieces.len() {
        let g = root(&mut group, i);
        match seen.iter().position(|s| *s == g) {
            Some(at) => places[at].push(i),
            None => {
                seen.push(g);
                places.push(vec![i]);
            }
        }
    }

    let mut out = Vec::new();
    for place in &mut places {
        place.sort_by(|a, b| pieces[*b].k.cmp(&pieces[*a].k)); // the wall last
        let mut z_prev = 0.0;
        for z in levels(depth, stepdown) {
            let mut pos: Option<[f64; 2]> = None;
            for i in place.iter() {
                let pc = &pieces[*i];
                let pts: Vec<[f64; 2]> = match pos {
                    Some(p) if pc.closed => rotate_to(&pc.pts, p),
                    // the pass along the wall keeps the ring's direction; the others start at their nearer end
                    Some(p) if pc.k > 0 && dist(p, pc.pts[pc.pts.len() - 1]) < dist(p, pc.pts[0]) => pc.pts.iter().rev().copied().collect(),
                    _ => pc.pts.clone(),
                };
                let start = pts[0];
                let linked = pos.map_or(false, |p| {
                    let d = dist(p, start);
                    let n = (d / 0.25).ceil().max(1.0) as usize;
                    d <= 3.0 * tool_d && (0..=n).all(|i| {
                        let t = i as f64 / n as f64;
                        clear_at(outer, islands, inset + r, [p[0] + t * (start[0] - p[0]), p[1] + t * (start[1] - p[1])])
                    })
                });
                let seg = if linked {
                    let mut moves = vec![Move { x: start[0], y: start[1], z, kind: Kind::Feed }];
                    moves.extend(pts[1..].iter().map(|q| Move { x: q[0], y: q[1], z, kind: Kind::Feed }));
                    Segment { approach_z: z, moves, link: true }
                } else if pc.closed {
                    // a part the big tool never entered: ramp in, as a pocket does
                    let (p3, _) = contour(&pts, z_prev, z, ramp_len, 0.0, &[], None);
                    Segment { approach_z: z_prev + CLEARANCE, moves: to_moves(&p3, false), link: false }
                } else {
                    // an open stretch starts where the big tool has cut to full depth
                    let mut moves = vec![Move { x: start[0], y: start[1], z, kind: Kind::Plunge }];
                    moves.extend(pts[1..].iter().map(|q| Move { x: q[0], y: q[1], z, kind: Kind::Feed }));
                    Segment { approach_z: z_prev + CLEARANCE, moves, link: false }
                };
                let last = seg.moves[seg.moves.len() - 1];
                pos = Some([last.x, last.y]);
                out.push(seg);
            }
            z_prev = z;
        }
    }
    Ok((out, places.len()))
}

/// Plunge at a point in pecks, clearing chips between them.
pub fn drill(at: [f64; 2], depth: f64, peck: f64) -> Segment {
    let mut moves = Vec::new();
    let mut z: f64 = 0.0;
    while z > -depth + 1e-9 {
        let next = (z - peck).max(-depth);
        if !moves.is_empty() {
            moves.push(Move { x: at[0], y: at[1], z: z + 0.5, kind: Kind::Rapid });
        }
        moves.push(Move { x: at[0], y: at[1], z: next, kind: Kind::Plunge });
        moves.push(Move { x: at[0], y: at[1], z: CLEARANCE, kind: Kind::Rapid });
        z = next;
    }
    Segment { approach_z: CLEARANCE, moves, link: false }
}

/// Flatten a rectangle (min x, min y, max x, max y) by `depth`: back-and-forth
/// lines `stepover` of the tool's diameter apart, in passes of at most
/// `stepdown`, and with `outline` one lap round the edge after each pass.
///
/// The tool's centre runs from edge to edge of the rectangle and no further, so
/// the cut reaches a tool radius past it on every side and the whole rectangle
/// is cut: the ends of the lines are closer together than the tool is wide.
/// What is left outside the rectangle has a scalloped edge unless the lap round
/// it is cut. Each pass starts with a plunge at the lower left corner, where a
/// quarter of the tool is over the rectangle.
pub fn facing(rect: [f64; 4], tool_d: f64, stepover: f64, depth: f64, stepdown: f64, along_y: bool, outline: bool) -> Result<Vec<Segment>, String> {
    if !(0.1..=0.9).contains(&stepover) {
        return Err("the facing stepover must be between 0.1 and 0.9 of the tool diameter".into());
    }
    let [x0, y0, x1, y1] = rect;
    if !(x1 - x0 > 1e-6 && y1 - y0 > 1e-6) {
        return Err("there is no area to face".into());
    }
    // (u, v): u along the lines, v across them
    let (u0, u1, v0, v1) = if along_y { (y0, y1, x0, x1) } else { (x0, x1, y0, y1) };
    let at = |u: f64, v: f64| if along_y { [v, u] } else { [u, v] };
    let n = ((v1 - v0) / (stepover * tool_d) - 1e-9).ceil().max(1.0) as usize + 1;
    let mut out = Vec::new();
    let mut z_prev = 0.0;
    for z in levels(depth, stepdown) {
        let start = at(u0, v0);
        let mut moves = vec![Move { x: start[0], y: start[1], z, kind: Kind::Plunge }];
        let mut feed = |p: [f64; 2]| moves.push(Move { x: p[0], y: p[1], z, kind: Kind::Feed });
        let mut far = false; // which end of its line the tool is at
        for i in 0..n {
            let v = v0 + (v1 - v0) * i as f64 / (n - 1) as f64;
            if i > 0 {
                feed(at(if far { u1 } else { u0 }, v));
            }
            far = !far;
            feed(at(if far { u1 } else { u0 }, v));
        }
        if outline {
            // from the corner the last line ended on, once round
            let corners = [at(u0, v1), at(u0, v0), at(u1, v0), at(u1, v1)];
            let from = if far { 3 } else { 0 };
            for k in 1..=4 {
                feed(corners[(from + k) % 4]);
            }
        }
        out.push(Segment { approach_z: z_prev + CLEARANCE, moves, link: false });
        z_prev = z;
    }
    Ok(out)
}

/// Cut along an open path at `depth`, in passes: there and back again, a pass
/// deeper each way, without lifting. Starts with a straight plunge at the
/// path's first point.
pub fn open_line(pl: &Polyline<f64>, depth: f64, stepdown: f64) -> Result<Segment, String> {
    let flat = pl.arcs_to_approx_lines(TOL).unwrap_or_else(|| pl.clone());
    let mut pts: Vec<[f64; 2]> = Vec::new();
    for v in flat.iter_vertexes() {
        let v: PlineVertex<f64> = v;
        if pts.last().map_or(true, |l| dist(*l, [v.x, v.y]) > 1e-9) {
            pts.push([v.x, v.y]);
        }
    }
    if pts.len() < 2 {
        return Err("a line to cut along has no length".into());
    }
    let mut moves = Vec::new();
    for z in levels(depth, stepdown) {
        moves.push(Move { x: pts[0][0], y: pts[0][1], z, kind: Kind::Plunge });
        moves.extend(pts[1..].iter().map(|p| Move { x: p[0], y: p[1], z, kind: Kind::Feed }));
        pts.reverse();
    }
    Ok(Segment { approach_z: CLEARANCE, moves, link: false })
}
