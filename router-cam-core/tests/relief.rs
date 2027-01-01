use router_cam_core::path::{Kind, Segment};
use router_cam_core::relief::{carve, carve_with, cell_for, gouge, height_map, allowed, within, Cut, Cutter, Keep, Mesh, PagesError};

/// An 80 x 52 mm block 12 mm tall with a dome (part of a sphere of radius 40 whose centre is
/// 20 mm under the block's bottom, at X26 Y26: it stands 8 mm above the block, 48 mm across)
/// and a cone (base radius 10, 6 mm tall, at X64 Y26).
const DOME: ([f64; 3], f64) = ([26.0, 26.0, -20.0], 40.0);
const CONE: ([f64; 2], f64, f64) = ([64.0, 26.0], 10.0, 6.0);
const BLOCK: f64 = 12.0;
const GRID: f64 = 0.25;
const NX: usize = 321;
const NY: usize = 209;

/// The shapes' height at a point.
fn shape(x: f64, y: f64) -> f64 {
    let d = (x - DOME.0[0]).hypot(y - DOME.0[1]);
    let dome = if d < DOME.1 { DOME.0[2] + (DOME.1 * DOME.1 - d * d).sqrt() } else { 0.0 };
    let c = (x - CONE.0[0]).hypot(y - CONE.0[1]);
    let cone = if c < CONE.1 { BLOCK + CONE.2 * (1.0 - c / CONE.1) } else { 0.0 };
    BLOCK.max(dome).max(cone)
}

/// The model: those shapes as triangles 0.25 mm apart, with the block's sides and bottom
/// left out (they are never seen from above).
fn model() -> Mesh {
    let mut positions = Vec::new();
    for j in 0..NY {
        for i in 0..NX {
            let (x, y) = (i as f64 * GRID, j as f64 * GRID);
            positions.push([x, y, shape(x, y)]);
        }
    }
    let mut triangles = Vec::new();
    for j in 0..NY - 1 {
        for i in 0..NX - 1 {
            let a = (j * NX + i) as u32;
            triangles.push([a, a + 1, a + NX as u32]);
            triangles.push([a + 1, a + NX as u32 + 1, a + NX as u32]);
        }
    }
    Mesh { positions, triangles, tolerance: 0.0 }
}

/// The model's true height at a point: on its triangles, worked out here from the shapes
/// and not from the mesh the code is given.
fn surface(x: f64, y: f64) -> f64 {
    let (fx, fy) = ((x / GRID).clamp(0.0, (NX - 1) as f64), (y / GRID).clamp(0.0, (NY - 1) as f64));
    let (i, j) = ((fx.floor() as usize).min(NX - 2), (fy.floor() as usize).min(NY - 2));
    let (s, t) = (fx - i as f64, fy - j as f64);
    let z = |a: usize, b: usize| shape(a as f64 * GRID, b as f64 * GRID);
    if s + t <= 1.0 {
        z(i, j) + s * (z(i + 1, j) - z(i, j)) + t * (z(i, j + 1) - z(i, j))
    } else {
        z(i + 1, j + 1) + (1.0 - s) * (z(i, j + 1) - z(i + 1, j + 1)) + (1.0 - t) * (z(i + 1, j) - z(i + 1, j + 1))
    }
}

const TOP: f64 = 20.0; // the dome's top: 40 - 20

