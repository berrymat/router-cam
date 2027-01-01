//! A flat panel from a 3D body: what SolidCraft's `model.faces` and `model.edges`
//! return for a body, laid flat as 2D geometry to cut from a sheet.
//!
//! A panel has two parallel flat faces a sheet's thickness apart, and every
//! other face is square to them: flat walls, round walls (holes, rounded
//! corners) and the flat floors of recesses. Its outline and the cuts through
//! it are the loops of its lower face; a recess is a floor between the two
//! faces, open to the upper one or, cut from the other side of the sheet, to
//! the lower one. The body's edges are exact, so a straight edge stays a line
//! and a round one an arc of a circle. Millimetres.

use std::f64::consts::PI;

use serde_json::{json, Value};

type P3 = [f64; 3];
type P2 = [f64; 2];

const FLAT: f64 = 1e-5; // how far a point may be off a plane and count as on it
const JOIN: f64 = 1e-4; // how close edge ends must be to count as joined
const SQUARE: f64 = 1e-6; // how far a unit normal's dot product may be off 1
const WALL: f64 = 1e-4; // how far a wall's normal may lean out of square: 0.002 mm over 18 mm of sheet

#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    Line { a: P2, b: P2 },
    /// Counter-clockwise from a to b about c.
    Arc { a: P2, b: P2, c: P2 },
    Circle { c: P2, r: f64 },
}

/// A closed loop: its curves in order round it, each joined to the next.
#[derive(Debug, Clone)]
pub struct Loop {
    pub curves: Vec<Curve>,
    /// Points along the loop, close enough to measure and to test what lies inside.
    points: Vec<P2>,
}

#[derive(Debug, Clone)]
pub struct Recess {
    /// From the face the recess opens to down to its floor.
    pub depth: f64,
    /// It opens to the panel's lower face: it is cut from the bottom, the sheet turned over.
    pub under: bool,
    pub outer: Loop,
    /// Loops inside the floor: wood left standing, or a deeper cut of its own.
    pub islands: Vec<Loop>,
    /// The recess runs out at the panel's edge (a rebate, a housing across the panel).
    pub open: bool,
}

#[derive(Debug, Clone)]
pub struct Panel {
    pub body: String,
    /// As modelled: the distance between the two faces.
    pub thickness: f64,
    /// Length in X and Y once laid flat, its lower left corner at 0, 0.
    pub size: P2,
    pub outline: Loop,
    /// Cuts through the panel: holes and slots.
    pub cuts: Vec<Loop>,
    pub recesses: Vec<Recess>,
}

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn unit(a: P3) -> Option<P3> {
    let l = dot(a, a).sqrt();
    (l > 1e-12).then(|| [a[0] / l, a[1] / l, a[2] / l])
}
fn p3(v: &Value) -> Option<P3> {
    Some([v.get(0)?.as_f64()?, v.get(1)?.as_f64()?, v.get(2)?.as_f64()?])
}
fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The same direction with its first component that is not 0 made positive.
fn upright(n: P3) -> P3 {
    // Z first: a panel lying flat is seen from above
    for i in [2, 1, 0] {
        if n[i].abs() > 1e-9 {
            return if n[i] < 0.0 { [-n[0], -n[1], -n[2]] } else { n };
        }
    }
    n
}

struct Edge {
    start: P3,
    mid: P3,
    end: P3,
    length: f64,
}

impl Loop {
    /// A loop from its curves in order, each with the end it is entered at.
    fn new(entered: Vec<(Curve, P2)>) -> Loop {
        let mut points = Vec::new();
        for (c, from) in &entered {
            match c {
                Curve::Line { .. } => points.push(*from),
                Curve::Circle { .. } => points.extend(round_points(c)),
                Curve::Arc { a, b, .. } => {
                    let mut along = round_points(c);
                    if a != from {
                        // run from b to a: clockwise
                        along.push(*b);
                        along.reverse();
                        along.pop();
                    }
                    points.extend(along);
                }
            }
        }
        Loop { curves: entered.into_iter().map(|e| e.0).collect(), points }
    }

    /// The area inside, never negative.
    pub fn area(&self) -> f64 {
        let p = &self.points;
        (0..p.len()).map(|i| p[i][0] * p[(i + 1) % p.len()][1] - p[(i + 1) % p.len()][0] * p[i][1]).sum::<f64>().abs() / 2.0
    }

    /// Min x, min y, max x, max y.
    pub fn extents(&self) -> [f64; 4] {
        self.points.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
    }

