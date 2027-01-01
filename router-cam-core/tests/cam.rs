use cavalier_contours::core::math::Vector2;
use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline};
use router_cam_core::path::{self, Kind, Segment, Tabs, facing};
use router_cam_core::sketch::{dist, parts};
use router_cam_core::verify::{verify, Limits};
use serde_json::Value;

fn plate() -> Value {
    serde_json::from_str(include_str!("plate-sketch.json")).unwrap()
}

fn island() -> Value {
    serde_json::from_str(include_str!("island-sketch.json")).unwrap()
}

/// XY line pieces of every cutting move that ends below `below`.
fn cuts(segs: &[Segment], below: f64) -> Vec<([f64; 2], [f64; 2])> {
    let mut out = Vec::new();
    let mut prev: Option<path::Move> = None;
    for s in segs {
        if !s.link {
            prev = None;
        }
        for m in &s.moves {
            if let Some(p) = prev {
                if m.kind != Kind::Rapid && p.z.min(m.z) < below && dist([p.x, p.y], [m.x, m.y]) > 0.0 {
                    out.push(([p.x, p.y], [m.x, m.y]));
                }
            }
            prev = Some(*m);
        }
    }
    out
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
    dist(p, [a[0] + t * dx, a[1] + t * dy])
}

fn path_dist(p: [f64; 2], lines: &[([f64; 2], [f64; 2])]) -> f64 {
    lines.iter().map(|(a, b)| seg_dist(p, *a, *b)).fold(f64::MAX, f64::min)
}

fn wall_dist(pl: &Polyline<f64>, p: [f64; 2]) -> f64 {
    pl.closest_point(Vector2::new(p[0], p[1]), 1e-5).unwrap().distance
}

fn inside(pl: &Polyline<f64>, p: [f64; 2]) -> bool {
    pl.winding_number(Vector2::new(p[0], p[1])) != 0
}

#[test]
fn reads_the_plate_sketch() {
    let ps = parts(&plate()).unwrap();
    assert_eq!(ps.len(), 1);
    let expect = 200.0 * 120.0 - (4.0 - std::f64::consts::PI) * 100.0;
    assert!((ps[0].outer.area() - expect).abs() < 1e-6);
    assert_eq!(ps[0].holes.len(), 6);
    let mut dias: Vec<f64> = ps[0].holes.iter().filter_map(|h| h.circle.map(|c| c.1)).collect();
    dias.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(dias, vec![6.0, 6.0, 6.0, 6.0, 30.0]);
}

#[test]
fn reads_an_island_inside_a_pocket() {
    let ps = parts(&island()).unwrap();
    assert_eq!(ps.len(), 1);
    let pocket = ps[0].holes.iter().find(|h| h.circle.is_none()).unwrap();
    assert_eq!(pocket.islands.len(), 1);
    assert!((pocket.islands[0].area().abs() - 600.0).abs() < 1e-6);
}

#[test]
fn outside_profile_never_cuts_into_the_part_and_goes_all_the_way_round() {
    let ps = parts(&plate()).unwrap();
    let outer = &ps[0].outer;
    let segs = path::profile(outer, true, 6.0, 18.3, 3.0, 18.0, None).unwrap();
    assert_eq!(segs.len(), 1);
    let lines = cuts(&segs, -1e-9);
    for (a, b) in &lines {
        for p in [a, b] {
            assert!(!inside(outer, *p));
            assert!(wall_dist(outer, *p) >= 3.0 - 0.01, "tool centre too close: {}", wall_dist(outer, *p));
        }
    }
    let through = cuts(&segs, -18.3 + 1e-6);
    for p in path::ring_of(outer, true) {
        assert!(path_dist(p, &through) <= 3.0 + 0.02, "outline not cut through near {p:?}");
    }
    let zmin = segs[0].moves.iter().map(|m| m.z).fold(f64::MAX, f64::min);
    assert!((zmin + 18.3).abs() < 1e-9);
    // climb on the outside = clockwise
    let lap: Vec<[f64; 2]> = segs[0].moves.iter().filter(|m| (m.z + 18.3).abs() < 1e-9).map(|m| [m.x, m.y]).collect();
    assert!(path::signed_area(&lap) < 0.0);
}

#[test]
fn ramp_entry_never_plunges_straight_down_more_than_a_tab() {
    let ps = parts(&plate()).unwrap();
    let segs = path::profile(&ps[0].outer, true, 6.0, 18.3, 3.0, 18.0, None).unwrap();
    let plunges = segs[0].moves.iter().skip(1).filter(|m| m.kind == Kind::Plunge).count();
    assert_eq!(plunges, 0, "with a ramp and no tabs nothing should plunge vertically");
    assert!(segs[0].moves.iter().any(|m| m.kind == Kind::Ramp));
}

#[test]
fn tabs_leave_four_bridges_of_the_right_size() {
    let ps = parts(&plate()).unwrap();
    let tabs = Tabs { count: 4, width: 8.0, height: 3.0 };
    let segs = path::profile(&ps[0].outer, true, 6.0, 18.3, 3.0, 18.0, Some(&tabs)).unwrap();
    let tab_z = -18.3 + 3.0;
    // length travelled at tab height = 4 x (tab width + tool diameter), on each pass deeper than the tabs
    let moves = &segs[0].moves;
    let at_tab: f64 = moves
        .windows(2)
        .filter(|w| (w[0].z - tab_z).abs() < 1e-9 && (w[1].z - tab_z).abs() < 1e-9)
        .map(|w| dist([w[0].x, w[0].y], [w[1].x, w[1].y]))
        .sum();
    let deep_passes = path::levels(18.3, 3.0).iter().filter(|z| **z < tab_z - 1e-9).count() as f64;
    assert!((at_tab - deep_passes * 4.0 * 14.0).abs() < 1.0, "{at_tab}");
    // nothing below the tab top inside a bridge, but everything above it is still cut all round
    // points every millimetre along the outline (its straight sides have no vertices to test)
    let ring: Vec<[f64; 2]> = path::ring_of(&ps[0].outer, true)
        .windows(2)
        .flat_map(|w| {
            let n = dist(w[0], w[1]).ceil().max(1.0) as usize;
            (0..n).map(move |i| {
                let t = i as f64 / n as f64;
                [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])]
            })
        })
        .collect();
    let shallow = cuts(&segs, tab_z + 0.01);
    for p in &ring {
        assert!(path_dist(*p, &shallow) <= 3.0 + 0.02);
    }
    let through = cuts(&segs, tab_z - 1e-6);
    // A bridge is 8 mm at its narrowest (the middle of the kerf) and 8 + 6 mm where it meets the
    // part, because the round tool stops 3 mm short at each end: 4 x 14 sample points uncut.
    let uncut = ring.iter().filter(|p| path_dist(**p, &through) > 3.0 + 0.02).count();
    assert!((52..=60).contains(&uncut), "{uncut} mm of outline left as tabs");
}

