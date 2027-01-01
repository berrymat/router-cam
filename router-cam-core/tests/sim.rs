use router_cam_core::gcode::{Op, ToolSpec};
use router_cam_core::path::{Kind, Move, Segment};
use router_cam_core::sim::{picture, simulate, End, Stock};

fn op(d: f64, v_angle: Option<f64>, ball: bool, segments: Vec<Segment>) -> Op {
    Op { name: "cut".into(), detail: String::new(), tool: ToolSpec { number: 1, name: "tool".into(), diameter: d, rpm: 18000, feed: 1000.0, plunge: 500.0, v_angle, ball, taper: None, corner: 0.0, round: 0.0 }, segments }
}

fn seg(approach_z: f64, pts: &[[f64; 3]]) -> Segment {
    let moves = pts.iter().enumerate().map(|(i, p)| Move { x: p[0], y: p[1], z: p[2], kind: if i == 0 { Kind::Plunge } else { Kind::Feed } }).collect();
    Segment { approach_z, moves, link: false }
}

fn at(s: &Stock, x: f64, y: f64) -> f64 {
    let (i, j) = (((x - s.x0) / s.cell) as usize, ((y - s.y0) / s.cell) as usize);
    s.h[j * s.nx + i] as f64
}

const RECT: [f64; 4] = [0.0, 0.0, 60.0, 40.0];

#[test]
fn an_end_mill_leaves_a_flat_slot_of_its_own_width() {
    // a 6 mm end mill, 3 mm deep, from X10 to X50 along Y20
    let s = simulate(&[op(6.0, None, false, vec![seg(2.0, &[[10.0, 20.0, -3.0], [50.0, 20.0, -3.0]])])], RECT, 18.0, 240_000);
    assert!((s.stock.cell - 0.1).abs() < 1e-9 && s.stock.nx == 600 && s.stock.ny == 400);
    assert_eq!(at(&s.stock, 30.05, 20.05), -3.0);
    assert_eq!(at(&s.stock, 30.05, 22.85), -3.0, "inside the slot's edge");
    assert_eq!(at(&s.stock, 30.05, 23.15), 0.0, "outside it");
    assert_eq!(at(&s.stock, 52.85, 20.05), -3.0, "the round end");
    assert_eq!(at(&s.stock, 52.25, 22.25), 0.0, "outside the round end's corner");
    // wood removed: the slot's area (a 40 x 6 rectangle and a 6 mm circle) times its depth
    let volume = (40.0 * 6.0 + std::f64::consts::PI * 9.0) * 3.0 / 1000.0;
    assert!((s.removed_cm3 - volume).abs() < 0.005 * volume, "{} against {volume}", s.removed_cm3);
    assert!((s.deepest - 3.0).abs() < 1e-6 && s.through_cm2 == 0.0 && s.crashes.is_empty());
    // a cut below the stock's bottom counts as through, to the thickness and no more
    let s = simulate(&[op(6.0, None, false, vec![seg(2.0, &[[10.0, 20.0, -18.3], [50.0, 20.0, -18.3]])])], RECT, 18.0, 240_000);
    assert!((s.deepest - 18.0).abs() < 1e-6);
    assert!((s.through_cm2 - (40.0 * 6.0 + std::f64::consts::PI * 9.0) / 100.0).abs() < 0.02, "{}", s.through_cm2);
}

#[test]
fn a_ball_and_a_v_bit_leave_their_own_shapes() {
    // a 6 mm ball pushed straight down 2 mm: part of a sphere
    let s = simulate(&[op(6.0, None, true, vec![seg(2.0, &[[30.0, 20.0, -2.0]])])], RECT, 18.0, 240_000);
    for (dx, dy) in [(0.05, 0.05), (1.05, 0.55), (2.05, 0.05), (0.55, 2.45)] {
        let rho2: f64 = dx * dx + dy * dy;
        let want = (-2.0 + 3.0 - (9.0 - rho2).sqrt()).min(0.0);
        assert!((at(&s.stock, 30.0 + dx, 20.0 + dy) - want).abs() < 1e-5, "{dx} {dy}");
    }
    assert_eq!(at(&s.stock, 32.95, 20.05), 0.0, "the ball's side is above the wood there");
    // a 90 degree V-bit 2 mm deep along Y20: a groove 4 mm wide with 45 degree sides
    let s = simulate(&[op(12.7, Some(90.0), false, vec![seg(2.0, &[[10.0, 20.0, -2.0], [50.0, 20.0, -2.0]])])], RECT, 18.0, 240_000);
    for off in [0.05, 0.55, 1.25, 1.95] {
        assert!((at(&s.stock, 30.05, 20.0 + off) - (-2.0 + off)).abs() < 1e-5, "{off}");
        assert!((at(&s.stock, 30.05, 20.0 - off) - (-2.0 + off)).abs() < 1e-5, "-{off}");
    }
    assert_eq!(at(&s.stock, 30.05, 22.05), 0.0);
    let volume = (0.5 * 4.0 * 2.0 * 40.0 + std::f64::consts::PI * 4.0 * 2.0 / 3.0) / 1000.0; // the groove and a cone's worth at its ends
    assert!((s.removed_cm3 - volume).abs() < 0.01 * volume, "{} against {volume}", s.removed_cm3);
}