/// Every cut is ramped into: from its start the tool is never further down than a profile's
/// ramp (one depth per pass in three diameters) allows for the way it has gone, and it never
/// comes straight down after its start.
fn ramps_in(segs: &[Segment], cut: &Cut, name: &str) {
    let steepest = cut.stepdown / (3.0 * cut.diameter);
    let mut deepest = 0.0f64;
    for s in segs {
        let (mut gone, mut worst) = (0.0, 0.0f64);
        for w in s.moves.windows(2) {
            assert!(!matches!(w[1].kind, Kind::Plunge), "{name}: comes straight down after its start");
            gone += (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
            worst = worst.max((s.moves[0].z - w[1].z) - steepest * gone);
            deepest = deepest.max(s.moves[0].z - w[1].z);
        }
        assert!(worst < 0.011, "{name}: {worst} below the ramp");
    }
    assert!(deepest > 0.5, "{name}: the cuts do go down");
}

/// The finishing cuts are ramped into the wood roughing left. The roughing cuts are run on a
/// board here (the plugin's simulator, on a grid of its own), then each finishing cut in turn:
/// at every move's end the tool must be no further under the highest wood beneath it, as the
/// board stood before that cut, than a profile's ramp allows for the way the cut has gone.
/// Returns how far the first cut's start is below the stock's top.
fn ramps_into_wood(rough: &[Segment], rough_cut: &Cut, finish: &[Segment], cut: &Cut) -> f64 {
    use router_cam_core::sim::{End, Stock};
    let end = |c: &Cut| if c.ball { End::Ball } else { End::Flat };
    let mut board = Stock::new([-5.0, -5.0, 85.0, 57.0], 30.0, 400_000);
    let sweep = |board: &mut Stock, s: &Segment, c: &Cut| {
        for w in s.moves.windows(2) {
            board.sweep(end(c), c.diameter / 2.0, [w[0].x, w[0].y, w[0].z], [w[1].x, w[1].y, w[1].z]);
        }
    };
    for s in rough {
        sweep(&mut board, s, rough_cut);
    }
    let (steepest, r) = (cut.stepdown / (3.0 * cut.diameter), cut.diameter / 2.0);
    let mut worst = 0.0f64;
    for s in finish {
        let mut gone = 0.0;
        for (k, m) in s.moves.iter().enumerate() {
            if k > 0 {
                assert!(!matches!(m.kind, Kind::Plunge), "finishing: comes straight down after its start");
                gone += (m.x - s.moves[k - 1].x).hypot(m.y - s.moves[k - 1].y);
            }
            if steepest * gone > 13.0 {
                break; // deeper than the model: nothing left to check on this cut
            }
            // the highest wood under the tool: cells whose middles are two and a half cells inside its
            // edge (where a cut's edge falls is known to half a cell on this board and on the plugin's)
            let (ci, cj, n) = (((m.x - board.x0) / board.cell) as isize, ((m.y - board.y0) / board.cell) as isize, (r / board.cell) as isize + 1);
            let mut top = f64::NEG_INFINITY;
            for j in (cj - n).max(0)..=(cj + n).min(board.ny as isize - 1) {
                for i in (ci - n).max(0)..=(ci + n).min(board.nx as isize - 1) {
                    let (x, y) = (board.x0 + (i as f64 + 0.5) * board.cell, board.y0 + (j as f64 + 0.5) * board.cell);
                    if (x - m.x).hypot(y - m.y) <= r - 2.5 * board.cell {
                        top = top.max(f64::from(board.h[j as usize * board.nx + i as usize]));
                    }
                }
            }
            worst = worst.max(top - m.z - steepest * gone);
        }
        sweep(&mut board, s, cut);
    }
    assert!(worst < 0.15, "finishing: {worst} mm further into the wood than the ramp allows");
    -finish[0].moves[0].z
}

fn cutting(segs: &[Segment]) -> Vec<[f64; 3]> {
    // every cutting move, in steps of 0.05 mm
    let mut out = Vec::new();
    for s in segs {
        for w in s.moves.windows(2) {
            let n = ((w[1].x - w[0].x).hypot(w[1].y - w[0].y) / 0.05).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                out.push([w[0].x + t * (w[1].x - w[0].x), w[0].y + t * (w[1].y - w[0].y), w[0].z + t * (w[1].z - w[0].z)]);
            }
        }
    }
    out
}

/// How far a ball of radius r with its tip at p cuts into the true surface (positive: a gouge).
/// Tried against the surface on a fine grid under the ball.
fn ball_into(p: [f64; 3], r: f64) -> f64 {
    let mut worst = f64::NEG_INFINITY;
    let n = 24;
    for a in -n..=n {
        for b in -n..=n {
            let (dx, dy) = (a as f64 * r / n as f64, b as f64 * r / n as f64);
            let d2 = dx * dx + dy * dy;
            if d2 <= r * r {
                let ball = p[2] + TOP + r - (r * r - d2).sqrt(); // the ball's underside here, in the model's Z
                worst = worst.max(surface(p[0] + dx, p[1] + dy) - ball);
            }
        }
    }
    worst
}