fn check_pocket(outer: &Polyline<f64>, islands: &[Polyline<f64>], segs: &[Segment], levels: &[f64]) {
    let r = 3.0;
    // no gouge: the tool centre stays a radius clear of every wall, links included
    for s in segs {
        for m in &s.moves {
            let p = [m.x, m.y];
            assert!(inside(outer, p) && wall_dist(outer, p) >= r - 0.01, "gouge at {p:?}");
            for i in islands {
                assert!(!inside(i, p) && wall_dist(i, p) >= r - 0.01, "island gouge at {p:?}");
            }
        }
    }
    // coverage: every point the tool centre could stand on is swept at every level
    let b = outer.extents().unwrap();
    for z in levels {
        let lines: Vec<_> = {
            let mut out = Vec::new();
            let mut prev: Option<path::Move> = None;
            for s in segs {
                if !s.link {
                    prev = None;
                }
                for m in &s.moves {
                    if let Some(p) = prev {
                        if (p.z - z).abs() < 1e-9 && (m.z - z).abs() < 1e-9 {
                            out.push(([p.x, p.y], [m.x, m.y]));
                        }
                    }
                    prev = Some(*m);
                }
            }
            out
        };
        let (mut x, mut tested) = (b.min_x, 0);
        while x <= b.max_x {
            let mut y = b.min_y;
            while y <= b.max_y {
                let p = [x, y];
                let free = inside(outer, p)
                    && wall_dist(outer, p) >= r
                    && islands.iter().all(|i| !inside(i, p) && wall_dist(i, p) >= r);
                if free {
                    tested += 1;
                    assert!(path_dist(p, &lines) <= r + 0.02, "not cleared at {p:?} on level {z}");
                }
                y += 1.0;
            }
            x += 1.0;
        }
        assert!(tested > 100);
    }
}

#[test]
fn pocket_clears_everything_reachable_and_nothing_else() {
    let ps = parts(&plate()).unwrap();
    let h = ps[0].holes.iter().find(|h| h.circle.is_none()).unwrap();
    let segs = path::pocket(&h.pline, &h.islands, 6.0, 0.4, 6.0, 3.0, 12.0).unwrap();
    check_pocket(&h.pline, &h.islands, &segs, &[-3.0, -6.0]);
    // most rings are reached without lifting the tool
    assert!(segs.iter().filter(|s| !s.link).count() <= 4);
}

#[test]
fn pocket_leaves_an_island_standing() {
    let ps = parts(&island()).unwrap();
    let h = ps[0].holes.iter().find(|h| h.circle.is_none()).unwrap();
    let segs = path::pocket(&h.pline, &h.islands, 6.0, 0.4, 3.0, 3.0, 12.0).unwrap();
    check_pocket(&h.pline, &h.islands, &segs, &[-3.0]);
}

#[test]
fn a_tool_too_big_is_refused_or_reported() {
    let ps = parts(&plate()).unwrap();
    let small = ps[0].holes.iter().find(|h| h.circle.map_or(false, |c| c.1 == 6.0)).unwrap();
    assert!(path::pocket(&small.pline, &[], 8.0, 0.4, 3.0, 3.0, 0.0).unwrap_err().contains("does not fit"));
    assert!(path::profile(&small.pline, false, 8.0, 3.0, 3.0, 0.0, None).unwrap_err().contains("does not fit"));
}

#[test]
fn drill_pecks() {
    let s = path::drill([15.0, 15.0], 18.3, 6.0);
    let plunges: Vec<f64> = s.moves.iter().filter(|m| m.kind == Kind::Plunge).map(|m| m.z).collect();
    assert_eq!(plunges.len(), 4);
    for (got, want) in plunges.iter().zip([-6.0, -12.0, -18.0, -18.3]) {
        assert!((got - want).abs() < 1e-9);
    }
}

const GOOD: &str = "%\r\nG17 G21 G90\r\nG53 G0 Z0\r\nT1\r\nM6\r\nG0 Z10\r\nM3 S18000\r\nG0 X10 Y10\r\nG0 Z2\r\nG1 Z-3 F600\r\nG1 X50 F2000\r\nG0 Z10\r\nM5\r\nG53 G0 Z0\r\nM2\r\n%\r\n";

fn limits() -> Limits {
    Limits { safe_z: 10.0, thickness: 18.0, max_overcut: 1.0, bounds: [0.0, 0.0, 200.0, 120.0], margin: 7.0, top: 0.0, travel: None }
}

/// A tool change takes the machine to its tool change place: a program that then
/// comes down and cuts without first going to an X Y position is refused.
#[test]
fn checker_refuses_cutting_after_a_tool_change_without_a_place() {
    let two = GOOD.replace("G0 Z10\r\nM5", "G0 Z10\r\nM5\r\nG53 G0 Z0\r\nT2\r\nM6\r\nG53 G0 Z0\r\nM3 S18000\r\nG0 X50 Y10\r\nG0 Z2\r\nG1 Z-3 F600\r\nG0 Z10\r\nM5");
    assert!(verify(&two, &limits()).is_empty(), "{:?}", verify(&two, &limits()));
    // the second tool ends where the first did; leaving the move there out must not pass
    let p = verify(&two.replace("G0 X50 Y10\r\n", ""), &limits());
    assert!(p.iter().any(|x| x.contains("cutting move before X, Y and Z are all known")), "{p:?}");
    let p = verify(&two.replace("G0 X50 Y10\r\n", "G0 X50\r\n"), &limits());
    assert!(p.iter().any(|x| x.contains("cutting move before X, Y and Z are all known")), "{p:?}");
}

#[test]
fn checker_accepts_a_good_program() {
    assert!(verify(GOOD, &limits()).is_empty(), "{:?}", verify(GOOD, &limits()));
    // the ending Onefinity's own files use: spindle off, coolant off, M30
    let theirs = GOOD.replace("M2\r\n", "M9\r\nM30\r\n");
    assert!(verify(&theirs, &limits()).is_empty(), "{:?}", verify(&theirs, &limits()));
}

