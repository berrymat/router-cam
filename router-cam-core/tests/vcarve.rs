//! V-carving is right when the cone never cuts outside the shape, and when
//! every point of the shape ends up as deep as its distance from the edge allows.
use cavalier_contours::polyline::{PlineSourceMut, Polyline};
use router_cam_core::path::{pocket_inset, ring_of, Kind, Segment};
use router_cam_core::sketch::parts;
use router_cam_core::vcarve::vcarve;

fn poly(pts: &[[f64; 2]]) -> Polyline<f64> {
    let mut pl = Polyline::new_closed();
    for p in pts {
        pl.add(p[0], p[1], 0.0);
    }
    pl
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

struct Shape {
    rings: Vec<Vec<[f64; 2]>>,
}

impl Shape {
    fn new(outer: &Polyline<f64>, islands: &[Polyline<f64>]) -> Shape {
        let mut rings = vec![ring_of(outer, true)];
        rings.extend(islands.iter().map(|i| ring_of(i, true)));
        Shape { rings }
    }
    /// Distance from the boundary, by brute force over every edge.
    fn edge_dist(&self, p: [f64; 2]) -> f64 {
        self.rings.iter().flat_map(|r| r.windows(2)).map(|w| seg_dist(p, w[0], w[1])).fold(f64::MAX, f64::min)
    }
    fn inside(&self, p: [f64; 2]) -> bool {
        let within = |r: &Vec<[f64; 2]>| {
            let mut c = false;
            for w in r.windows(2) {
                if (w[0][1] > p[1]) != (w[1][1] > p[1]) && p[0] < (w[1][0] - w[0][0]) * (p[1] - w[0][1]) / (w[1][1] - w[0][1]) + w[0][0] {
                    c = !c;
                }
            }
            c
        };
        within(&self.rings[0]) && !self.rings[1..].iter().any(within)
    }
    fn bounds(&self) -> [f64; 4] {
        let r = &self.rings[0];
        let f = |i: usize, init: f64, op: fn(f64, f64) -> f64| r.iter().map(|p| p[i]).fold(init, op);
        [f(0, f64::MAX, f64::min), f(1, f64::MAX, f64::min), f(0, f64::MIN, f64::max), f(1, f64::MIN, f64::max)]
    }
}

/// Every cutting position, with moves filled in every 0.05 mm: (x, y, depth).
fn cuts(segments: &[Segment]) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for s in segments {
        for w in s.moves.windows(2) {
            assert_ne!(w[1].kind, Kind::Rapid);
            let l = ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2) + (w[1].z - w[0].z).powi(2)).sqrt();
            let n = (l / 0.05).ceil().max(1.0) as usize;
            for i in 0..=n {
                let t = i as f64 / n as f64;
                out.push([w[0].x + t * (w[1].x - w[0].x), w[0].y + t * (w[1].y - w[0].y), -(w[0].z + t * (w[1].z - w[0].z))]);
            }
        }
    }
    out
}

/// Returns (worst cut past the edge, worst depth left uncut), both mm.
fn check(shape: &Shape, segments: &[Segment], angle: f64, max_r: f64) -> (f64, f64) {
    let slope = (angle.to_radians() / 2.0).tan();
    let cuts = cuts(segments);
    let mut gouge = 0.0f64;
    for c in &cuts {
        assert!(c[2] >= -1e-9, "the tool is above the surface while cutting");
        if c[2] > 1e-6 {
            assert!(shape.inside([c[0], c[1]]), "the tool cuts outside the shape at {c:?}");
        }
        gouge = gouge.max(c[2] * slope - shape.edge_dist([c[0], c[1]]));
    }
    let b = shape.bounds();
    let mut left = 0.0f64;
    let (nx, ny) = (((b[2] - b[0]) / 0.37) as usize, ((b[3] - b[1]) / 0.37) as usize);
    for i in 0..=nx {
        for j in 0..=ny {
            let p = [b[0] + 0.37 * i as f64 + 0.011, b[1] + 0.37 * j as f64 + 0.007];
            let d = shape.edge_dist(p);
            if !shape.inside(p) || d > max_r {
                continue; // outside, or in the middle a too-wide shape keeps
            }
            let cut = cuts.iter().map(|c| c[2] - (p[0] - c[0]).hypot(p[1] - c[1]) / slope).fold(0.0, f64::max);
            if d / slope - cut > left {
                left = d / slope - cut;
                if std::env::var("VC_DEBUG").is_ok() {
                    eprintln!("left {left:.3} at {p:?}, edge distance {d:.3}");
                }
            }
        }
    }
    (gouge, left)
}