#[test]
fn the_height_map_is_the_surface_seen_from_above_and_never_under_it() {
    let mesh = model();
    assert_eq!(cell_for(80.0, 52.0, 1_200_000), 0.1);
    assert!((cell_for(300.0, 200.0, 1_200_000) - 0.2236).abs() < 1e-3);
    let m = height_map(&mesh, 0.1, 0.0, 0.0).unwrap();
    assert_eq!((m.nx, m.ny), (801, 521));
    assert!((m.top - TOP).abs() < 1e-9 && (m.floor + 8.0).abs() < 1e-6, "{} {}", m.top, m.floor);
    let (mut under, mut over) = (0.0f64, 0.0f64);
    for j in 0..m.ny {
        for i in 0..m.nx {
            let (x, y) = (m.x0 + i as f64 * m.cell, m.y0 + j as f64 * m.cell);
            let e = m.h[j * m.nx + i] as f64 - (surface(x, y) - TOP);
            under = under.min(e);
            over = over.max(e);
        }
    }
    // never under the true surface; over it by at most the rise over a grid step and a half
    // (the dome's edge is the steepest: 0.75, across a diagonal: 0.21 mm)
    assert!(under > -1e-4, "under by {under}");
    assert!(over < 0.75 * 0.1 * 2.1214 + 0.005, "over by {over}");
    // a depth limit raises the floor
    let m = height_map(&mesh, 0.1, 5.0, 0.0).unwrap();
    assert!((m.floor + 5.0).abs() < 1e-9 && m.h.iter().all(|z| *z >= -5.0));
    // triangles made to a tolerance may lie that far under a rounded surface: the map is raised by it
    let exact = height_map(&mesh, 0.1, 0.0, 0.0).unwrap();
    let loose = height_map(&Mesh { tolerance: 0.05, ..model() }, 0.1, 0.0, 0.0).unwrap();
    assert!((loose.floor - exact.floor - 0.05).abs() < 1e-6);
    assert!(exact.h.iter().zip(&loose.h).all(|(a, b)| (b - (a + 0.05).min(0.0)).abs() < 1e-6));
    // something to carve is needed
    assert!(height_map(&Mesh { positions: vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]], triangles: vec![[0, 1, 2]], tolerance: 0.0 }, 0.1, 0.0, 0.0).is_err());
}

#[test]
fn a_ball_follows_the_surface_without_cutting_into_it() {
    let m = height_map(&model(), 0.1, 0.0, 0.0).unwrap();
    let ball = Cut { diameter: 6.0, ball: true, taper: None, stepover: 0.1, stepdown: 2.0 };
    let c = carve(&m, &ball, &ball, 0.5, false).unwrap();
    assert!((c.deepest - 8.0).abs() < 0.01, "{}", c.deepest);
    assert!((c.pass - 0.6).abs() < 1e-9 && (c.scallop - 0.015).abs() < 0.001, "{} {}", c.pass, c.scallop);
    assert_eq!(c.finish.len(), 1);
    let pts = cutting(&c.finish);
    // The tool ramps in from the wood roughing left, not from the stock's top: it starts
    // well down, on what roughing left beside the dome. However long
    // the ramp, after 8 mm down at 2 in 18 the passes have begun again from the cut's own start.
    let start = ramps_into_wood(&c.rough, &ball, &c.finish, &ball);
    assert!(start > 4.0 && start < 7.6, "the cut starts {start} mm down");
    // with no roughing before it, a cut ramps in from the stock's top
    let shallow = carve(&height_map(&model(), 0.1, 1.5, 0.0).unwrap(), &ball, &ball, 0.5, false).unwrap();
    assert!(shallow.rough.is_empty() && shallow.bite.is_none());
    ramps_in(&shallow.finish, &ball, "finishing alone");
    assert!(shallow.finish[0].moves[0].z.abs() < 1e-9);
    let from = (0..c.finish[0].moves.len()).scan(0.0, |gone, k| {
        if k > 0 {
            let (a, b) = (&c.finish[0].moves[k - 1], &c.finish[0].moves[k]);
            *gone += (b.x - a.x).hypot(b.y - a.y);
        }
        Some(*gone)
    }).position(|gone| gone >= 8.0 * 18.0 / 2.0).unwrap();
    let passes = [Segment { moves: c.finish[0].moves[from..].to_vec(), ..c.finish[0].clone() }];
    let pts_all = pts;
    let pts = cutting(&passes);
    let into_all = pts_all.iter().step_by(7).map(|p| ball_into(*p, 3.0)).fold(f64::NEG_INFINITY, f64::max);
    assert!(into_all < 0.02, "ramping in, the ball cuts {into_all} mm into the model");
    // never into the true surface, and on every pass close down onto it
    let (mut into, mut off) = (f64::NEG_INFINITY, 0.0f64);
    for p in pts.iter().step_by(7) {
        let g = ball_into(*p, 3.0);
        into = into.max(g);
        off = off.max(-g);
    }
    assert!(into < 0.02, "the ball cuts {into} mm into the model");
    // (most at the cone's sharp tip, which falls between grid points: the points round it are
    // raised to keep the ball off it)
    assert!(off < 0.06, "the ball stands {off} mm off the model");
    // it reaches the block's top beside the dome, the dome's top and the cone's tip
    let tip_at = |x: f64, y: f64| pts.iter().filter(|p| (p[0] - x).hypot(p[1] - y) < 0.31).map(|p| p[2]).fold(f64::MAX, f64::min);
    assert!((tip_at(26.0, 26.0) - 0.0).abs() < 0.01, "{}", tip_at(26.0, 26.0));
    assert!((tip_at(64.0, 26.0) - (-2.0)).abs() < 0.1, "{}", tip_at(64.0, 26.0));
    assert!((tip_at(77.0, 3.0) - (-8.0)).abs() < 0.01, "{}", tip_at(77.0, 3.0));
    // the plugin's own check agrees (points left out of a straight run may be 0.01 mm off it)
    assert!(gouge(&m, &ball, 0.0, &c.finish) < 0.02, "{}", gouge(&m, &ball, 0.0, &c.finish));
    // along Y the same surface is followed
    let y = carve(&m, &ball, &ball, 0.5, true).unwrap();
    let into = cutting(&y.finish).iter().step_by(11).map(|p| ball_into(*p, 3.0)).fold(f64::NEG_INFINITY, f64::max);
    assert!(into < 0.02 && (y.deepest - 8.0).abs() < 0.01, "{into}");
}