#[test]
fn checker_follows_arcs() {
    // a clockwise half circle over the top from X10 to X50 stays on the stock;
    // the same ends counter-clockwise dip to Y-10, which the last case above catches
    let arc = GOOD.replace("G1 X50 F2000", "G2 X50 Y10 I20 J0 F2000");
    assert!(verify(&arc, &limits()).is_empty(), "{:?}", verify(&arc, &limits()));
    // a rapid back down onto the arc's path is allowed only because the arc cut there
    let back = arc.replace("G0 Z10\r\nM5", "G0 Z10\r\nG0 X30 Y30\r\nG0 Z-2\r\nG0 Z10\r\nM5");
    assert!(verify(&back, &limits()).is_empty(), "{:?}", verify(&back, &limits()));
    let miss = back.replace("G0 X30 Y30", "G0 X30 Y25");
    assert!(verify(&miss, &limits()).iter().any(|p| p.contains("nothing has been cut")));
}

#[test]
fn checker_catches_each_kind_of_fault() {
    let cases = [
        (GOOD.replace("G0 Z10\r\nM5", "G0 X0\r\nG0 Z10\r\nM5"), "sideways rapid"),
        (GOOD.replace("G1 Z-3 F600", "G0 Z-3"), "nothing has been cut"),
        (GOOD.replace("Z-3", "Z-25"), "below the stock"),
        (GOOD.replace("X50", "X260"), "outside the stock"),
        (GOOD.replace("M3 S18000\r\n", ""), "spindle off"),
        (GOOD.replace(" F600", "").replace(" F2000", ""), "no feed rate"),
        (GOOD.replace("M2\r\n", ""), "no M2"),
        (GOOD.replace("T1\r\nM6", "T1 M6"), "separate lines"),
        (GOOD.replace("G1 X50 F2000", "G4 P1"), "unexpected code"),
        (GOOD.replace("G1 X50 F2000", "G2 X50 Y10 I15 J0 F2000"), "not on its circle"),
        (GOOD.replace("G1 X50 F2000", "G2 X50 Y10 Z-4 I20 J0 F2000"), "arc with a Z move"),
        (GOOD.replace("G1 X50 F2000", "G2 X50 Y10 F2000"), "no centre"),
        (GOOD.replace("G1 X50 F2000", "G3 X50 Y10 I20 J0 F2000"), "outside the stock"),
        (GOOD.replace("M5\r\nG53", "G53"), "spindle running"),
        (GOOD.replace("G0 Z2\r\n", "G0 X20 Z2\r\n"), "sideways and down"),
    ];
    for (bad, expect) in cases {
        let problems = verify(&bad, &limits());
        assert!(problems.iter().any(|p| p.contains(expect)), "wanted `{expect}`, got {problems:?}");
    }
}

#[test]
fn bezier_curves_from_imported_drawings_are_read() {
    // a quarter disc of radius 10: two lines and the usual cubic for a quarter circle
    let k = 5.522847498;
    let sketch = serde_json::json!({
        "curves": [
            {"id": "l1", "type": "line", "start_at": [0, 0], "end_at": [10, 0]},
            {"id": "s1", "type": "spline", "control": true, "degree": 3, "periodic": false,
             "points_at": [[0, 10], [k, 10], [10, k], [10, 0]]},
            {"id": "l2", "type": "line", "start_at": [0, 10], "end_at": [0, 0]}
        ],
        "profiles": [{"curves": ["l1", "s1", "l2"], "holes": []}]
    });
    let parts = router_cam_core::sketch::parts(&sketch).unwrap();
    let area = parts[0].outer.area();
    assert!((area - 25.0 * std::f64::consts::PI).abs() < 0.05, "{area}");
    assert!(parts[0].outer.vertex_count() > 10);
    // a spline through points is not a Bezier curve, and is refused by name
    let mut other = sketch.clone();
    other["curves"][1]["control"] = serde_json::json!(false);
    assert!(router_cam_core::sketch::parts(&other).err().unwrap().contains("s1 is a spline"));
}

#[test]
fn checker_holds_a_program_to_the_machines_travel_and_to_a_stock_top_above_zero() {
    // GOOD moves from X10 to X50, stays at Y10, and from Z10 down to Z-3
    let with = |travel: [f64; 3]| Limits { travel: Some(travel), ..limits() };
    assert!(verify(GOOD, &with([40.0, 0.0, 13.0])).is_empty());
    let p = verify(GOOD, &with([39.9, 100.0, 100.0]));
    assert!(p.len() == 1 && p[0].contains("moves over 40.0 mm in X (10 to 50), more than the machine's 39.9 mm of travel"), "{p:?}");
    let p = verify(GOOD, &with([100.0, 100.0, 12.0]));
    assert!(p.len() == 1 && p[0].contains("in Z (-3 to 10)"), "{p:?}");
    // an arc's bulge counts: the half circle over the top reaches Y30
    let arc = GOOD.replace("G1 X50 F2000", "G2 X50 Y10 I20 J0 F2000");
    assert!(verify(&arc, &with([100.0, 19.0, 100.0])).iter().any(|p| p.contains("in Y (10 to 30)")));
    assert!(verify(&arc, &with([100.0, 20.0, 100.0])).is_empty());

    // the same program with Z0 on the bed under 18 mm stock: every Z is 18 higher
    let bed: String = GOOD.replace("Z10", "Z28").replace("Z2", "Z20").replace("Z-3", "Z15").replace("G53 G0 Z0", "G53 G0 Z0");
    let on_bed = Limits { top: 18.0, ..limits() };
    assert!(verify(&bed, &on_bed).is_empty(), "{:?}", verify(&bed, &on_bed));
    // read as if Z0 were the top, the same file never comes down to a safe place to cut
    // and a file written for the top is, on the bed, 18 mm into the spoilboard
    assert!(verify(GOOD, &on_bed).iter().any(|p| p.contains("sideways rapid at Z10.000, below safe height 28")), "{:?}", verify(GOOD, &on_bed));
    let deep = bed.replace("Z15", "Z-1.5");
    assert!(verify(&deep, &on_bed).iter().any(|p| p.contains("deepest move Z-1.500 is below the stock")));
    assert!(verify(&bed.replace("Z15", "Z-0.9"), &on_bed).is_empty());
}