    fn contains(&self, q: P2) -> bool {
        let p = &self.points;
        let mut inside = false;
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                inside = !inside;
            }
        }
        inside
    }

    /// Is `other` inside this loop? Loops of one body do not cross, so one point tells.
    fn holds(&self, other: &Loop) -> bool {
        self.area() > other.area() && self.contains(other.points[0])
    }

    /// The same loop as `other`, give or take how near ends must be to join: as big, and in the same place.
    fn same(&self, other: &Loop) -> bool {
        let (a, b) = (self.extents(), other.extents());
        (self.area() - other.area()).abs() <= 1e-3 * self.area().max(1.0) && (0..4).all(|i| (a[i] - b[i]).abs() < 1e-3)
    }

    /// How near `q` is to the loop's own line.
    fn distance(&self, q: P2) -> f64 {
        let p = &self.points;
        (0..p.len())
            .map(|i| {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let t = if dx == 0.0 && dy == 0.0 { 0.0 } else { (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0) };
                dist(q, [a[0] + t * dx, a[1] + t * dy])
            })
            .fold(f64::MAX, f64::min)
    }

    /// The diameter when the loop is one circle.
    pub fn circle(&self) -> Option<f64> {
        match self.curves.as_slice() {
            [Curve::Circle { r, .. }] => Some(2.0 * r),
            _ => None,
        }
    }

    fn moved(&self, by: P2) -> Loop {
        let m = |p: &P2| [p[0] + by[0], p[1] + by[1]];
        Loop {
            curves: self
                .curves
                .iter()
                .map(|c| match c {
                    Curve::Line { a, b } => Curve::Line { a: m(a), b: m(b) },
                    Curve::Arc { a, b, c } => Curve::Arc { a: m(a), b: m(b), c: m(c) },
                    Curve::Circle { c, r } => Curve::Circle { c: m(c), r: *r },
                })
                .collect(),
            points: self.points.iter().map(m).collect(),
        }
    }
}

/// Points along an arc from its start (its end left out), or right round a circle:
/// one every 5 degrees.
fn round_points(c: &Curve) -> Vec<P2> {
    let (centre, r, from, sweep) = match c {
        Curve::Arc { a, b, c } => {
            let (a0, a1) = ((a[1] - c[1]).atan2(a[0] - c[0]), (b[1] - c[1]).atan2(b[0] - c[0]));
            (*c, dist(*a, *c), a0, (a1 - a0).rem_euclid(2.0 * PI))
        }
        Curve::Circle { c, r } => (*c, *r, 0.0, 2.0 * PI),
        Curve::Line { a, .. } => return vec![*a],
    };
    let n = ((sweep / (PI / 36.0)).ceil() as usize).max(2);
    (0..n).map(|i| [centre[0] + r * (from + sweep * i as f64 / n as f64).cos(), centre[1] + r * (from + sweep * i as f64 / n as f64).sin()]).collect()
}

/// An edge of the body as a 2D curve, with the two ends it joins others at
/// (None for a circle, which is a loop by itself).
fn curve_of(e: &Edge, to2: &dyn Fn(P3) -> P2) -> Result<(Curve, Option<(P2, P2)>), String> {
    let (s, m, t) = (to2(e.start), to2(e.mid), to2(e.end));
    let chord = dist(s, t);
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-3 * b.abs().max(1.0);
    if chord < JOIN {
        // a closed edge: a circle, its middle point across from its start
        let (c, r) = ([(s[0] + m[0]) / 2.0, (s[1] + m[1]) / 2.0], dist(s, m) / 2.0);
        if r < JOIN || !near(2.0 * PI * r, e.length) {
            return Err("a closed edge that is not a circle".into());
        }
        return Ok((Curve::Circle { c, r }, None));
    }
    if (e.length - chord).abs() <= 1e-6 * e.length.max(1.0) {
        return Ok((Curve::Line { a: s, b: t }, Some((s, t))));
    }
    // the circle through the start, the middle and the end
    let d = 2.0 * (s[0] * (m[1] - t[1]) + m[0] * (t[1] - s[1]) + t[0] * (s[1] - m[1]));
    if d.abs() < 1e-12 {
        return Err("a curved edge that is not an arc of a circle".into());
    }
    let sq = |p: P2| p[0] * p[0] + p[1] * p[1];
    let c = [
        (sq(s) * (m[1] - t[1]) + sq(m) * (t[1] - s[1]) + sq(t) * (s[1] - m[1])) / d,
        (sq(s) * (t[0] - m[0]) + sq(m) * (s[0] - t[0]) + sq(t) * (m[0] - s[0])) / d,
    ];
    let ccw = (m[0] - s[0]) * (t[1] - m[1]) - (m[1] - s[1]) * (t[0] - m[0]) > 0.0;
    let (a, b) = if ccw { (s, t) } else { (t, s) };
    let sweep = ((b[1] - c[1]).atan2(b[0] - c[0]) - (a[1] - c[1]).atan2(a[0] - c[0])).rem_euclid(2.0 * PI);
    if !near(dist(s, c) * sweep, e.length) {
        return Err("a curved edge that is not an arc of a circle".into());
    }
    Ok((Curve::Arc { a, b, c }, Some((s, t))))
}