#[test]
fn roughing_goes_down_in_levels_and_stays_an_allowance_off_the_surface() {
    let m = height_map(&model(), 0.1, 0.0, 0.0).unwrap();
    let ball = Cut { diameter: 6.0, ball: true, taper: None, stepover: 0.1, stepdown: 2.0 };
    let flat = Cut { diameter: 6.0, ball: false, taper: None, stepover: 0.4, stepdown: 2.5 };
    let c = carve(&m, &ball, &flat, 0.5, false).unwrap();
    assert!(!c.rough.is_empty());
    // a flat end mill's whole end stays 0.5 mm above the true surface under it
    let mut least = f64::MAX;
    for p in cutting(&c.rough).iter().step_by(5) {
        let mut high = f64::MIN;
        for a in -12..=12 {
            for b in -12..=12 {
                let (dx, dy) = (a as f64 * 0.25, b as f64 * 0.25);
                if dx * dx + dy * dy <= 9.0 {
                    high = high.max(surface(p[0] + dx, p[1] + dy));
                }
            }
        }
        least = least.min(p[2] + TOP - high);
    }
    assert!(least > 0.5 - 0.02, "roughing comes within {least} mm of the model");
    assert!(gouge(&m, &flat, 0.5, &c.rough) < 0.02, "{}", gouge(&m, &flat, 0.5, &c.rough));
    // three levels to 7.5 mm (8 less the allowance), none deeper than its level, each
    // segment entered from the stock's top or 2 mm above the level before
    let lowest = c.rough.iter().flat_map(|s| &s.moves).map(|m| m.z).fold(0.0, f64::min);
    assert!((lowest + 7.5).abs() < 0.01, "{lowest}");
    // (each cut belongs to the level its deepest point lies in; the levels come in order, top down)
    let mut order: Vec<i64> = c.rough.iter().map(|s| (-s.moves.iter().map(|m| m.z).fold(0.0, f64::min) / 2.5 - 1e-6).ceil() as i64).collect();
    order.dedup();
    assert_eq!(order, vec![1, 2, 3]);
    assert!(c.rough.iter().all(|s| s.approach_z >= 0.0 && s.moves[0].kind == Kind::Plunge));
    ramps_in(&c.rough, &flat, "roughing");
    // the dome's top is the stock's top: nothing is roughed over it
    assert!(cutting(&c.rough).iter().all(|p| (p[0] - 26.0).hypot(p[1] - 26.0) > 2.0 || p[2] > -0.01));
    // after roughing, the finishing pass has at most the allowance and the roughing's steps to take:
    // the roughing leaves no more than 0.5 mm plus one depth step anywhere the ball goes
    // (checked in a corner of the block: the roughing reaches its last level there)
    let at = cutting(&c.rough).iter().filter(|p| (p[0] - 77.0).hypot(p[1] - 3.0) < 1.5).map(|p| p[2]).fold(f64::MAX, f64::min);
    assert!((at + 7.5).abs() < 0.01, "{at}");

    // a shallow model needs no roughing with the same tool; a depth limit is kept
    let shallow = height_map(&model(), 0.1, 1.5, 0.0).unwrap();
    let c = carve(&shallow, &ball, &ball, 0.5, false).unwrap();
    assert!(c.rough.is_empty() && (c.deepest - 1.5).abs() < 1e-6);
    assert!(c.finish.iter().flat_map(|s| &s.moves).all(|m| m.z >= -1.5 - 1e-9));
    assert!(carve(&m, &Cut { stepover: 0.95, ..ball }, &ball, 0.5, false).is_err());
}