#[test]
fn facing_cuts_the_whole_rectangle_and_stays_on_it() {
    let rect = [10.0, 20.0, 130.0, 95.0];
    for (along_y, outline) in [(false, true), (true, false), (false, false)] {
        let segs = facing(rect, 6.0, 0.5, 1.2, 0.5, along_y, outline).unwrap();
        assert_eq!(segs.len(), 3, "1.2 mm in passes of at most 0.5 mm");
        let depths: Vec<f64> = segs.iter().map(|s| s.moves[0].z).collect();
        assert!(depths.iter().zip([-0.4, -0.8, -1.2]).all(|(a, b)| (a - b).abs() < 1e-9), "{depths:?}");
        for seg in &segs {
            // each pass: a plunge at the lower left corner, then level cutting, never off the rectangle
            assert_eq!((seg.moves[0].x, seg.moves[0].y, seg.moves[0].kind), (10.0, 20.0, Kind::Plunge));
            assert!(seg.moves[1..].iter().all(|m| m.kind == Kind::Feed && m.z == seg.moves[0].z));
            assert!(seg.moves.iter().all(|m| (10.0..=130.0).contains(&m.x) && (20.0..=95.0).contains(&m.y)));
            // the lines are no further apart than half the tool
            let across: Vec<f64> = seg.moves.iter().map(|m| if along_y { m.x } else { m.y }).collect();
            assert!(across.windows(2).all(|w| (w[1] - w[0]).abs() <= 3.0 + 1e-9 || outline), "{across:?}");
        }
        // every point of the rectangle, edges and corners included, is within the tool's radius of the last pass
        let lines = cuts(&segs[2..], -1.2 + 1e-9);
        let mut worst: f64 = 0.0;
        for i in 0..=240 {
            for j in 0..=150 {
                let p = [10.0 + 0.5 * i as f64, 20.0 + 0.5 * j as f64];
                worst = worst.max(path_dist(p, &lines));
            }
        }
        assert!(worst <= 3.0 + 1e-9, "a point is {worst} mm from the tool's centre line");
        // the lap round the edge: the last four moves visit all four corners
        let last = &segs[0].moves[segs[0].moves.len() - 4..];
        let corners = last.iter().filter(|m| (m.x == 10.0 || m.x == 130.0) && (m.y == 20.0 || m.y == 95.0)).count();
        assert_eq!(corners == 4 && last.windows(2).all(|w| w[0].x == w[1].x || w[0].y == w[1].y), outline);
    }
    assert!(facing(rect, 6.0, 0.95, 1.0, 0.5, false, true).unwrap_err().contains("stepover"));
    assert!(facing([0.0, 0.0, 0.0, 10.0], 6.0, 0.5, 1.0, 0.5, false, true).unwrap_err().contains("no area"));
    // a strip narrower than the tool still gets its two edge lines
    assert_eq!(facing([0.0, 0.0, 50.0, 2.0], 6.0, 0.5, 0.5, 0.5, false, false).unwrap()[0].moves.len(), 4);
}

fn lines_sketch() -> Value {
    serde_json::from_str(include_str!("lines-sketch.json")).unwrap()
}

#[test]
fn lines_that_close_no_shape_are_read_as_open_paths() {
    use router_cam_core::sketch::open_paths;
    let paths = open_paths(&lines_sketch()).unwrap();
    assert_eq!(paths.len(), 2, "an L of two lines and an arc; the rectangle's sides are not among them");
    let l = &paths[0];
    assert!(!l.is_closed() && l.vertex_count() == 3);
    let at = |pl: &Polyline<f64>, i: usize| [pl.at(i).x, pl.at(i).y];
    assert_eq!([at(l, 0), at(l, 1), at(l, 2)], [[10.0, 10.0], [60.0, 10.0], [60.0, 30.0]]);
    // the arc keeps its curve: half a turn about X90 Y10
    let a = &paths[1];
    assert_eq!((at(a, 0), at(a, 1)), ([110.0, 10.0], [70.0, 10.0]));
    assert!((a.at(0).bulge - 1.0).abs() < 1e-9);
    assert!(open_paths(&plate()).unwrap().is_empty());

    // cut along it: there and back, a pass deeper each way, every point on the path
    let seg = path::open_line(a, 1.0, 0.5).unwrap();
    assert!(seg.moves.iter().all(|m| ((m.x - 90.0).hypot(m.y - 10.0) - 20.0).abs() < 0.006 && m.y >= 10.0 - 1e-9));
    let plunges: Vec<(f64, f64, f64)> = seg.moves.iter().filter(|m| m.kind == Kind::Plunge).map(|m| (m.x, m.y, m.z)).collect();
    assert_eq!(plunges, [(110.0, 10.0, -0.5), (70.0, 10.0, -1.0)]);
    let last = seg.moves[seg.moves.len() - 1];
    assert_eq!((last.x, last.y, last.z), (110.0, 10.0, -1.0));
    let seg = path::open_line(l, 0.3, 0.5).unwrap();
    assert_eq!(seg.moves.iter().map(|m| (m.x, m.y, m.z)).collect::<Vec<_>>(), [(10.0, 10.0, -0.3), (60.0, 10.0, -0.3), (60.0, 30.0, -0.3)]);
}

#[test]
fn a_cut_a_set_distance_off_an_edge_stays_that_far_from_it() {
    // what a chamfer is made of: the tip 0.5 mm outside the plate's outline, or 0.5 mm inside its bore
    let parts = parts(&plate()).unwrap();
    let outer = &parts[0].outer;
    let segs = path::profile_at(outer, 0.5, true, 12.7, 1.5, 5.0, 10.0, None).unwrap();
    assert_eq!(segs.len(), 1);
    for m in &segs[0].moves {
        assert!((wall_dist(outer, [m.x, m.y]) - 0.5).abs() < 0.006 && !inside(outer, [m.x, m.y]), "X{} Y{}", m.x, m.y);
        assert!(m.z >= -1.5 - 1e-9);
    }
    assert!(segs[0].moves.iter().any(|m| (m.z + 1.5).abs() < 1e-9));
    let bore = parts[0].holes.iter().find(|h| h.circle.map_or(false, |c| (c.1 - 30.0).abs() < 0.01)).unwrap();
    let segs = path::profile_at(&bore.pline, 0.5, false, 12.7, 1.5, 5.0, 10.0, None).unwrap();
    assert!(segs[0].moves.iter().all(|m| (wall_dist(&bore.pline, [m.x, m.y]) - 0.5).abs() < 0.006 && inside(&bore.pline, [m.x, m.y])));
    // on the line itself: what an engraving along a shape's edge is
    let segs = path::profile_at(outer, 0.0, true, 6.0, 0.4, 5.0, 10.0, None).unwrap();
    assert!(segs[0].moves.iter().all(|m| wall_dist(outer, [m.x, m.y]) < 0.006));
    // the same cut as before for a profile: half the tool's width off the edge
    let (a, b) = (path::profile(outer, true, 6.0, 18.3, 6.0, 18.0, None).unwrap(), path::profile_at(outer, 3.0, true, 6.0, 18.3, 6.0, 18.0, None).unwrap());
    assert_eq!(a[0].moves.len(), b[0].moves.len());
    assert!(a[0].moves.iter().zip(&b[0].moves).all(|(p, q)| p.x == q.x && p.y == q.y && p.z == q.z));
}