/// The closed loops the edges lying in one plane make.
fn loops_of(edges: &[&Edge], to2: &dyn Fn(P3) -> P2) -> Result<Vec<Loop>, String> {
    let mut out = Vec::new();
    let mut open: Vec<(Curve, P2, P2)> = Vec::new();
    // ends that meet are made the same point exactly
    let mut corners: Vec<P2> = Vec::new();
    let mut corner = |p: P2| match corners.iter().find(|c| dist(**c, p) < JOIN) {
        Some(c) => *c,
        None => {
            corners.push(p);
            p
        }
    };
    for e in edges {
        match curve_of(e, to2)? {
            (c, None) => out.push(Loop::new(vec![(c, [0.0, 0.0])])),
            (c, Some((s, t))) => {
                let (s2, t2) = (corner(s), corner(t));
                let moved = |p: P2| if p == s { s2 } else { t2 };
                let c = match c {
                    Curve::Line { .. } => Curve::Line { a: s2, b: t2 },
                    Curve::Arc { a, b, c } => Curve::Arc { a: moved(a), b: moved(b), c },
                    circle => circle,
                };
                open.push((c, s2, t2));
            }
        }
    }
    while !open.is_empty() {
        let (first, start, mut at) = open.remove(0);
        let mut curves = vec![(first, start)];
        while at != start {
            let i = open.iter().position(|c| c.1 == at || c.2 == at).ok_or("an outline that does not close")?;
            let (c, s, t) = open.remove(i);
            curves.push((c, at));
            at = if s == at { t } else { s };
        }
        // a line runs the way the loop does
        for (c, from) in curves.iter_mut() {
            if let Curve::Line { a, b } = c {
                if a != from {
                    std::mem::swap(a, b);
                }
            }
        }
        out.push(Loop::new(curves));
    }
    Ok(out)
}