#[test]
fn a_boundary_keeps_the_tool_inside_it() {
    let m = height_map(&model(), 0.1, 0.0, 0.0).unwrap();
    let ball = Cut { diameter: 6.0, ball: true, taper: None, stepover: 0.1, stepdown: 2.0 };
    let flat = Cut { diameter: 6.0, ball: false, taper: None, stepover: 0.4, stepdown: 2.5 };
    let ring = |cx: f64, cy: f64, r: f64| -> Vec<[f64; 2]> { (0..=360).map(|k| [cx + r * (k as f64).to_radians().cos(), cy + r * (k as f64).to_radians().sin()]).collect() };
    let cut = |mask: &[bool], edge: &[Vec<[f64; 2]>]| {
        let (fc, rc) = (Cutter::new(&ball, &m), Cutter::new(&flat, &m));
        carve_with(&m, &ball, &flat, &fc, &rc, 0.5, false, Some(&Keep { finish: mask, rough: mask, finish_edge: edge, rough_edge: edge }))
    };

    // no boundary and a boundary round everything give the same cuts
    let open = carve(&m, &ball, &flat, 0.5, false).unwrap();
    let all = within(&m, &[vec![[-1.0, -1.0], [81.0, -1.0], [81.0, 53.0], [-1.0, 53.0], [-1.0, -1.0]]]);
    assert!(all.iter().all(|k| *k));
    let same = cut(&all, &[]).unwrap();
    let flatten = |segs: &[Segment]| -> Vec<(i64, i64, i64)> { segs.iter().flat_map(|s| &s.moves).map(|p| ((p.x * 1e4) as i64, (p.y * 1e4) as i64, (p.z * 1e4) as i64)).collect() };
    assert_eq!(flatten(&open.finish), flatten(&same.finish));
    assert_eq!(flatten(&open.rough), flatten(&same.rough));

    // the tool's axis kept 3 mm inside a circle of radius 18 over the dome and one of 9 over the cone
    let lines = [ring(26.0, 26.0, 18.0), ring(64.0, 26.0, 9.0)];
    let mask = allowed(&m, &lines, 3.0);
    let exact = |x: f64, y: f64| (x - 26.0).hypot(y - 26.0).min((x - 64.0).hypot(y - 26.0) + 9.0);
    for (n, k) in mask.iter().enumerate() {
        let (x, y) = ((n % m.nx) as f64 * m.cell + m.x0, (n / m.nx) as f64 * m.cell + m.y0);
        let d = 15.0 - exact(x, y); // how far inside the kept places
        assert!(*k == (d > 0.0) || d.abs() < 0.01, "{x} {y}");
    }
    let edge = [ring(26.0, 26.0, 15.0), ring(64.0, 26.0, 6.0)];
    let inside = |x: f64, y: f64, grow: f64| (x - 26.0).hypot(y - 26.0) <= 15.0 + grow || (x - 64.0).hypot(y - 26.0) <= 6.0 + grow;
    let c = cut(&mask, &edge).unwrap();
    for p in cutting(&c.finish).iter().chain(cutting(&c.rough).iter()) {
        assert!(inside(p[0], p[1], 0.011), "a cut at {p:?} is outside the boundary");
    }
    // both places are carved, and right to the edge all the way round: the last cuts run along it
    let reach = |segs: &[Segment], cx: f64, cy: f64, r: f64| -> usize {
        let mut seen = vec![false; 72];
        for p in cutting(segs).iter().filter(|p| ((p[0] - cx).hypot(p[1] - cy) - r).abs() < 0.011) {
            seen[((p[1] - cy).atan2(p[0] - cx).to_degrees().rem_euclid(360.0) / 5.0) as usize % 72] = true;
        }
        seen.iter().filter(|k| **k).count()
    };
    assert_eq!(reach(&c.finish, 26.0, 26.0, 15.0), 72);
    assert_eq!(reach(&c.finish, 64.0, 26.0, 6.0), 72);
    assert_eq!(reach(&c.rough, 26.0, 26.0, 15.0), 72, "roughing goes round the edge too");
    // The cuts along the edge are ramped into: the tool starts at the top of the wood there
    // (the stock's top when finishing, the level before when roughing) and goes down along
    // the line no steeper than a profile's ramp, one depth per pass in three diameters.
    for (segs, cut, name) in [(&c.finish, &ball, "finishing"), (&c.rough, &flat, "roughing")] {
        // the cuts along the edge: every move of theirs is on one of the two circles
        let on_edge = |m: &router_cam_core::path::Move| ((m.x - 26.0).hypot(m.y - 26.0) - 15.0).abs() < 0.011 || ((m.x - 64.0).hypot(m.y - 26.0) - 6.0).abs() < 0.011;
        assert!(segs.iter().filter(|s| s.moves.iter().all(on_edge)).count() >= 2, "{name}: no cut along the edge");
        if name == "roughing" {
            ramps_in(segs, cut, name);
        }
    }
    ramps_into_wood(&c.rough, &flat, &c.finish, &ball);
    assert!(c.bite.unwrap() < 2.6, "{:?}", c.bite);
    // inside, the surface is followed as without a boundary
    let into = cutting(&c.finish).iter().step_by(7).map(|p| ball_into(*p, 3.0)).fold(f64::NEG_INFINITY, f64::max);
    assert!(into < 0.02, "{into}");
    let (g, gr) = (gouge(&m, &ball, 0.0, &c.finish), gouge(&m, &flat, 0.5, &c.rough));
    println!("into the model {into:.4}, against the height map {g:.4}, roughing {gr:.4}");
    assert!(g < 0.02 && gr < 0.02);
    // only the middle of the dome and the cone stand in the circles: roughing has less to do
    let len = |segs: &[Segment]| cutting(segs).len();
    assert!(len(&c.rough) < len(&open.rough) / 2 && !c.rough.is_empty());
    // a ring inside a ring is a hole: the tool stays out of it
    let holed = within(&m, &[ring(26.0, 26.0, 15.0), ring(26.0, 26.0, 5.0)]);
    let c = cut(&holed, &[]).unwrap();
    assert!(cutting(&c.finish).iter().all(|p| { let d = (p[0] - 26.0).hypot(p[1] - 26.0); d >= 5.0 - 1e-6 && d <= 15.0 + 1e-6 }));
    // a negative inset lets the axis past the line
    let out = allowed(&m, &[ring(26.0, 26.0, 10.0)], -2.0);
    let at = |x: f64, y: f64| out[(y / m.cell).round() as usize * m.nx + (x / m.cell).round() as usize];
    assert!(at(26.0, 26.0) && at(37.9, 26.0) && !at(38.1, 26.0));
    // a boundary off the model leaves nothing to carve
    let none = within(&m, &[ring(200.0, 200.0, 5.0)]);
    assert!(cut(&none, &[ring(200.0, 200.0, 5.0)]).err().unwrap().contains("nowhere to go"));
}

