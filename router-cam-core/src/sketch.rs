//! Read what SolidCraft's `sketch.inspect` returns into parts: an outline
//! with its holes, each hole with any islands inside it. Millimetres.

use std::collections::HashMap;
use std::f64::consts::PI;

use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline};
use serde_json::{json, Value};

const JOIN: f64 = 1e-6; // how close curve ends must be to count as joined

pub struct Hole {
    pub pline: Polyline<f64>,
    /// Centre and diameter when the hole is a single circle.
    pub circle: Option<([f64; 2], f64)>,
    pub islands: Vec<Polyline<f64>>,
    pub label: String,
    /// How far outside the drawn line a pocket or an inside profile cuts this hole's wall:
    /// the fit clearance of a slot in a panel laid flat from a body; 0 for a drawn sketch.
    pub grow: f64,
}

pub struct Part {
    pub outer: Polyline<f64>,
    pub holes: Vec<Hole>,
}

enum Curve {
    Line { a: [f64; 2], b: [f64; 2] },
    /// Counter-clockwise from a to b about c.
    Arc { a: [f64; 2], b: [f64; 2], c: [f64; 2] },
    Circle { c: [f64; 2], r: f64 },
    /// A conic from a to b pulled towards `apex` (text outlines): rho 0.5 is a parabola.
    Conic { a: [f64; 2], b: [f64; 2], apex: [f64; 2], rho: f64 },
    /// A Bezier curve by its control points, first to last (drawings brought in from SVG or DXF).
    Bezier { pts: Vec<[f64; 2]> },
}

/// Points along a Bezier curve after its start, ending at its end.
fn bezier_points(pts: &[[f64; 2]]) -> Vec<[f64; 2]> {
    // the control polygon's second differences bound how far a chord strays
    let bend = pts.windows(3).map(|w| (w[0][0] - 2.0 * w[1][0] + w[2][0]).hypot(w[0][1] - 2.0 * w[1][1] + w[2][1])).fold(0.0, f64::max);
    let d = (pts.len() - 1) as f64;
    let n = (((d * (d - 1.0) * bend / (8.0 * FLATTEN)).sqrt().ceil()) as usize).clamp(1, 200);
    (1..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let mut q = pts.to_vec();
            while q.len() > 1 {
                q = q.windows(2).map(|w| [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])]).collect();
            }
            if i == n { pts[pts.len() - 1] } else { q[0] }
        })
        .collect()
}

const FLATTEN: f64 = 0.005; // mm a flattened conic may stray from the curve

/// Points along a conic after its start, ending at its end.
fn conic_points(a: [f64; 2], apex: [f64; 2], b: [f64; 2], rho: f64) -> Vec<[f64; 2]> {
    let w = (rho / (1.0 - rho)).clamp(0.01, 100.0);
    let bend = (a[0] - 2.0 * apex[0] + b[0]).hypot(a[1] - 2.0 * apex[1] + b[1]);
    let n = (((bend * w.max(1.0) / (4.0 * FLATTEN)).sqrt().ceil()) as usize).clamp(1, 200);
    (1..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let (k0, k1, k2) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t) * w, t * t);
            let d = k0 + k1 + k2;
            [(k0 * a[0] + k1 * apex[0] + k2 * b[0]) / d, (k0 * a[1] + k1 * apex[1] + k2 * b[1]) / d]
        })
        .collect()
}

fn pt(v: &Value) -> Option<[f64; 2]> {
    Some([v.get(0)?.as_f64()?, v.get(1)?.as_f64()?])
}