/// A body as a flat panel, or why it is not one. `faces` and `edges` are what
/// `model.faces` and `model.edges` return for it.
pub fn flatten(body: &str, faces: &Value, edges: &Value) -> Result<Panel, String> {
    let faces = faces["faces"].as_array().filter(|f| !f.is_empty()).ok_or("it has no faces")?;
    let edges_json = edges["edges"].as_array().ok_or("it has no edges")?;
    let edges: Vec<Edge> = edges_json
        .iter()
        .map(|e| Some(Edge { start: p3(&e["start"])?, mid: p3(&e["mid"])?, end: p3(&e["end"])?, length: e["length"].as_f64()? }))
        .collect::<Option<_>>()
        .ok_or("an edge could not be read")?;
    // an edge is named after the two faces it lies between: "FaceA|FaceB"
    let edge_names: Vec<&str> = edges_json.iter().map(|e| e["name"].as_str().unwrap_or("")).collect();
    let flat = |f: &Value| f["surface_type"].as_str() == Some("plane");
    let normal = |f: &Value| p3(&f["plane_normal"]).and_then(unit);
    let name = |f: &Value| f["name"].as_str().unwrap_or("a face").to_string();

    // the sheet's faces are the largest flat ones
    let big = faces.iter().filter(|f| flat(f)).max_by(|a, b| a["area"].as_f64().unwrap_or(0.0).total_cmp(&b["area"].as_f64().unwrap_or(0.0))).ok_or("it has no flat face")?;
    let n0 = normal(big).ok_or("its largest face has no direction")?;
    let along = |p: P3| dot(p, n0);
    let points = || edges.iter().flat_map(|e| [e.start, e.mid, e.end]);
    let (low, high) = points().map(along).fold((f64::MAX, f64::MIN), |(lo, hi), d| (lo.min(d), hi.max(d)));
    let thickness = high - low;
    if !(thickness > 1e-6) {
        return Err("it has no thickness".into());
    }

    // every face is one of the two sheet faces, a recess's floor, or a wall square to them
    let (mut floors, mut caps): (Vec<(f64, bool)>, [bool; 2]) = (Vec::new(), [false, false]);
    for f in faces {
        match f["surface_type"].as_str() {
            Some("plane") => {
                let d = dot(normal(f).ok_or_else(|| format!("face {} has no direction", name(f)))?, n0);
                if d.abs() < WALL {
                    continue; // a wall
                }
                if d.abs() < 1.0 - SQUARE {
                    return Err(format!("face {} is not square to its large faces (a bevel or a sloping side cannot be cut from a flat sheet so far)", name(f)));
                }
                let at = along(p3(&f["point"]).ok_or_else(|| format!("face {} could not be read", name(f)))?);
                if (at - high).abs() < FLAT && d > 0.0 {
                    caps[1] = true;
                } else if (at - low).abs() < FLAT && d < 0.0 {
                    caps[0] = true;
                } else {
                    floors.push((at, d > 0.0));
                }
            }
            Some("cylinder") => {
                let axis = p3(&f["cylinder"]["axis"]).and_then(unit).ok_or_else(|| format!("face {} could not be read", name(f)))?;
                if dot(axis, n0).abs() < 1.0 - SQUARE {
                    return Err(format!("face {} is a round surface that is not square to its large faces (a rounded-over edge cannot be cut from a flat sheet so far)", name(f)));
                }
            }
            other => {
                // a rounded corner made with Fillet is a blend surface, not a cylinder: it is a
                // wall all the same when it runs straight through the sheet, which its edges
                // show: each is a straight line along the sheet's normal, or lies flat in a
                // plane of the sheet (its shape is read with the outline, below)
                let fname = name(f);
                let own: Vec<&Edge> = edges.iter().zip(&edge_names).filter(|(_, n)| n.strip_prefix(fname.as_str()).is_some_and(|r| r.starts_with('|')) || n.strip_suffix(fname.as_str()).is_some_and(|r| r.ends_with('|'))).map(|(e, _)| e).collect();
                let through = |e: &Edge| {
                    let run = sub(e.end, e.start);
                    let len = dot(run, run).sqrt();
                    (e.length - len).abs() <= 1e-6 * e.length.max(1.0) && len > 0.0 && (dot(run, n0).abs() / len) > 1.0 - SQUARE
                };
                let level = |e: &Edge| (along(e.start) - along(e.mid)).abs() < FLAT && (along(e.start) - along(e.end)).abs() < FLAT;
                if own.len() < 3 || !own.iter().all(|e| through(e) || level(e)) {
                    return Err(format!(
                        "face {} is a curved surface that does not run straight through the sheet (a chamfered, rounded-over or sculpted edge cannot be cut from a flat sheet so far)",
                        fname
                    ));
                }
                let _ = other;
            }
        }
    }
    if !caps[0] || !caps[1] {
        return Err("it does not have two flat faces opposite each other".into());
    }
    // The face more recesses open to is cut from above, the other's from below The outline is
    // read from the lower face, so a recess that runs out at the edge (a rebate) must open to
    // the upper one: with one in the lower face the panel is tried the other way up.
    let (ups, downs) = (floors.iter().filter(|f| f.1).count(), floors.iter().filter(|f| !f.1).count());
    let flip = |n: P3| [-n[0], -n[1], -n[2]];
    // (as many each way, or none: the face that is up as modelled)
    let first = if ups == downs {
        upright(n0)
    } else if ups > downs {
        n0
    } else {
        flip(n0)
    };
    const REBATE_BELOW: &str = "\u{0}rebate below";
    let lay = |n: P3| -> Result<Panel, String> {
        let height = |p: P3| dot(p, n);
        let (bottom, top) = if dot(n, n0) > 0.0 { (low, high) } else { (-high, -low) };
        let in_plane = |at: f64| -> Vec<&Edge> { edges.iter().filter(|e| [e.start, e.mid, e.end].iter().all(|p| (height(*p) - at).abs() < FLAT)).collect() };

        // X runs along the lower face's longest straight edge, so a rectangular panel lies square
        let lower = in_plane(bottom);
        let straight = lower.iter().filter(|e| (e.length - dot(sub(e.end, e.start), sub(e.end, e.start)).sqrt()).abs() <= 1e-6 * e.length.max(1.0));
        let u = straight
            .max_by(|a, b| a.length.total_cmp(&b.length))
            .and_then(|e| unit(sub(e.end, e.start)))
            .map(upright)
            .or_else(|| unit(cross(n, [1.0, 0.0, 0.0])).or_else(|| unit(cross(n, [0.0, 1.0, 0.0]))))
            .ok_or("its faces have no direction")?;
        let v = cross(n, u);
        let to2 = |p: P3| -> P2 { [dot(p, u), dot(p, v)] };

        let unreadable = |e: String| format!("it has {e}; only straight edges and arcs of circles can be cut so far");
        let mut loops = loops_of(&lower, &to2).map_err(unreadable)?;
        loops.sort_by(|a, b| b.area().total_cmp(&a.area()));
        if loops.is_empty() {
            return Err("its lower face has no outline".into());
        }
        let outline = loops.remove(0);
        if loops.iter().any(|l| !outline.holds(l)) {
            return Err("it is more than one piece".into());
        }
        let upper = loops_of(&in_plane(top), &to2).map_err(unreadable)?;
        let e = outline.extents();
        let size = [e[2] - e[0], e[3] - e[1]];
        if thickness > size[0].min(size[1]) + 1e-6 {
            return Err(format!("it is {:.1} mm between its largest flat faces and only {:.1} mm across: a bar, not a panel", thickness, size[0].min(size[1])));
        }
        let by = [-e[0], -e[1]];

        let mut recesses = Vec::new();
        // each floor's height, and whether it opens to the lower face (it faces down)
        let mut levels: Vec<(f64, bool)> = floors.iter().map(|f| if dot(n, n0) > 0.0 { (f.0, !f.1) } else { (-f.0, f.1) }).collect();
        levels.sort_by(|a, b| a.1.cmp(&b.1).then(if a.1 { a.0.total_cmp(&b.0) } else { b.0.total_cmp(&a.0) }));
        levels.dedup_by(|a, b| a.1 == b.1 && (a.0 - b.0).abs() < FLAT);
        for (level, under) in levels {
            let found = loops_of(&in_plane(level), &to2).map_err(unreadable)?;
            for outer in found.iter().filter(|l| !found.iter().any(|o| o.holds(l))) {
                let open = outer.points.iter().zip(outer.points.iter().cycle().skip(1)).any(|(a, b)| outline.distance([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]) < JOIN);
                recesses.push(Recess {
                    depth: ((if under { level - bottom } else { top - level }) * 1e6).round() / 1e6,
                    under,
                    outer: outer.moved(by),
                    islands: found.iter().filter(|l| outer.holds(l)).map(|l| l.moved(by)).collect(),
                    open,
                });
            }
        }
        if recesses.iter().any(|r| r.under && (r.open || !outline.moved(by).holds(&r.outer))) {
            return Err(REBATE_BELOW.into());
        }
        // A recess from below opens in the lower face: its mouth, and anything standing in it, is
        // no cut through the panel. A hole through its floor reaches the upper face instead.
        let mouths: Vec<&Recess> = recesses.iter().filter(|r| r.under).collect();
        let in_mouth = |l: &Loop| mouths.iter().any(|r| r.outer.same(&l.moved(by)) || r.outer.holds(&l.moved(by)));
        let mut cuts: Vec<Loop> = loops.iter().filter(|l| !in_mouth(l)).map(|l| l.moved(by)).collect();
        for r in &mouths {
            for island in &r.islands {
                if upper.iter().any(|u| u.moved(by).same(island)) && !cuts.iter().any(|c| c.same(island)) {
                    cuts.push(island.clone());
                }
            }
        }
        Ok(Panel {
            body: body.to_string(),
            thickness: (thickness * 1e6).round() / 1e6,
            size,
            outline: outline.moved(by),
            cuts,
            recesses,
        })
    };
    match lay(first) {
        Err(e) if e == REBATE_BELOW => match lay(flip(first)) {
            Err(e) if e == REBATE_BELOW => Err("it has recesses that run out at its edge (rebates) in both of its faces; the outline is read from one face, so only one face's recesses can reach the edge so far".into()),
            other => other,
        },
        other => other,
    }
}