#[test]
fn a_mesh_handed_over_in_pages_is_the_same_mesh() {
    let whole = serde_json::json!({"positions": [[0, 0, 0], [1, 0, 1], [1, 1, 2], [0, 1, 3]], "triangles": [[0, 1, 2], [0, 2, 3]]});
    let pages = [
        serde_json::json!({"positions": [[0, 0, 0], [1, 0, 1], [1, 1, 2]], "triangles": [[0, 1, 2]], "triangle_count": 2, "next": 1}),
        serde_json::json!({"positions": [[0, 0, 0], [1, 1, 2], [0, 1, 3]], "triangles": [[0, 1, 2]], "triangle_count": 2, "next": null}),
    ];
    let corners = |m: &Mesh| -> Vec<[[f64; 3]; 3]> { m.triangles.iter().map(|t| t.map(|i| m.positions[i as usize])).collect() };
    let one = Mesh::from_json(&whole, 0.0).unwrap();
    let mut got = Mesh { positions: Vec::new(), triangles: Vec::new(), tolerance: 0.0 };
    for p in &pages {
        got.add(p).unwrap();
    }
    assert_eq!(corners(&got), corners(&one));
    // a page names its own points only
    assert!(got.add(&serde_json::json!({"positions": [[0, 0, 0]], "triangles": [[0, 1, 2]]})).is_err());
}

/// The app's `model.mesh` with `first`, as tangency-labs/solidcraft#30616 has it: triangles
/// from `first` on, with points of their own, until the next would pass either limit.
fn page(m: &Mesh, first: usize) -> serde_json::Value {
    let (mut positions, mut triangles, mut shared) = (Vec::new(), Vec::new(), std::collections::HashMap::new());
    for t in m.triangles.iter().skip(first).take(16384) {
        let points = t.map(|i| m.positions[i as usize]);
        let keys = points.map(|p| p.map(f64::to_bits));
        let mut new: Vec<[u64; 3]> = keys.iter().copied().filter(|k| !shared.contains_key(k)).collect();
        new.sort();
        new.dedup();
        if positions.len() + new.len() > 8192 {
            break;
        }
        triangles.push([0, 1, 2].map(|k| *shared.entry(keys[k]).or_insert_with(|| { positions.push(points[k]); positions.len() - 1 })));
    }
    let end = first + triangles.len();
    serde_json::json!({"triangle_count": m.triangles.len(), "next": (end < m.triangles.len()).then_some(end), "body": "m", "component": 0, "frame": "component-local-mm", "positions": positions, "triangles": triangles})
}