pub fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn parse_curves(sketch: &Value) -> Result<HashMap<String, Curve>, String> {
    let mut out = HashMap::new();
    for c in sketch["curves"].as_array().ok_or("the sketch has no curves")? {
        let id = c["id"].as_str().ok_or("a curve has no id")?.to_string();
        if c["construction"].as_bool() == Some(true) {
            continue;
        }
        let curve = match c["type"].as_str() {
            Some("line") => Curve::Line {
                a: pt(&c["start_at"]).ok_or("bad line")?,
                b: pt(&c["end_at"]).ok_or("bad line")?,
            },
            Some("arc") => Curve::Arc {
                a: pt(&c["start_at"]).ok_or("bad arc")?,
                b: pt(&c["end_at"]).ok_or("bad arc")?,
                c: pt(&c["center_at"]).ok_or("bad arc")?,
            },
            Some("circle") => Curve::Circle {
                c: pt(&c["center_at"]).ok_or("bad circle")?,
                r: c["radius"].as_f64().ok_or("bad circle")?,
            },
            Some("conic") => Curve::Conic {
                a: pt(&c["start_at"]).ok_or("bad conic")?,
                b: pt(&c["end_at"]).ok_or("bad conic")?,
                apex: pt(&c["apex_at"]).ok_or("bad conic")?,
                rho: c["rho"].as_f64().filter(|r| *r > 0.0 && *r < 1.0).ok_or("bad conic")?,
            },
            Some("spline") => {
                let pts: Vec<[f64; 2]> = c["points_at"].as_array().map(|a| a.iter().filter_map(pt).collect()).unwrap_or_default();
                let bezier = c["control"].as_bool() == Some(true)
                    && c["periodic"].as_bool() != Some(true)
                    // fewer points than the degree asks for is a curve of lower degree (two control points drawn as one)
                    && c["degree"].as_u64().map_or(false, |d| (1..=7).contains(&d) && pts.len() >= 2 && pts.len() as u64 <= d + 1);
                if !bezier {
                    return Err(format!("curve {id} is a spline that is not a single Bezier curve; it cannot be cut so far"));
                }
                Curve::Bezier { pts }
            }
            Some(other) => return Err(format!("curve {id} is a {other}; only lines, arcs, circles and text outlines can be cut so far")),
            None => return Err(format!("curve {id} has no type")),
        };
        out.insert(id, curve);
    }
    Ok(out)
}

fn ends(c: &Curve) -> Option<([f64; 2], [f64; 2])> {
    match c {
        Curve::Line { a, b } | Curve::Arc { a, b, .. } | Curve::Conic { a, b, .. } => Some((*a, *b)),
        Curve::Bezier { pts } => Some((pts[0], pts[pts.len() - 1])),
        Curve::Circle { .. } => None,
    }
}