#[test]
fn a_sloping_cut_is_the_same_as_many_small_steps() {
    // a ball and a V-bit ramped from the surface down to 4 mm over 30 mm, against the same
    // move taken in 3000 steps with the tool set down at each
    for (v, ball) in [(None, true), (Some(60.0), false), (None, false)] {
        let (p, q) = ([12.0, 9.0, 0.0], [41.0, 17.0, -4.0]);
        let one = simulate(&[op(6.0, v, ball, vec![seg(2.0, &[p, q])])], RECT, 18.0, 60_000);
        let steps: Vec<Segment> = (0..=3000).map(|k| {
            let t = k as f64 / 3000.0;
            seg(2.0, &[[p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]), p[2] + t * (q[2] - p[2])]])
        }).collect();
        let many = simulate(&[op(6.0, v, ball, steps)], RECT, 18.0, 60_000);
        let worst = one.stock.h.iter().zip(&many.stock.h).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 0.01, "{v:?} {ball}: {worst}");
    }
}

#[test]
fn a_rapid_into_uncut_wood_is_found() {
    // down fast to 3 mm below the top where nothing is cut yet
    let s = simulate(&[op(6.0, None, false, vec![seg(-3.0, &[[30.0, 20.0, -5.0], [40.0, 20.0, -5.0]])])], RECT, 18.0, 240_000);
    assert_eq!(s.crashes.len(), 1);
    assert!((s.crashes[0].into - 3.0).abs() < 1e-6 && s.crashes[0].at == [30.0, 20.0, -3.0]);
    // the same after a cut has cleared the place to that depth: nothing to report
    let first = seg(2.0, &[[30.0, 20.0, -3.0], [40.0, 20.0, -3.0]]);
    let s = simulate(&[op(6.0, None, false, vec![first.clone(), seg(-3.0, &[[30.0, 20.0, -5.0], [40.0, 20.0, -5.0]])])], RECT, 18.0, 240_000);
    assert!(s.crashes.is_empty(), "{:?}", s.crashes);
    // but not when the tool that comes down is wider than what was cleared
    let s = simulate(&[op(6.0, None, false, vec![first]), op(10.0, None, false, vec![seg(-3.0, &[[30.0, 20.0, -5.0]])])], RECT, 18.0, 240_000);
    assert_eq!(s.crashes.len(), 1);
    // a rapid move inside a cut (a drill's retract and return) is held to what is cut
    let peck = Segment { approach_z: 2.0, link: false, moves: vec![
        Move { x: 20.0, y: 20.0, z: -4.0, kind: Kind::Plunge }, Move { x: 20.0, y: 20.0, z: 2.0, kind: Kind::Rapid },
        Move { x: 20.0, y: 20.0, z: -3.5, kind: Kind::Rapid }, Move { x: 20.0, y: 20.0, z: -8.0, kind: Kind::Plunge }] };
    assert!(simulate(&[op(6.0, None, false, vec![peck.clone()])], RECT, 18.0, 240_000).crashes.is_empty());
    let mut bad = peck;
    bad.moves[2].z = -5.0;
    assert_eq!(simulate(&[op(6.0, None, false, vec![bad])], RECT, 18.0, 240_000).crashes.len(), 1);
}

#[test]
fn the_picture_is_a_png_of_the_board() {
    let s = simulate(&[op(6.0, None, false, vec![seg(2.0, &[[10.0, 20.0, -18.0], [50.0, 20.0, -18.0]])]), op(12.7, Some(90.0), false, vec![seg(2.0, &[[10.0, 30.0, -2.0], [50.0, 30.0, -2.0]])])], RECT, 18.0, 240_000);
    let png = picture(&s.stock, 60_000);
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    // 600 x 400 cells shown two to a pixel
    assert_eq!(&png[16..24], &[0, 0, 1, 44, 0, 0, 0, 200]);
    assert!(png.len() < 300 * 200 + 2000);
    std::fs::write(std::env::temp_dir().join("router-cam-sim-test.png"), &png).unwrap();
    // within the budget it is shown cell for pixel, and stays under the 1 MiB a plugin may write
    let whole = picture(&s.stock, 1_000_000);
    assert_eq!(&whole[16..24], &[0, 0, 2, 88, 0, 0, 1, 144]);
    assert!(picture(&Stock::new([0.0, 0.0, 1244.0, 838.0], 18.0, 900_000), 1_000_000).len() < 1_048_576);
    // a big stock is simulated on a coarser grid, within the cell budget
    let big = Stock::new([0.0, 0.0, 1244.0, 838.0], 18.0, 900_000);
    assert!(big.nx * big.ny <= 905_000 && big.cell > 1.0);
    assert_eq!(End::Vee(1.0), End::Vee(1.0));
}