#[test]
fn a_detailed_mesh_is_read_in_pages_whole_and_the_same() {
    let m = model(); // 133,120 triangles
    let corners = |m: &Mesh| -> Vec<[[f64; 3]; 3]> { m.triangles.iter().map(|t| t.map(|i| m.positions[i as usize])).collect() };
    let mut replies = 0;
    let got = Mesh::from_pages(m.triangles.len(), 200, |first| { replies += 1; let v = page(&m, first as usize); assert!(v.to_string().len() < 1 << 20); Ok::<_, ()>(v) }).unwrap().unwrap();
    assert!(replies > 8 && corners(&got) == corners(&m), "{replies} replies");
    let (a, b) = (height_map(&got, 0.1, 0.0, 0.0).unwrap(), height_map(&m, 0.1, 0.0, 0.0).unwrap());
    assert!(a.h == b.h && a.top == b.top);
    // too many replies: it says how many triangles would do, after the first one
    let mut replies = 0;
    let few = Mesh::from_pages(m.triangles.len(), 5, |first| { replies += 1; Ok::<_, ()>(page(&m, first as usize)) }).unwrap();
    assert!(matches!(few, Err(PagesError::TooMany(n)) if n > 40_000 && n < m.triangles.len()) && replies == 1);
    // a refusal comes through, and a mesh that is not all there is not carved
    assert_eq!(Mesh::from_pages(9, 200, |_| Err::<serde_json::Value, _>("refused")).err(), Some("refused"));
    assert!(matches!(Mesh::from_pages(m.triangles.len() + 1, 200, |first| Ok::<_, ()>(page(&m, first as usize))).unwrap(), Err(PagesError::Bad(_))));
}

/// How far a tapered ball nose with its tip at p cuts into the true surface, as `ball_into`.
/// Its shape is worked out here from the balls that fit inside it.
fn tapered_into(p: [f64; 3], profile: &[(f64, f64)]) -> f64 {
    let mut worst = f64::NEG_INFINITY;
    for (rho, lift) in profile {
        for k in 0..24 {
            let (s, c) = (k as f64 * std::f64::consts::TAU / 24.0).sin_cos();
            worst = worst.max(surface(p[0] + rho * c, p[1] + rho * s) - (p[2] + TOP + lift));
        }
    }
    worst
}

#[test]
fn a_tapered_ball_nose_follows_the_surface_and_gets_further_into_its_corners() {
    use router_cam_core::sim::Taper;
    let (tip, side) = (0.5, 5.0f64);
    let m = height_map(&model(), 0.1, 0.0, 0.0).unwrap();
    let thin = Cut { diameter: 6.35, ball: true, taper: Some(Taper { tip, side }), stepover: 0.3, stepdown: 1.0 };
    let mill = Cut { diameter: 6.0, ball: false, taper: None, stepover: 0.4, stepdown: 2.5 };
    let c = carve(&m, &thin, &mill, 0.5, false).unwrap();
    // the stepover and the ridges are those of its ball, 1 mm across
    assert!((c.pass - 0.3).abs() < 1e-9 && (c.scallop - 0.023).abs() < 0.001, "{} {}", c.pass, c.scallop);
    assert!(!c.rough.is_empty() && (c.deepest - 8.0).abs() < 0.01);
    let grow = side.to_radians().sin();
    let profile: Vec<(f64, f64)> = (0..=32)
        .map(|k| k as f64 * 0.1)
        .map(|rho| (rho, (0..40_000).map(|k| k as f64 * 0.001).map(|up| (tip + up, tip + up * grow)).filter(|(_, r)| *r >= rho).map(|(at, r)| at - (r * r - rho * rho).sqrt()).fold(f64::MAX, f64::min)))
        .collect();
    let pts = cutting(&c.finish);
    let into = pts.iter().step_by(101).map(|p| tapered_into(*p, &profile)).fold(f64::NEG_INFINITY, f64::max);
    assert!(into < 0.02, "it cuts {into} mm into the model");
    assert!(gouge(&m, &thin, 0.0, &c.finish) < 0.02);
    // where the dome stands on the block: 24 mm from its middle, along a line that meets nothing else
    let lowest = |segs: &[Segment], near: f64| cutting(segs).iter().filter(|p| (p[0] - 26.0).hypot(p[1] - 26.0) < 24.0 + near && p[1] > 40.0).map(|p| p[2]).fold(f64::MAX, f64::min);
    let ball = Cut { diameter: 6.35, ball: true, taper: None, stepover: 0.05, stepdown: 2.0 };
    let fat = carve(&m, &ball, &mill, 0.5, false).unwrap();
    let (a, b) = (lowest(&c.finish, 0.5), lowest(&fat.finish, 0.5));
    assert!(a < -7.95 && b > a + 0.2, "beside the dome the tapered one gets to {a}, a ball as wide as it is to {b}");
}