/// Builds what `sketch.inspect` returns for a drawing of loops: its curves, and
/// the closed shapes they make with the holes in each.
struct Drawing {
    curves: Vec<Value>,
    profiles: Vec<Value>,
}

impl Drawing {
    fn add(&mut self, l: &Loop, at: P2) -> Vec<String> {
        let p = |q: &P2| json!([q[0] + at[0], q[1] + at[1]]);
        l.curves
            .iter()
            .map(|c| {
                let id = format!("c{}", self.curves.len() + 1);
                self.curves.push(match c {
                    Curve::Line { a, b } => json!({"id": id, "type": "line", "start_at": p(a), "end_at": p(b)}),
                    Curve::Arc { a, b, c } => json!({"id": id, "type": "arc", "start_at": p(a), "end_at": p(b), "center_at": p(c)}),
                    Curve::Circle { c, r } => json!({"id": id, "type": "circle", "center_at": p(c), "radius": r}),
                });
                id
            })
            .collect()
    }
}

impl Loop {
    /// The loop a quarter turn anticlockwise, in a panel `height` high in Y before the turn:
    /// what was at the panel's lower right corner comes to its lower left.
    fn turned(&self, height: f64) -> Loop {
        let t = |q: &P2| [height - q[1], q[0]];
        Loop {
            curves: self
                .curves
                .iter()
                .map(|c| match c {
                    Curve::Line { a, b } => Curve::Line { a: t(a), b: t(b) },
                    Curve::Arc { a, b, c } => Curve::Arc { a: t(a), b: t(b), c: t(c) },
                    Curve::Circle { c, r } => Curve::Circle { c: t(c), r: *r },
                })
                .collect(),
            points: self.points.iter().map(t).collect(),
        }
    }
}