fn loop_of(pts: &[[f64; 2]]) -> Polyline<f64> {
    let mut pl = Polyline::new_closed();
    for p in pts {
        pl.add(p[0], p[1], 0.0);
    }
    pl
}

#[test]
fn inside_corners_are_relieved_so_a_square_part_seats() {
    use router_cam_core::path::{pocket_relieved, profile_relieved, reliefs, Corners};
    // a 40 x 12 slot, and a 100 x 60 board with a 20 x 15 notch in its top edge
    let slot = loop_of(&[[30.0, 15.0], [70.0, 15.0], [70.0, 27.0], [30.0, 27.0]]);
    let board = loop_of(&[[0.0, 0.0], [100.0, 0.0], [100.0, 60.0], [60.0, 60.0], [60.0, 45.0], [40.0, 45.0], [40.0, 60.0], [0.0, 60.0]]);
    let r = 3.0;
    assert!(reliefs(&slot, true, r, Corners::AsCut).is_empty());
    assert!(reliefs(&slot, false, r, Corners::Dogbone).is_empty(), "round the outside of a rectangle every corner is reached");

    // dogbone: from a radius off both walls, along the bisector until the tool's edge is on the corner
    let dog = reliefs(&slot, true, r, Corners::Dogbone);
    assert_eq!(dog.len(), 4);
    for c in &dog {
        assert!((dist(c.centre, c.corner) - r * 2f64.sqrt()).abs() < 1e-9 && (dist(c.end, c.corner) - r).abs() < 1e-9);
        assert!((wall_dist(&slot, c.centre) - r).abs() < 1e-9 && inside(&slot, c.end));
        assert!((dist(c.centre, c.end) - r * (2f64.sqrt() - 1.0)).abs() < 1e-9);
    }
    // T-bone: along the long edge, so the tool ends on the short wall's line, a radius from the long wall
    let tee = reliefs(&slot, true, r, Corners::Tbone);
    let mut ends: Vec<[f64; 2]> = tee.iter().map(|c| [c.end[0].round(), c.end[1].round()]).collect();
    ends.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(ends, [[30.0, 18.0], [30.0, 24.0], [70.0, 18.0], [70.0, 24.0]]);
    assert!(tee.iter().all(|c| (dist(c.end, c.corner) - r).abs() < 1e-9));
    // the outside of the board: only the notch's two inner corners
    let notch = reliefs(&board, false, r, Corners::Dogbone);
    let mut at: Vec<[f64; 2]> = notch.iter().map(|c| c.corner).collect();
    at.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(at, [[40.0, 45.0], [60.0, 45.0]]);
    // a corner of another angle: 60 degrees, the tool still ends a radius from it
    let tri = loop_of(&[[0.0, 0.0], [60.0, 0.0], [30.0, 30.0 * 3f64.sqrt()]]);
    let t = reliefs(&tri, true, r, Corners::Dogbone);
    assert_eq!(t.len(), 3);
    assert!(t.iter().all(|c| (dist(c.end, c.corner) - r).abs() < 1e-9 && (dist(c.centre, c.corner) - 2.0 * r).abs() < 1e-9));
    assert!(reliefs(&tri, true, r, Corners::Tbone).iter().all(|c| (dist(c.end, c.corner) - r).abs() < 1e-9));

    // the cut: without reliefs exactly the old profile; with them the tool touches each corner and goes no nearer
    let plain = path::profile(&slot, false, 6.0, 6.0, 3.0, 12.0, None).unwrap();
    let (same, none) = profile_relieved(&slot, r, false, 6.0, 6.0, 3.0, 12.0, None, &[]).unwrap();
    assert!(none == 0 && same[0].moves.len() == plain[0].moves.len());
    for (rel, extra) in [(&dog, r * (2f64.sqrt() - 1.0)), (&tee, r)] {
        let (segs, made) = profile_relieved(&slot, r, false, 6.0, 6.0, 3.0, 12.0, None, rel).unwrap();
        assert_eq!(made, 4);
        let m = &segs[0].moves;
        for c in rel.iter() {
            let nearest = m.iter().map(|p| dist([p.x, p.y], c.corner)).fold(f64::MAX, f64::min);
            assert!((nearest - r).abs() < 1e-6, "{nearest}");
            // out and straight back, at both depths
            let visits = m.windows(3).filter(|w| dist([w[1].x, w[1].y], c.end) < 1e-9 && dist([w[0].x, w[0].y], c.centre) < 1e-9 && dist([w[2].x, w[2].y], c.centre) < 1e-9).count();
            assert!(visits >= 2, "{visits}");
        }
        assert!(m.iter().all(|p| inside(&slot, [p.x, p.y]) || wall_dist(&slot, [p.x, p.y]) < 1e-9), "a T-bone ends on the wall's line");
        // each lap is longer by the eight runs out and back
        let len = |ms: &[path::Move]| ms.windows(2).map(|w| dist([w[0].x, w[0].y], [w[1].x, w[1].y])).sum::<f64>();
        let laps = (len(m) - len(&plain[0].moves)) / (8.0 * extra);
        assert!(laps > 1.9 && laps < 3.1, "{laps}");
        assert!((m[m.len() - 1].z + 6.0).abs() < 1e-9);
    }
    // a pocket: the reliefs go on the pass along the wall only, once per level
    let (segs, made) = pocket_relieved(&slot, &[], 0.0, 6.0, 0.4, 4.0, 2.0, 12.0, &dog).unwrap();
    assert_eq!(made, 4);
    for c in &dog {
        let hits = segs.iter().flat_map(|s| s.moves.iter()).filter(|p| dist([p.x, p.y], c.end) < 1e-9).count();
        assert_eq!(hits, 2, "two levels");
    }
    assert!(segs.iter().flat_map(|s| s.moves.iter()).all(|p| inside(&slot, [p.x, p.y])));
    let old = path::pocket(&slot, &[], 6.0, 0.4, 4.0, 2.0, 12.0).unwrap();
    assert_eq!(old.len(), segs.len());
    // a tool too wide for the notch never gets to its corners: nothing is added
    let wide = reliefs(&board, false, 12.5, Corners::Dogbone);
    let (_, made) = profile_relieved(&board, 12.5, true, 25.0, 6.0, 3.0, 12.0, None, &wide).unwrap();
    assert_eq!((wide.len(), made), (2, 0));
}