#[test]
fn a_tip_finer_than_the_grid_is_refused() {
    use router_cam_core::sim::Taper;
    let m = height_map(&model(), 0.3, 0.0, 0.0).unwrap();
    let thin = Cut { diameter: 3.175, ball: true, taper: Some(Taper { tip: 0.25, side: 5.0 }), stepover: 0.1, stepdown: 1.0 };
    assert!(carve(&m, &thin, &thin, 0.5, false).err().unwrap().contains("a ball tip of 0.25 mm radius is too fine for a model this large"));
}

/// A sphere of radius `r` about `c` as triangles, `n` bands from pole to pole.
fn sphere(r: f64, c: [f64; 3], n: usize) -> Mesh {
    let (mut positions, mut triangles, m) = (Vec::new(), Vec::new(), 2 * n);
    for i in 0..=n {
        let th = std::f64::consts::PI * i as f64 / n as f64;
        for j in 0..m {
            let ph = 2.0 * std::f64::consts::PI * j as f64 / m as f64;
            positions.push([c[0] + r * th.sin() * ph.cos(), c[1] + r * th.sin() * ph.sin(), c[2] + r * th.cos()]);
        }
    }
    for i in 0..n {
        for j in 0..m {
            let (a, b) = ((i * m + j) as u32, (i * m + (j + 1) % m) as u32);
            triangles.push([a, b, b + m as u32]);
            triangles.push([a, b + m as u32, a + m as u32]);
        }
    }
    // the triangles lie inside the sphere by up to its sag between bands
    Mesh { positions, triangles, tolerance: r * (1.0 - (std::f64::consts::PI / n as f64 / 2.0).cos()) }
}

/// The finish on a ball's steep sides: a ball nose's tip set down on a sphere has an exact height
/// (its centre is the two radii from the sphere's), so how far it stands off, or cuts in, is
/// known at every point, by the slope where it touches. Returns, by slope band of 10 degrees,
/// the most it stands off and the most it cuts in.
fn on_a_sphere(cell: f64, r: f64, base: Option<f64>) -> Vec<(f64, f64)> {
    let (s, c) = (20.0, [30.0, 30.0, 0.0]);
    let mut mesh = sphere(s, c, 240);
    if let Some(z) = base {
        // a flat base the ball stands up out of, `z` above its middle
        let k = mesh.positions.len() as u32;
        mesh.positions.extend([[0.0, 0.0, z], [60.0, 0.0, z], [60.0, 60.0, z], [0.0, 60.0, z]]);
        mesh.triangles.extend([[k, k + 1, k + 2], [k, k + 2, k + 3]]);
    }
    let floor = base.map_or(19.0, |z| s - z);
    let m = height_map(&mesh, cell, floor, 0.0).unwrap();
    let ball = Cut { diameter: 2.0 * r, ball: true, taper: None, stepover: 0.1, stepdown: 40.0 };
    let k = carve(&m, &ball, &ball, 0.5, false).unwrap();
    let mut bands = vec![(0.0f64, f64::NEG_INFINITY); 9];
    for p in cutting(&k.finish) {
        let d = (p[0] - c[0]).hypot(p[1] - c[1]);
        if d >= s + r {
            continue;
        }
        let exact = c[2] - s + ((s + r) * (s + r) - d * d).sqrt() - r; // from the sphere's top
        let slope = (d / (s + r)).asin().to_degrees();
        // only where it touches the sphere above the floor, 19 mm down
        if (s + r) * slope.to_radians().cos() - r < s - floor + 0.5 {
            continue;
        }
        let b = &mut bands[((slope / 10.0) as usize).min(8)];
        b.0 = b.0.max(p[2] - exact);
        b.1 = b.1.max(exact - p[2]);
    }
    bands
}

#[test]
fn a_ball_follows_a_steep_surface_closely() {
    // (a surface taken as the highest within a grid step stood 0.34 mm off at 50 to 60 degrees on
    // the fine grid, and 1 mm on the coarse one)
    for base in [None, Some(1.0)] {
        for (cell, r) in [(0.1, 3.0), (0.1, 0.5), (0.3, 3.0)] {
            let bands = on_a_sphere(cell, r, base);
            for (k, (off, into)) in bands.iter().enumerate() {
                let says = format!("{base:?} grid {cell} R{r} at {}-{} degrees: {off:.3} off, {into:.3} in", k * 10, k * 10 + 10);
                if k < 7 {
                    assert!(*off < 0.03 && *into < 0.02, "{says}");
                } else if k < 8 {
                    // where the side meets the floor, the coarse grid holds off it a little
                    assert!(*off < 0.3 && *into < 0.02, "{says}");
                } else {
                    // nearly straight up, a fine ball's straight moves between grid points cut in a little
                    assert!(*into < 0.08, "{says}");
                }
            }
        }
    }
}