fn carve(outer: &Polyline<f64>, islands: &[Polyline<f64>], angle: f64, max_r: f64, stepdown: f64) -> (f64, f64, f64, bool) {
    let v = vcarve(outer, islands, angle, max_r, stepdown, 0.25).unwrap();
    let (gouge, left) = check(&Shape::new(outer, islands), &v.segments, angle, max_r);
    (gouge, left, v.depth, v.too_wide)
}

#[test]
fn a_rectangle_is_carved_to_its_corners() {
    let r = poly(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]]);
    let (gouge, left, depth, too_wide) = carve(&r, &[], 90.0, 20.0, 100.0);
    assert!(gouge < 0.01, "gouge {gouge}");
    assert!(left < 0.03, "left {left}");
    assert!((depth - 5.0).abs() < 0.01, "a 90 degree bit goes half the width deep: {depth}");
    assert!(!too_wide);
    // a 60 degree bit goes deeper for the same width
    let (gouge, left, depth, _) = carve(&r, &[], 60.0, 20.0, 100.0);
    assert!(gouge < 0.01 && left < 0.03, "{gouge} {left}");
    assert!((depth - 5.0 / (30.0f64).to_radians().tan()).abs() < 0.01);
}

#[test]
fn an_inside_corner_is_swung_round() {
    // an L: the inside corner at (10, 10) turns away from the shape
    let l = poly(&[[0.0, 0.0], [30.0, 0.0], [30.0, 10.0], [10.0, 10.0], [10.0, 30.0], [0.0, 30.0]]);
    let (gouge, left, depth, _) = carve(&l, &[], 90.0, 20.0, 100.0);
    assert!(gouge < 0.01, "gouge {gouge}");
    assert!(left < 0.03, "left {left}");
    assert!((depth - 10.0 * (2.0f64.sqrt() - 1.0) / 1.0 - 0.0).abs() < 3.0 && depth > 5.0, "deepest where the arms meet: {depth}");
}

#[test]
fn a_ring_and_a_thin_wedge() {
    let mut outer = Polyline::new_closed();
    outer.add(-20.0, 0.0, 1.0);
    outer.add(20.0, 0.0, 1.0);
    let mut hole = Polyline::new_closed();
    hole.add(-12.0, 0.0, 1.0);
    hole.add(12.0, 0.0, 1.0);
    let (gouge, left, depth, _) = carve(&outer, &[hole], 90.0, 20.0, 100.0);
    assert!(gouge < 0.02, "gouge {gouge}");
    assert!(left < 0.05, "left {left}");
    assert!((depth - 4.0).abs() < 0.05, "an 8 mm wide ring: {depth}");

    let wedge = poly(&[[0.0, 0.0], [50.0, 2.0], [50.0, -2.0]]);
    let (gouge, left, _, _) = carve(&wedge, &[], 60.0, 20.0, 100.0);
    assert!(gouge < 0.01 && left < 0.03, "{gouge} {left}");
}

#[test]
fn a_wide_shape_is_cut_along_its_edge_only() {
    let r = poly(&[[0.0, 0.0], [60.0, 0.0], [60.0, 40.0], [0.0, 40.0]]);
    let (gouge, left, depth, too_wide) = carve(&r, &[], 90.0, 3.0, 100.0);
    assert!(too_wide);
    assert!((depth - 3.0).abs() < 1e-6, "{depth}");
    assert!(gouge < 0.01 && left < 0.03, "{gouge} {left}");
}