/// The surface left by toolpaths, on a grid: the lowest any tool reached over each cell.
struct Heights {
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    z: Vec<f64>,
}

impl Heights {
    fn new(b: [f64; 4], cell: f64) -> Self {
        let (nx, ny) = (((b[2] - b[0]) / cell).ceil() as usize, ((b[3] - b[1]) / cell).ceil() as usize);
        Heights { x0: b[0], y0: b[1], cell, nx, ny, z: vec![0.0; nx * ny] }
    }
    /// `slope`: a V-bit's radius per depth; None for a flat end mill of radius `r`.
    fn cut(&mut self, segs: &[Segment], r: f64, slope: Option<f64>) {
        for s in segs {
            for w in s.moves.windows(2) {
                let (a, b) = (w[0], w[1]);
                let n = ((dist([a.x, a.y], [b.x, b.y]) / 0.1).ceil().max(1.0)) as usize;
                for k in 0..=n {
                    let t = k as f64 / n as f64;
                    let (x, y, z) = (a.x + t * (b.x - a.x), a.y + t * (b.y - a.y), a.z + t * (b.z - a.z));
                    if z >= 0.0 {
                        continue;
                    }
                    let reach = slope.map_or(r, |s| r.min(-z * s));
                    let (i0, i1) = ((((x - reach - self.x0) / self.cell).floor().max(0.0)) as usize, (((x + reach - self.x0) / self.cell).ceil() as usize).min(self.nx - 1));
                    let (j0, j1) = ((((y - reach - self.y0) / self.cell).floor().max(0.0)) as usize, (((y + reach - self.y0) / self.cell).ceil() as usize).min(self.ny - 1));
                    for j in j0..=j1 {
                        for i in i0..=i1 {
                            let d = dist(self.at(i, j), [x, y]);
                            if d <= reach {
                                let h = z + slope.map_or(0.0, |s| d / s);
                                let c = &mut self.z[j * self.nx + i];
                                *c = c.min(h);
                            }
                        }
                    }
                }
            }
        }
    }
    fn at(&self, i: usize, j: usize) -> [f64; 2] {
        [self.x0 + (i as f64 + 0.5) * self.cell, self.y0 + (j as f64 + 0.5) * self.cell]
    }
}