impl Panel {
    /// The panel a quarter turn anticlockwise on the sheet, its lower left corner at 0, 0 again.
    pub fn turned(&self) -> Panel {
        let h = self.size[1];
        Panel {
            body: self.body.clone(),
            thickness: self.thickness,
            size: [self.size[1], self.size[0]],
            outline: self.outline.turned(h),
            cuts: self.cuts.iter().map(|c| c.turned(h)).collect(),
            recesses: self.recesses.iter().map(|r| Recess { depth: r.depth, under: r.under, outer: r.outer.turned(h), islands: r.islands.iter().map(|i| i.turned(h)).collect(), open: r.open }).collect(),
        }
    }

    /// The panel's outline with `holes` in it, its lower left corner at `at`, as a sketch:
    /// the cuts through it, or the recesses of one depth (a recess's islands stay standing).
    fn drawing(&self, holes: &[(&Loop, &[Loop])], at: P2) -> Value {
        let mut d = Drawing { curves: Vec::new(), profiles: Vec::new() };
        let outline = d.add(&self.outline, at);
        let mut inner = Vec::new();
        for (hole, islands) in holes {
            let ids = d.add(hole, at);
            let islands: Vec<Vec<String>> = islands.iter().map(|i| d.add(i, at)).collect();
            if !islands.is_empty() {
                d.profiles.push(json!({"curves": ids, "holes": islands}));
            }
            inner.push(ids);
        }
        d.profiles.insert(0, json!({"curves": outline, "holes": inner}));
        json!({"curves": d.curves, "profiles": d.profiles, "part": {"body": self.body, "thickness": self.thickness}})
    }

    /// The outline and the cuts through the panel.
    pub fn sketch(&self, at: P2) -> Value {
        let holes: Vec<(&Loop, &[Loop])> = self.cuts.iter().map(|c| (c, &[][..])).collect();
        self.drawing(&holes, at)
    }

    /// The outline and the recesses `depth` deep that open to the upper face, or with `under`
    /// the lower; None when the panel has none that deep. Drawn as seen from above either way.
    pub fn recess_sketch(&self, depth: f64, under: bool, at: P2) -> Option<Value> {
        let holes: Vec<(&Loop, &[Loop])> = self.recesses.iter().filter(|r| r.under == under && (r.depth - depth).abs() < 1e-3).map(|r| (&r.outer, r.islands.as_slice())).collect();
        (!holes.is_empty()).then(|| self.drawing(&holes, at))
    }

    /// The depths of the panel's recesses, each once with the face they open to (true: the
    /// lower): the upper face's first, each face's shallowest first.
    pub fn depths(&self) -> Vec<(f64, bool)> {
        let mut d: Vec<(f64, bool)> = self.recesses.iter().map(|r| (r.depth, r.under)).collect();
        d.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.total_cmp(&b.0)));
        d.dedup_by(|a, b| a.1 == b.1 && (a.0 - b.0).abs() < 1e-3);
        d
    }

    /// Whether any of its recesses is cut from below.
    pub fn two_sided(&self) -> bool {
        self.recesses.iter().any(|r| r.under)
    }
}