#[test]
fn passes_step_down_and_skip_what_is_already_cut() {
    let r = poly(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]]);
    let one = vcarve(&r, &[], 90.0, 20.0, 100.0, 0.25).unwrap();
    let three = vcarve(&r, &[], 90.0, 20.0, 2.0, 0.25).unwrap();
    let deepest = |segs: &[Segment], upto: usize| segs[..upto].iter().flat_map(|s| &s.moves).map(|m| -m.z).fold(0.0, f64::max);
    assert!(three.segments.len() > one.segments.len());
    assert!(deepest(&three.segments, one.segments.len().min(2)) <= 5.0 / 3.0 + 1e-6, "the first pass stays shallow");
    let (gouge, left) = check(&Shape::new(&r, &[]), &three.segments, 90.0, 20.0);
    assert!(gouge < 0.01 && left < 0.03, "{gouge} {left}");
    let length = |segs: &[Segment]| segs.iter().flat_map(|s| s.moves.windows(2)).map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y)).sum::<f64>();
    assert!(length(&three.segments) < 2.6 * length(&one.segments), "later passes only cut the deep middle");
}

#[test]
fn letters_from_a_sketch_are_carved() {
    // "Bo" inside a rectangle: text outlines are conics, the letters' counters are islands
    let sketch: serde_json::Value = serde_json::from_str(include_str!("sign-sketch.json")).unwrap();
    let ps = parts(&sketch).unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].holes.len(), 2);
    let mut islands: Vec<usize> = ps[0].holes.iter().map(|h| h.islands.len()).collect();
    islands.sort();
    assert_eq!(islands, [1, 2], "o has one counter, B two");
    for h in &ps[0].holes {
        let (gouge, left, depth, too_wide) = carve(&h.pline, &h.islands, 60.0, 6.0, 100.0);
        assert!(gouge < 0.02, "gouge {gouge}");
        assert!(left < 0.06, "left {left}");
        assert!(depth > 1.5 && depth < 6.0, "{depth}");
        assert!(!too_wide);
    }
}

#[test]
fn bad_input_is_refused() {
    let r = poly(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]]);
    assert!(vcarve(&r, &[], 5.0, 3.0, 1.0, 0.25).is_err());
    assert!(vcarve(&r, &[], 90.0, 0.0, 1.0, 0.25).is_err());
}

#[test]
fn an_end_mill_clears_the_flat_middle_and_stays_off_the_carved_edge() {
    // an L, 90 degree bit limited to 3 mm deep: the edge band is 3 mm wide, the rest is flat floor
    let l = poly(&[[0.0, 0.0], [60.0, 0.0], [60.0, 25.0], [25.0, 25.0], [25.0, 50.0], [0.0, 50.0]]);
    let (max_r, re, floor) = (3.0, 3.0, 3.0);
    let shape = Shape::new(&l, &[]);
    let segs = pocket_inset(&l, &[], max_r, 2.0 * re, 0.4, floor, 1.5, 12.0).unwrap();
    let cuts = cuts(&segs);
    for c in &cuts {
        assert!(c[2] <= floor + 1e-9, "deeper than the floor");
        if c[2] > 1e-6 {
            let d = shape.edge_dist([c[0], c[1]]);
            assert!(shape.inside([c[0], c[1]]) && d >= max_r + re - 0.01, "the end mill reaches {:.3} mm into the carved edge at {c:?}", max_r + re - d);
        }
    }
    // the floor: every point at least max_r from the edge, except the fillets the round
    // tool leaves in the five outward corners of the floor
    let at_floor: Vec<&[f64; 3]> = cuts.iter().filter(|c| c[2] > floor - 1e-6).collect();
    let (mut floor_pts, mut uncut) = (0, 0);
    for i in 0..240 {
        for j in 0..200 {
            let p = [0.125 + 0.25 * i as f64, 0.125 + 0.25 * j as f64];
            if shape.inside(p) && shape.edge_dist(p) >= max_r {
                floor_pts += 1;
                if !at_floor.iter().any(|c| (c[0] - p[0]).hypot(c[1] - p[1]) <= re + 0.01) {
                    uncut += 1;
                }
            }
        }
    }
    let (floor_area, uncut_area) = (floor_pts as f64 / 16.0, uncut as f64 / 16.0);
    let fillets = 5.0 * (1.0 - std::f64::consts::FRAC_PI_4) * re * re; // 9.7 mm2
    assert!(floor_area > 1200.0, "{floor_area}");
    assert!(uncut_area <= fillets + 1.0, "uncut {uncut_area} mm2 of {floor_area}, fillets are {fillets:.1}");
    assert!(uncut_area >= fillets - 1.5, "the corners should keep their fillets: {uncut_area}");
    // too narrow for the tool: refused, not cut wrong
    assert!(pocket_inset(&poly(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]]), &[], 3.0, 6.0, 0.4, 3.0, 1.5, 12.0).is_err());
}