#[test]
fn an_inlay_plug_seats_in_its_pocket_with_the_walls_touching() {
    use router_cam_core::path::{left_standing, pocket_inset};
    use router_cam_core::vcarve::{vcarve, vcarve_from};
    // a triangle carved 5 mm deep; the plug goes 2.5 mm in and stands 2.5 mm clear; 60 degree bit, 1/8 in end mill
    let tri = loop_of(&[[0.0, 0.0], [50.0, 0.0], [25.0, 40.0]]);
    let border = [-8.0, -8.0, 58.0, 48.0];
    let rect = loop_of(&[[border[0], border[1]], [border[2], border[1]], [border[2], border[3]], [border[0], border[3]]]);
    let (depth, s, g, angle, cd) = (5.0, 2.5, 2.5, 60.0f64, 3.175);
    let slope = (angle.to_radians() / 2.0).tan();

    let mut pocket = Heights::new(border, 0.2);
    let v = vcarve(&tri, &[], angle, depth * slope, 2.0, 0.25).unwrap();
    assert!(v.too_wide && (v.depth - depth).abs() < 1e-6);
    pocket.cut(&pocket_inset(&tri, &[], depth * slope, cd, 0.4, depth, 1.5, 2.0 * cd).unwrap(), cd / 2.0, None);
    pocket.cut(&v.segments, 6.35, Some(slope));

    let mut plug = Heights::new(border, 0.2);
    let v = vcarve_from(&rect, &[tri.clone()], angle, g * slope, 2.0, 0.25, s).unwrap();
    assert!(v.too_wide && (v.depth - (s + g)).abs() < 1e-6);
    // the passes start at the real surface, three equal ones for 5 mm at 2 mm a pass, never deeper than the floor
    let lows: Vec<f64> = v.segments.iter().map(|sg| sg.moves.iter().map(|m| m.z).fold(0.0, f64::min)).collect();
    assert!((lows[0] + 5.0 / 3.0).abs() < 1e-6 && lows.iter().all(|z| *z >= -5.0 - 1e-9) && lows.iter().any(|z| (*z + 5.0).abs() < 1e-6), "{lows:?}");
    plug.cut(&pocket_inset(&rect, &[tri.clone()], g * slope, cd, 0.4, s + g, 1.5, 2.0 * cd).unwrap(), cd / 2.0, None);
    plug.cut(&v.segments, 6.35, Some(slope));

    // lay the plug face down on the pocket: its start plane on the pocket board's face
    let (mut worst_clash, mut worst_gap, mut walls) = (0.0f64, 0.0f64, 0);
    for j in 0..plug.ny {
        for i in 0..plug.nx {
            let p = plug.at(i, j);
            let (d, within) = (wall_dist(&tri, p), inside(&tri, p));
            let stands = s + plug.z[j * plug.nx + i]; // the plug's height above its start plane
            let room = -pocket.z[j * pocket.nx + i]; // the pocket's depth
            worst_clash = worst_clash.max(stands - room);
            if within && d > 0.4 && d < s * slope - 0.4 {
                walls += 1;
                worst_gap = worst_gap.max(room - stands);
            }
            if within && d > s * slope + 0.4 {
                assert_eq!(stands, s, "the plug's top is left as it was at {p:?}");
            }
            if !within && d > 0.4 {
                assert_eq!(room, 0.0, "the board round the pocket is untouched at {p:?}");
                let edge = (p[0] - border[0]).min(border[2] - p[0]).min(p[1] - border[1]).min(border[3] - p[1]);
                if edge > 2.0 * g * slope {
                    assert!(stands <= 1e-9, "round the plug everything is down to the start plane or lower: {stands} at {p:?}");
                }
            }
        }
    }
    assert!(worst_clash < 0.12, "nowhere does the plug stand where the pocket has no room: {worst_clash}");
    assert!(walls > 2000 && worst_gap < 0.2, "the sloped walls meet: {worst_gap} over {walls} cells");

    // the seating check: a 6 mm end mill leaves the pocket's 58 degree corners too high for a 60 degree bit,
    // the 1/8 in one does not; nothing is left when the V-bit's reach covers the end mill's radius
    assert!(left_standing(&tri, &[], depth * slope, (depth - s) * slope, 3.0) > 0);
    assert_eq!(left_standing(&tri, &[], depth * slope, (depth - s) * slope, cd / 2.0), 0);
    assert_eq!(left_standing(&tri, &[], depth * slope, 3.0, 3.0), 0);
    // two shapes 7 mm apart on the plug: the 1/8 in end mill fits between their slopes; at 6 mm apart it
    // does not, and a ridge is left; nor does a 6 mm end mill with a shallower plug
    let a = loop_of(&[[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]);
    let b = loop_of(&[[27.0, 0.0], [47.0, 0.0], [47.0, 20.0], [27.0, 20.0]]);
    let nearer = loop_of(&[[26.0, 0.0], [46.0, 0.0], [46.0, 20.0], [26.0, 20.0]]);
    let around = loop_of(&[[-10.0, -10.0], [56.0, -10.0], [56.0, 30.0], [-10.0, 30.0]]);
    assert_eq!(left_standing(&around, &[a.clone(), b.clone()], 2.5 * slope, 2.5 * slope, cd / 2.0), 0);
    assert!(left_standing(&around, &[a.clone(), nearer], 2.5 * slope, 2.5 * slope, cd / 2.0) > 0);
    assert!(left_standing(&around, &[a, b], 1.0 * slope, 1.0 * slope, 3.0) > 0);
}

/// Rest machining on one pocket: everything the thin tool could reach on its own is cut by
/// the big tool or by the rest cuts, the rest cuts stay off the walls, and they are a small
/// part of what clearing the whole pocket with the thin tool would take.
fn check_rest(outer: &Polyline<f64>, big_d: f64, d: f64, most: f64) -> (Vec<Segment>, usize) {
    check_rest_inset(outer, 0.0, big_d, d, most)
}

/// The same for a floor that stands `inset` in from the drawn edge (the flat middle of a V-carved shape).
fn check_rest_inset(outer: &Polyline<f64>, inset: f64, big_d: f64, d: f64, most: f64) -> (Vec<Segment>, usize) {
    let depth = 4.0;
    let big = cuts(&path::pocket_inset(outer, &[], inset, big_d, 0.4, depth, 2.0, 2.0 * big_d).unwrap(), -depth + 1e-6);
    let alone = cuts(&path::pocket_inset(outer, &[], inset, d, 0.4, depth, 2.0, 2.0 * d).unwrap(), -depth + 1e-6);
    let (segs, places) = path::rest_inset(outer, &[], inset, big_d, d, 0.4, depth, 2.0, 2.0 * d).unwrap();
    let rest = cuts(&segs, -depth + 1e-6);
    let (lo, hi) = alone.iter().fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), (a, _)| ([lo[0].min(a[0]), lo[1].min(a[1])], [hi[0].max(a[0]), hi[1].max(a[1])]));
    let (mut checked, mut by_rest) = (0, 0);
    let mut y = lo[1] - d;
    while y < hi[1] + d {
        let mut x = lo[0] - d;
        while x < hi[0] + d {
            let p = [x, y];
            if path_dist(p, &alone) <= d / 2.0 - 0.05 {
                checked += 1;
                let from_big = path_dist(p, &big) <= big_d / 2.0 + 0.03;
                let from_rest = !rest.is_empty() && path_dist(p, &rest) <= d / 2.0 + 0.03;
                assert!(from_big || from_rest, "wood left at {p:?}");
                if !from_big {
                    by_rest += 1;
                }
            }
            x += 0.25;
        }
        y += 0.25;
    }
    assert!(checked > 1000 && by_rest > 0, "{checked} points checked, {by_rest} cut only by the rest tool");
    for m in segs.iter().flat_map(|s| &s.moves) {
        assert!(inside(outer, [m.x, m.y]) && wall_dist(outer, [m.x, m.y]) >= inset + d / 2.0 - 0.006, "rest cut into the wall at {:?}", (m.x, m.y));
        assert!(m.z >= -depth - 1e-9);
    }
    let len = |c: &[([f64; 2], [f64; 2])]| c.iter().map(|(a, b)| dist(*a, *b)).sum::<f64>();
    assert!(len(&rest) < most * len(&alone), "rest cuts {:.0} mm, the thin tool alone {:.0} mm", len(&rest), len(&alone));
    (segs, places)
}

#[test]
fn rest_machining_cuts_the_corners_a_big_tool_leaves() {
    let outer = loop_of(&[[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]]);
    let (segs, places) = check_rest(&outer, 6.0, 2.0, 0.2);
    assert_eq!(places, 4);
    // every stretch starts where the big tool has already cut: no ramps, and each straight
    // plunge is within the big tool's cleared area
    let big = cuts(&path::pocket(&outer, &[], 6.0, 0.4, 4.0, 2.0, 12.0).unwrap(), -4.0 + 1e-6);
    for s in segs.iter().filter(|s| !s.link) {
        let m = s.moves[0];
        assert_eq!(m.kind, Kind::Plunge);
        assert!(path_dist([m.x, m.y], &big) <= 3.0 - 1.0 + 0.05, "plunge into uncut wood at {:?}", (m.x, m.y));
    }
    assert!(segs.iter().flat_map(|s| &s.moves).all(|m| m.kind != Kind::Ramp));
    // a round pocket leaves nothing for a thinner tool
    let mut round = Polyline::new_closed();
    round.add(-10.0, 0.0, 1.0);
    round.add(10.0, 0.0, 1.0);
    let (none, places) = path::rest(&round, &[], 6.0, 2.0, 0.4, 4.0, 2.0, 4.0).unwrap();
    assert!(none.is_empty() && places == 0);
    // and the rest tool must be the thinner one
    assert!(path::rest(&outer, &[], 3.0, 3.0, 0.4, 4.0, 2.0, 6.0).is_err());
}