/// How high a tapered ball nose's surface is above its tip, `rho` from the axis, worked out
/// another way than the code does: as the lowest of all the balls that fit inside the tool,
/// the tip's and the ever larger ones up the cone.
fn tapered(tip: f64, side: f64, rho: f64) -> f64 {
    let grow = side.to_radians().sin();
    (0..60_000)
        .map(|k| k as f64 * 0.001)
        .map(|up| (tip + up, tip + up * grow))
        .filter(|(_, r)| *r >= rho)
        .map(|(centre, r)| centre - (r * r - rho * rho).sqrt())
        .fold(f64::MAX, f64::min)
}

#[test]
fn a_tapered_ball_nose_is_a_ball_and_then_a_cone() {
    use router_cam_core::sim::Taper;
    for (tip, side) in [(0.25, 5.12), (1.0, 3.8), (0.5, 15.0)] {
        let end = Taper { tip, side }.end();
        for rho in [0.0, 0.1, 0.24, 0.3, 0.5, 0.9, 1.2, 2.0] {
            let (got, want) = (end.lift(rho * rho, 3.0), tapered(tip, side, rho));
            assert!((got - want).abs() < 2e-3, "R{tip}, {side} degrees, {rho} out: {got}, not {want}");
            // and the other way round: that high above the tip the tool is that wide
            assert!((end.reach(got, 3.0) - rho).abs() < 1e-6, "{}", end.reach(got, 3.0));
        }
        assert_eq!(end.reach(100.0, 3.0), 3.0, "never wider than the tool");
    }
    // a groove 4 mm deep cut with it has its shape, and is wider at the top than the ball
    let taper = Taper { tip: 0.5, side: 5.0 };
    let mut cut = op(6.0, None, true, vec![seg(2.0, &[[10.0, 20.0, -4.0], [50.0, 20.0, -4.0]])]);
    cut.tool.taper = Some(taper);
    let s = simulate(&[cut], RECT, 18.0, 240_000);
    for off in [0.05, 0.35, 0.55, 0.65, 0.75] {
        let want = (-4.0 + tapered(0.5, 5.0, off)).min(0.0);
        assert!((at(&s.stock, 30.05, 20.0 + off) - want).abs() < 0.02, "{off}: {} not {want}", at(&s.stock, 30.05, 20.0 + off));
    }
    assert_eq!(at(&s.stock, 30.05, 20.95), 0.0);
}

#[test]
fn a_bowl_bit_leaves_a_flat_floor_rounded_up_to_the_wall() {
    // 12 mm across with R3 corners, along Y20
    let bowl = |z: f64| {
        let mut o = op(12.0, None, false, vec![seg(2.0, &[[10.0, 20.0, z], [50.0, 20.0, z]])]);
        o.tool.corner = 3.0;
        assert_eq!(End::of(&o), End::Bowl { flat: 3.0, round: 3.0 });
        simulate(&[o], RECT, 18.0, 240_000)
    };
    let s = bowl(-5.0);
    for (off, want) in [(0.05, -5.0), (2.95, -5.0), (4.55, -5.0 + 3.0 - (9.0f64 - 1.55 * 1.55).sqrt()), (5.95, -5.0 + 3.0 - (9.0f64 - 2.95 * 2.95).sqrt()), (6.05, 0.0)] {
        assert!((at(&s.stock, 30.05, 20.0 + off) - want).abs() < 0.002, "{off}: {} {want}", at(&s.stock, 30.05, 20.0 + off));
        assert!((at(&s.stock, 30.05, 20.0 - off) - want).abs() < 0.002, "-{off}");
    }
    // 1 mm deep, its sides are still curving where they leave the wood: 2.236 mm out from the flat
    let s = bowl(-1.0);
    assert!(at(&s.stock, 30.05, 25.15) < 0.0 && at(&s.stock, 30.05, 25.25) == 0.0);
}

#[test]
fn a_roundover_bit_leaves_a_quarter_circle() {
    // R4 round a flat tip 4 mm across, along Y20; and one with no flat at all
    for (d, tip) in [(12.0, 2.0f64), (8.0, 0.0)] {
        let mut o = op(d, None, false, vec![seg(2.0, &[[10.0, 20.0, -4.0], [50.0, 20.0, -4.0]])]);
        o.tool.round = 4.0;
        assert_eq!(End::of(&o), End::Over { tip, round: 4.0 });
        let s = simulate(&[o], RECT, 18.0, 240_000);
        for k in 0..40 {
            // `e` in from the edge, on both sides of the cut
            let e = 0.05 + k as f64 * 0.1;
            let want = -4.0 + (16.0 - (4.0 - e) * (4.0 - e)).sqrt();
            for y in [20.0 + tip + e, 20.0 - tip - e] {
                assert!((at(&s.stock, 30.05, y) - want).abs() < 0.002, "{d} {e}: {} {want}", at(&s.stock, 30.05, y));
            }
        }
        assert_eq!(at(&s.stock, 30.05, 20.0 + tip + 4.05), 0.0);
        if tip > 0.0 {
            assert_eq!(at(&s.stock, 30.05, 20.0 + tip - 0.05), -4.0);
        }
    }
}