/// Length of the cutting moves seen from above, and how much of it lies along
/// another stretch (within 0.03 mm in x, y and depth) further on or back in the path.
fn length_and_repeat(segments: &[Segment]) -> (f64, f64) {
    let pieces: Vec<([f64; 3], [f64; 3])> =
        segments.iter().flat_map(|s| s.moves.windows(2)).map(|w| ([w[0].x, w[0].y, w[0].z], [w[1].x, w[1].y, w[1].z])).collect();
    let length: f64 = pieces.iter().map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1])).sum();
    let mut repeat = 0.0;
    let mut at = 0.0;
    let mut ends = Vec::new();
    for (a, b) in &pieces {
        ends.push(at);
        at += (b[0] - a[0]).hypot(b[1] - a[1]);
    }
    for (i, (a, b)) in pieces.iter().enumerate() {
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        let n = (l / 0.1).ceil().max(1.0) as usize;
        for k in 0..n {
            let t = (k as f64 + 0.5) / n as f64;
            let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])];
            let again = pieces.iter().enumerate().any(|(j, (c, d))| {
                if (ends[j] - ends[i]).abs() < 1.0 {
                    return false; // the path beside it
                }
                let cd = [d[0] - c[0], d[1] - c[1], d[2] - c[2]];
                let cp = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
                let l2 = cd.iter().map(|v| v * v).sum::<f64>();
                let u = if l2 > 0.0 { ((cp[0] * cd[0] + cp[1] * cd[1] + cp[2] * cd[2]) / l2).clamp(0.0, 1.0) } else { 0.0 };
                (0..3).map(|m| (cp[m] - u * cd[m]).powi(2)).sum::<f64>().sqrt() < 0.03
            });
            if again {
                repeat += l / n as f64;
            }
        }
    }
    (length, repeat)
}

#[test]
fn the_middle_line_is_cut_once() {
    // a 40 x 10 rectangle: four 45 degree arms of 5*sqrt(2) and a middle line of 30
    let r = poly(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [0.0, 10.0]]);
    let v = vcarve(&r, &[], 90.0, 20.0, 100.0, 0.25).unwrap();
    let whole = 30.0 + 4.0 * 5.0 * 2f64.sqrt();
    let (length, repeat) = length_and_repeat(&v.segments);
    assert!(length > whole - 0.1 && length < whole + 2.0, "cut {length:.2} mm for a middle line of {whole:.2} mm");
    assert!(repeat < 2.0, "{repeat:.2} mm cut twice");
    assert!(v.segments.len() <= 4, "{} lifts", v.segments.len());

    // lettering: a ring is traced from its outside and from its counter; each is cut once
    let sketch: serde_json::Value = serde_json::from_str(include_str!("sign-sketch.json")).unwrap();
    for h in &parts(&sketch).unwrap()[0].holes {
        let v = vcarve(&h.pline, &h.islands, 60.0, 6.0, 100.0, 0.25).unwrap();
        let (length, repeat) = length_and_repeat(&v.segments);
        eprintln!("letter: {length:.1} mm cut, {repeat:.1} mm twice, {} segments", v.segments.len());
        assert!(repeat < 0.05 * length, "{repeat:.1} of {length:.1} mm cut twice");
        assert!(v.segments.len() <= 12, "{} lifts for one letter", v.segments.len());
    }
}