#[test]
fn rest_machining_clears_a_neck_and_a_part_the_big_tool_cannot_enter() {
    // two squares joined by a neck 4 mm wide: a 6 mm tool clears the squares only
    let neck = loop_of(&[[0.0, 0.0], [20.0, 0.0], [20.0, 8.0], [30.0, 8.0], [30.0, 0.0], [50.0, 0.0], [50.0, 20.0], [30.0, 20.0], [30.0, 12.0], [20.0, 12.0], [20.0, 20.0], [0.0, 20.0]]);
    check_rest(&neck, 6.0, 3.0, 0.5);
    // a square, a neck, and an 8 mm square a 10 mm tool cannot enter: the thin tool ramps into it
    let lobe = loop_of(&[[0.0, 0.0], [30.0, 0.0], [30.0, 13.0], [35.0, 13.0], [35.0, 11.0], [43.0, 11.0], [43.0, 19.0], [35.0, 19.0], [35.0, 17.0], [30.0, 17.0], [30.0, 30.0], [0.0, 30.0]]);
    let (segs, _) = check_rest(&lobe, 10.0, 3.0, 0.5);
    assert!(segs.iter().flat_map(|s| &s.moves).any(|m| m.kind == Kind::Ramp));
}

#[test]
fn rest_machining_finishes_a_floor_that_stands_in_from_the_edge() {
    // the flat middle of a V-carved shape: 1.5 mm in from the drawn edge all round
    let outer = loop_of(&[[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]]);
    let (_, places) = check_rest_inset(&outer, 1.5, 6.0, 2.0, 0.2);
    assert_eq!(places, 4);
    let neck = loop_of(&[[0.0, 0.0], [20.0, 0.0], [20.0, 6.0], [30.0, 6.0], [30.0, 0.0], [50.0, 0.0], [50.0, 20.0], [30.0, 20.0], [30.0, 14.0], [20.0, 14.0], [20.0, 20.0], [0.0, 20.0]]);
    check_rest_inset(&neck, 1.5, 6.0, 3.0, 0.5);
}

/// The places a program's lines take the tool to while cutting, with the rapids left out.
fn cut_places(text: &str) -> Vec<[f64; 3]> {
    let (mut at, mut out) = ([0.0f64; 3], Vec::new());
    for l in text.lines().filter(|l| !l.starts_with(['(', '%']) && !l.contains("G53")) {
        for w in l.split_whitespace() {
            if let Some(k) = ["X", "Y", "Z"].iter().position(|a| w.starts_with(a)) {
                at[k] = w[1..].parse().unwrap();
            }
        }
        if l.starts_with("G1 ") {
            out.push(at);
        }
    }
    out
}

#[test]
fn a_program_in_parts_cuts_what_the_whole_one_does() {
    use router_cam_core::gcode::{emit, split, Op, Setup, ToolSpec, DATUM};
    use router_cam_core::path::{Kind, Move, Segment, CLEARANCE};
    let tool = ToolSpec { number: 2, name: "ball".into(), diameter: 3.0, rpm: 18000, feed: 1000.0, plunge: 500.0, v_angle: None, ball: true, taper: None, corner: 0.0, round: 0.0 };
    // one long wavy cut, a second cut that carries on from it at depth, and one reached over the top
    let wavy = |from: usize, n: usize, link: bool| Segment {
        approach_z: CLEARANCE,
        moves: (from..from + n).map(|i| Move { x: i as f64, y: (i % 7) as f64, z: -1.0 - (i % 5) as f64 * 0.3, kind: if i == from && !link { Kind::Plunge } else { Kind::Feed } }).collect(),
        link,
    };
    let op = |name: &str, segments| Op { name: name.into(), detail: String::new(), tool: tool.clone(), segments };
    let ops = [op("a", vec![wavy(0, 103, false), wavy(103, 41, true)]), op("b", vec![wavy(200, 50, false)])];
    let setup = Setup { title: "t".into(), safe_z: 8.0, notes: vec![], arcs: false, offset: [0.0; 3], datum: DATUM.into(), atc: false };
    let whole = cut_places(&emit(&ops, &setup).text);
    for n in [1, 2, 3, 5, 8, 20] {
        let split = split(&ops, n);
        assert!(split.len() <= n + 2 && split.len() * 2 >= n, "{n}: {}", split.len());
        let mut got: Vec<[f64; 3]> = Vec::new();
        for (k, part) in split.iter().enumerate() {
            let text = emit(part, &setup).text;
            assert!(!part[0].segments[0].link);
            let places = cut_places(&text);
            // a part that carries on a cut comes down first where the one before stopped
            let again = k > 0 && got.last() == places.first();
            got.extend(&places[usize::from(again)..]);
        }
        assert!(got == whole, "in {n} parts");
    }
}

#[test]
fn programs_run_after_each_other_must_fit_the_machine_together() {
    use router_cam_core::verify::{verify, verify_spanning, Limits, NOWHERE};
    let at = |x: f64| format!("G17 G21 G90\nG53 G0 Z0\nT1\nM6\nG0 Z10\nM3 S18000\nG0 X{x} Y0\nG0 Z2\nG1 Z-1 F500\nG1 X{} F1000\nG0 Z10\nM5\nG53 G0 Z0\nM2\n", x + 50.0);
    let lim = Limits { safe_z: 10.0, thickness: 18.0, max_overcut: 1.0, bounds: [0.0, -5.0, 900.0, 5.0], margin: 3.0, top: 0.0, travel: Some([500.0, 500.0, 100.0]) };
    let (a, b) = (at(0.0), at(800.0));
    assert!(verify(&a, &lim).is_empty() && verify(&b, &lim).is_empty(), "each fits by itself");
    let mut span = NOWHERE;
    assert!(verify_spanning(&a, &lim, &mut span).is_empty());
    let said = verify_spanning(&b, &lim, &mut span);
    assert!(said.len() == 1 && said[0].contains("850.0 mm in X"), "{said:?}");
}