/// A closed loop of curve ids as a counter-clockwise polyline with arcs.
fn loop_polyline(ids: &[String], curves: &HashMap<String, Curve>) -> Result<Polyline<f64>, String> {
    let get = |id: &String| curves.get(id).ok_or_else(|| format!("unknown curve {id}"));
    let mut pl = Polyline::new_closed();
    if ids.len() == 1 {
        return match get(&ids[0])? {
            Curve::Circle { c, r } => {
                pl.add(c[0] - r, c[1], 1.0);
                pl.add(c[0] + r, c[1], 1.0);
                Ok(pl)
            }
            _ => Err(format!("curve {} alone is not a closed shape", ids[0])),
        };
    }
    let circle = "a circle cannot be part of a longer loop";
    // Which way does the first curve run? Its far end must touch the second curve.
    let (a0, b0) = ends(get(&ids[0])?).ok_or(circle)?;
    let (a1, b1) = ends(get(&ids[1])?).ok_or(circle)?;
    let mut at = if dist(b0, a1) < JOIN || dist(b0, b1) < JOIN { a0 } else { b0 };
    for id in ids {
        let curve = get(id)?;
        let (a, b) = ends(curve).ok_or(circle)?;
        let forward = if dist(a, at) < JOIN {
            true
        } else if dist(b, at) < JOIN {
            false
        } else {
            return Err(format!("the shape is not closed at curve {id}"));
        };
        let bulge = match curve {
            Curve::Arc { a, b, c } => {
                let sweep = ((b[1] - c[1]).atan2(b[0] - c[0]) - (a[1] - c[1]).atan2(a[0] - c[0])).rem_euclid(2.0 * PI);
                let k = (sweep / 4.0).tan();
                if forward { k } else { -k }
            }
            _ => 0.0,
        };
        pl.add(at[0], at[1], bulge);
        if let Curve::Conic { a, b, apex, rho } = curve {
            let mut pts = if forward { conic_points(*a, *apex, *b, *rho) } else { conic_points(*b, *apex, *a, *rho) };
            pts.pop(); // the far end is the next curve's start
            for q in pts {
                pl.add(q[0], q[1], 0.0);
            }
        }
        if let Curve::Bezier { pts } = curve {
            let mut ctl = pts.clone();
            if !forward {
                ctl.reverse();
            }
            let mut along = bezier_points(&ctl);
            along.pop();
            for q in along {
                pl.add(q[0], q[1], 0.0);
            }
        }
        at = if forward { b } else { a };
    }
    if pl.area() < 0.0 {
        pl.invert_direction_mut();
    }
    Ok(pl)
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn key(v: &[String]) -> String {
    let mut v = v.to_vec();
    v.sort();
    v.join(",")
}

pub fn parts(sketch: &Value) -> Result<Vec<Part>, String> {
    let curves = parse_curves(sketch)?;
    let profiles = sketch["profiles"].as_array().ok_or("the sketch has no closed shapes")?;
    // The holes listed under each profile, by the profile's own curves.
    let mut holes_of: HashMap<String, Vec<Vec<String>>> = HashMap::new();
    let mut is_hole: Vec<String> = Vec::new();
    for p in profiles {
        let hs: Vec<Vec<String>> = p["holes"].as_array().map(|a| a.iter().map(ids).collect()).unwrap_or_default();
        is_hole.extend(hs.iter().map(|h| key(h)));
        holes_of.insert(key(&ids(&p["curves"])), hs);
    }
    let mut out = Vec::new();
    for p in profiles {
        let outer = ids(&p["curves"]);
        // A profile whose curves are another profile's hole is the inside of that hole, not a part.
        if is_hole.contains(&key(&outer)) {
            continue;
        }
        let mut holes = Vec::new();
        for h in holes_of.get(&key(&outer)).cloned().unwrap_or_default() {
            let circle = circle_of(&h, &curves);
            let mut islands = Vec::new();
            for island in holes_of.get(&key(&h)).cloned().unwrap_or_default() {
                islands.push(loop_polyline(&island, &curves)?);
            }
            holes.push(Hole { pline: loop_polyline(&h, &curves)?, circle, islands, label: h.join(" "), grow: 0.0 });
        }
        out.push(Part { outer: loop_polyline(&outer, &curves)?, holes });
    }
    if out.is_empty() {
        return Err("the sketch has no closed outline".into());
    }
    Ok(out)
}

/// The curves that are in no closed shape, joined end to end into open paths
/// (lines to engrave along). Each path runs the way its first curve was drawn.
pub fn open_paths(sketch: &Value) -> Result<Vec<Polyline<f64>>, String> {
    let curves = parse_curves(sketch)?;
    let mut closed: Vec<String> = Vec::new();
    for p in sketch["profiles"].as_array().map(Vec::as_slice).unwrap_or_default() {
        closed.extend(ids(&p["curves"]));
        for h in p["holes"].as_array().map(Vec::as_slice).unwrap_or_default() {
            closed.extend(ids(h));
        }
    }
    Ok(chains(sketch, &curves, &|id| !closed.contains(id)))
}

/// The wanted curves joined end to end into paths, where they meet.
fn chains(sketch: &Value, curves: &HashMap<String, Curve>, wanted: &dyn Fn(&String) -> bool) -> Vec<Polyline<f64>> {
    // in the order the sketch lists them, so the result does not depend on the map's order
    let mut loose: Vec<(&String, [f64; 2], [f64; 2])> = Vec::new();
    for c in sketch["curves"].as_array().map(Vec::as_slice).unwrap_or_default() {
        if let Some((id, curve)) = c["id"].as_str().and_then(|id| curves.get_key_value(id)) {
            if let (true, Some((a, b))) = (wanted(id), ends(curve)) {
                loose.push((id, a, b));
            }
        }
    }
    let mut out = Vec::new();
    while !loose.is_empty() {
        // a chain of (curve, forward?), grown at both ends while a loose curve touches it
        let (id, a, b) = loose.remove(0);
        let mut chain = vec![(id, true)];
        let (mut head, mut tail) = (a, b);
        loop {
            if let Some(i) = loose.iter().position(|c| dist(c.1, tail) < JOIN || dist(c.2, tail) < JOIN) {
                let (id, a, b) = loose.remove(i);
                let forward = dist(a, tail) < JOIN;
                chain.push((id, forward));
                tail = if forward { b } else { a };
            } else if let Some(i) = loose.iter().position(|c| dist(c.1, head) < JOIN || dist(c.2, head) < JOIN) {
                let (id, a, b) = loose.remove(i);
                let forward = dist(b, head) < JOIN;
                chain.insert(0, (id, forward));
                head = if forward { a } else { b };
            } else {
                break;
            }
        }
        let mut pl = Polyline::new();
        for (id, forward) in &chain {
            let curve = &curves[*id];
            let (a, b) = ends(curve).expect("loose curves have ends");
            let (from, _to) = if *forward { (a, b) } else { (b, a) };
            let bulge = match curve {
                Curve::Arc { a, b, c } => {
                    let sweep = ((b[1] - c[1]).atan2(b[0] - c[0]) - (a[1] - c[1]).atan2(a[0] - c[0])).rem_euclid(2.0 * PI);
                    let k = (sweep / 4.0).tan();
                    if *forward { k } else { -k }
                }
                _ => 0.0,
            };
            pl.add(from[0], from[1], bulge);
            let mut between = match curve {
                Curve::Conic { a, b, apex, rho } => if *forward { conic_points(*a, *apex, *b, *rho) } else { conic_points(*b, *apex, *a, *rho) },
                Curve::Bezier { pts } => {
                    let mut ctl = pts.clone();
                    if !*forward {
                        ctl.reverse();
                    }
                    bezier_points(&ctl)
                }
                _ => Vec::new(),
            };
            between.pop(); // the far end is the next curve's start, or the path's end
            for q in between {
                pl.add(q[0], q[1], 0.0);
            }
        }
        pl.add(tail[0], tail[1], 0.0);
        out.push(pl);
    }
    out
}

/// What an operation keeps of a shape clicked in the model, so that it can find it again after
/// the sketch has changed: the curves round it, and where and how big it was. `index` is the
/// shape's place in the sketch's list, which any change to the sketch can alter.
pub fn pick(sketch: &Value, index: usize) -> Result<Value, String> {
    let p = sketch["profiles"].get(index).ok_or("the shape picked is no longer in the sketch; pick it again")?;
    Ok(json!({"curves": ids(&p["curves"]), "at": p["centroid_sketch"], "area": p["area_mm2"]}))
}

/// Where in the sketch's list a picked shape is now: the shape with the same curves round it,
/// else the one of the same size in the same place (lettering written afresh gets new curves),
/// else the one that still has at least half of its curves.
pub fn find_pick(sketch: &Value, pick: &Value) -> Option<usize> {
    let profiles = sketch["profiles"].as_array()?;
    let want = ids(&pick["curves"]);
    if let Some(i) = profiles.iter().position(|p| key(&ids(&p["curves"])) == key(&want)) {
        return Some(i);
    }
    if let (Some(at), Some(area)) = (pt(&pick["at"]), pick["area"].as_f64()) {
        let same = |p: &Value| {
            pt(&p["centroid_sketch"]).map_or(false, |c| dist(c, at) < 0.05) && p["area_mm2"].as_f64().map_or(false, |a| (a - area).abs() <= 0.01 * area)
        };
        if let Some(i) = profiles.iter().position(same) {
            return Some(i);
        }
    }
    let shared = |p: &Value| ids(&p["curves"]).iter().filter(|c| want.contains(c)).count();
    let (i, n) = profiles.iter().map(shared).enumerate().max_by_key(|(i, n)| (*n, usize::MAX - i))?;
    (n > 0 && 2 * n >= want.len()).then_some(i)
}

/// The same for a single line or arc clicked: its name in the sketch, and where its ends are.
fn pick_line(sketch: &Value, id: &str) -> Result<Value, String> {
    let gone = "the line picked is no longer in the sketch; pick it again";
    let curves = parse_curves(sketch)?;
    match ends(curves.get(id).ok_or(gone)?) {
        Some((a, b)) => Ok(json!({"line": id, "ends": [a, b]})),
        // a circle has no ends: it is a shape of one curve
        None => {
            let alone = |p: &Value| ids(&p["curves"]) == [id];
            let i = sketch["profiles"].as_array().and_then(|ps| ps.iter().position(alone)).ok_or(gone)?;
            pick(sketch, i)
        }
    }
}

/// What to keep of a selection the app hands over: a closed shape, or a line of the sketch.
pub fn pick_ref(sketch: &Value, picked: &Value) -> Result<Value, String> {
    match (picked["index"].as_u64(), picked["id"].as_str()) {
        (Some(i), _) => pick(sketch, i as usize),
        (None, Some(id)) => pick_line(sketch, id),
        _ => Err("pick closed shapes or lines of a sketch".into()),
    }
}

/// The curve a picked line is now: the one of the same name, else the one with the same ends.
fn find_line(sketch: &Value, curves: &HashMap<String, Curve>, pick: &Value) -> Option<String> {
    if let Some(id) = pick["line"].as_str().filter(|id| curves.get(*id).and_then(ends).is_some()) {
        return Some(id.into());
    }
    let (a, b) = (pt(&pick["ends"][0])?, pt(&pick["ends"][1])?);
    let near = |p: [f64; 2], q: [f64; 2]| dist(p, q) < 0.05;
    let listed = sketch["curves"].as_array()?.iter().filter_map(|c| c["id"].as_str());
    listed.filter(|id| curves.get(*id).and_then(ends).is_some_and(|(c, d)| (near(a, c) && near(b, d)) || (near(a, d) && near(b, c)))).map(String::from).next()
}

/// The selection that picks a kept shape or line again, where it is now.
pub fn found_ref(sketch: &Value, pick: &Value) -> Option<Value> {
    if pick["line"].is_string() {
        let id = find_line(sketch, &parse_curves(sketch).ok()?, pick)?;
        return Some(json!({"type": "external_sketch_curve", "sketch": sketch["id"], "id": id}));
    }
    Some(json!({"type": "profile", "sketch": sketch["id"], "index": find_pick(sketch, pick)?}))
}

/// What was clicked in the model, as an operation cuts it.
#[derive(Default)]
pub struct Picked {
    /// Shapes that stand alone, each with what is left standing inside it as its holes.
    pub outlines: Vec<Part>,
    /// Shapes inside another one, with what is left standing inside them as their islands.
    pub inside: Vec<Hole>,
    /// Lines, joined where they meet.
    pub lines: Vec<Polyline<f64>>,
}

/// The picked shapes and lines, found again. `as_holes`: every shape as one to cut the inside of.
pub fn picked(sketch: &Value, picks: &[Value], as_holes: bool) -> Result<Picked, String> {
    let curves = parse_curves(sketch)?;
    let (mut found, mut lines): (Vec<usize>, Vec<String>) = (Vec::new(), Vec::new());
    for p in picks {
        if p["line"].is_string() {
            lines.extend(find_line(sketch, &curves, p).filter(|l| !lines.contains(l)));
        } else {
            found.extend(find_pick(sketch, p).filter(|i| !found.contains(i)));
        }
    }
    let have = found.len() + lines.len();
    if have < picks.len() {
        return Err(format!("{} of the {} picked shapes can no longer be found; open the operation and pick the shapes again", picks.len() - have, picks.len()));
    }
    let holes_of = |p: &Value| p["holes"].as_array().map(|a| a.iter().map(ids).collect::<Vec<_>>()).unwrap_or_default();
    let nested: Vec<String> = sketch["profiles"].as_array().map(|ps| ps.iter().flat_map(holes_of).map(|h| key(&h)).collect()).unwrap_or_default();
    let mut out = Picked::default();
    for i in found {
        let p = &sketch["profiles"][i];
        let edge = ids(&p["curves"]);
        let outer = loop_polyline(&edge, &curves)?;
        let within: Result<Vec<_>, String> = holes_of(p).into_iter().map(|h| Ok((loop_polyline(&h, &curves)?, h.join(" ")))).collect();
        let within = within?;
        if as_holes || nested.contains(&key(&edge)) {
            out.inside.push(Hole { pline: outer, circle: circle_of(&edge, &curves), islands: within.into_iter().map(|h| h.0).collect(), label: edge.join(" "), grow: 0.0 });
        } else {
            let holes = within.into_iter().map(|(pline, label)| Hole { pline, circle: None, islands: Vec::new(), label, grow: 0.0 }).collect();
            out.outlines.push(Part { outer, holes });
        }
    }
    out.lines = chains(sketch, &curves, &|id| lines.contains(id));
    Ok(out)
}

/// Centre and diameter of a loop that is a single circle.
fn circle_of(edge: &[String], curves: &HashMap<String, Curve>) -> Option<([f64; 2], f64)> {
    match edge {
        [only] => match curves.get(only) {
            Some(Curve::Circle { c, r }) => Some((*c, 2.0 * r)),
            _ => None,
        },
        _ => None,
    }
}
