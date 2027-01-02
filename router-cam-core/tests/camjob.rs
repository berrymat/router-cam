use std::collections::HashMap;

use router_cam_core::relief::Mesh;
use router_cam_core::camjob::{bodies_needed, build_with, importable, mesh_in_full, add_from_library, machine_of, quick, stop_when, STOPPED, library_numbers, library_state, library_with, library_without, new_job, apply, build, default_job, normalise, sketches_needed, summary};
use serde_json::{json, Value};

fn sketches() -> HashMap<String, Value> {
    let mut m = HashMap::new();
    m.insert("PlateProfile".to_string(), serde_json::from_str(include_str!("plate-sketch.json")).unwrap());
    m.insert("Island".to_string(), serde_json::from_str(include_str!("island-sketch.json")).unwrap());
    m
}

/// The job the Python reference tests use: drill, pocket, a bore with a second tool, cut out.
fn plate_job() -> Value {
    let mut job = default_job();
    let s = Some("PlateProfile");
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175, "feed": 1200, "plunge": 400, "stepdown": 1.5}), s).unwrap();
    apply(&mut job, "drill", &json!({"name": "holes", "diameter": 6}), s).unwrap();
    apply(&mut job, "pocket", &json!({"name": "pocket", "depth": 6}), s).unwrap();
    apply(&mut job, "profile", &json!({"name": "bore", "shapes": "round holes", "diameter": 30, "tool": 2, "tabs": 3, "tab_width": 4}), s).unwrap();
    apply(&mut job, "profile", &json!({"name": "cut out"}), s).unwrap();
    job
}

#[test]
fn a_new_job_has_stock_and_one_tool() {
    let job = normalise(&Value::Null);
    assert_eq!(job["stock"]["thickness"], 18.0);
    assert_eq!(job["tools"].as_array().unwrap().len(), 1);
    assert!(job["ops"].as_array().unwrap().is_empty());
    assert!(build(&job, &sketches(), "x").err().unwrap().contains("no operations"));
}

#[test]
fn adding_fills_defaults_and_ids() {
    let job = plate_job();
    let ops = job["ops"].as_array().unwrap();
    assert_eq!(ops.iter().map(|o| o["id"].as_str().unwrap()).collect::<Vec<_>>(), ["op1", "op2", "op3", "op4"]);
    assert_eq!(ops[0]["through"], true); // drill
    assert_eq!(ops[1]["through"], false); // pocket
    assert_eq!(ops[3]["shapes"], "outlines");
    assert_eq!(ops[3]["tabs"], 4);
    assert_eq!(ops[3]["sketch"], "PlateProfile");
    assert_eq!(job["tools"][1]["id"], "t2");
    assert_eq!(sketches_needed(&job), ["PlateProfile"]);
}

#[test]
fn editing_keeps_what_the_form_did_not_send() {
    let mut job = plate_job();
    apply(&mut job, "pocket", &json!({"id": "op2", "depth": 4}), None).unwrap();
    assert_eq!(job["ops"][1]["depth"], 4.0);
    assert_eq!(job["ops"][1]["name"], "pocket");
    assert_eq!(job["ops"].as_array().unwrap().len(), 4);
    // renumbering a tool carries its operations with it
    apply(&mut job, "tool", &json!({"id": "t2", "number": 5}), None).unwrap();
    assert_eq!(job["ops"][2]["tool"], 5);
    assert_eq!(job["tools"][1]["diameter"], 3.175);
}

#[test]
fn refusals_say_what_to_do() {
    let mut job = plate_job();
    let s = Some("PlateProfile");
    let err = |job: &mut Value, entry: &str, p: Value| apply(job, entry, &p, s).unwrap_err();
    assert!(err(&mut job, "profile", json!({"tool": 9})).contains("no tool 9"));
    assert!(err(&mut job, "drill", json!({"shapes": "outlines"})).contains("round holes"));
    assert!(err(&mut job, "pocket", json!({"depth": 30})).contains("Cut through"));
    assert!(err(&mut job, "tool", json!({"number": 1})).contains("already exists"));
    assert!(err(&mut job, "remove_tool", json!({"row": "t1"})).contains("used by an operation"));
    assert!(err(&mut job, "remove_op", json!({"row": null})).contains("select an operation"));
    assert!(err(&mut job, "remove_op", json!({"row": "t1"})).contains("select an operation"));
    assert!(err(&mut job, "pocket", json!({"id": "op1"})).contains("not a pocket"));
    assert!(err(&mut job, "setup", json!({"file": "../x.nc"})).contains("plain name"));
    assert!(err(&mut job, "setup", json!({"overcut": 5})).contains("overcut"));
    assert!(apply(&mut default_job(), "profile", &json!({}), None).unwrap_err().contains("no sketch"));
    assert_eq!(job, plate_job(), "a refused change leaves the job as it was");
}

#[test]
fn remove_and_reorder() {
    let mut job = plate_job();
    apply(&mut job, "move_up", &json!({"row": "op4"}), None).unwrap();
    apply(&mut job, "move_down", &json!({"row": "op1"}), None).unwrap();
    let order = |job: &Value| job["ops"].as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(order(&job), ["op2", "op1", "op4", "op3"]);
    apply(&mut job, "remove_op", &json!({"row": "op4"}), None).unwrap();
    assert_eq!(order(&job), ["op2", "op1", "op3"]);
    apply(&mut job, "profile", &json!({}), Some("PlateProfile")).unwrap();
    assert_eq!(job["ops"][3]["id"], "op5", "a removed id is not reused");
}

#[test]
fn the_plate_job_builds_checked_gcode_with_a_tool_change() {
    let b = build(&plate_job(), &sketches(), "plate").unwrap();
    if let Ok(path) = std::env::var("ROUTER_CAM_DUMP") {
        std::fs::write(&path, &b.program.text).unwrap(); // to check it with other tools
        std::fs::write(path.replace(".nc", ".svg"), &b.picture).unwrap();
    }
    // the picture: one legend row per operation, the origin, every outline, and well-formed
    let pic = &b.picture;
    assert_eq!(b.picture_file(), "part.svg");
    assert!(pic.starts_with("<svg ") && pic.trim_end().ends_with("</svg>"));
    for row in ["1. holes (drill, through; tool 1: 6 mm end mill)", "2. pocket (pocket, to 6 mm;", "3. bore (profile, through; tool 2: 3.175 mm end mill)", "4. cut out (profile, through;"] {
        assert!(pic.contains(row), "{row}");
    }
    assert!(pic.contains("X0 Y0") && pic.contains("Warning: tool 1 is loaded more than once"));
    assert_eq!(pic.matches("<polygon").count(), 7, "outline, pocket, bore and four holes");
    assert_eq!(pic.matches('<').count(), pic.matches('>').count());
    // tabs show: the cut-out is drawn in more than one shade, the deepest last
    let shades: std::collections::BTreeSet<&str> = pic.lines().filter(|l| l.contains("stroke=\"#") && l.contains("stroke-width=\"3")).filter_map(|l| l.split("stroke=\"").nth(1)).map(|c| &c[..7]).collect();
    assert!(shades.len() >= 3, "{shades:?}");
    assert!(!pic.contains("NaN") && !pic.contains("inf"));
    let lines: Vec<&str> = b.program.text.lines().collect();
    // the shape of RealTime CNC's own Vectric post-processor
    assert_eq!(lines[0], "%");
    let head = lines.iter().position(|l| *l == "G17 G21 G90").unwrap();
    assert!(lines[1..head].iter().all(|l| l.starts_with('(')), "only comments before the first code");
    assert_eq!(lines[head + 1], "G53 G0 Z0");
    assert_eq!(&lines[lines.len() - 4..], ["M5", "G53 G0 Z0", "M2", "%"]);
    assert!(!lines.iter().any(|l| !l.starts_with('(') && l.contains('T') && l.contains("M6")), "T and M6 never share a line");
    assert_eq!(b.program.text.matches("\r\n").count(), b.program.text.matches('\n').count(), "every line ends CR LF");
    assert!(!b.program.text.contains("-0.000"));
    // the round bore and the rounded corners are arcs, each with its centre
    let arcs: Vec<&&str> = lines.iter().filter(|l| l.starts_with("G2 ") || l.starts_with("G3 ")).collect();
    assert!(arcs.len() > 20, "{} arcs", arcs.len());
    assert!(arcs.iter().all(|l| l.contains(" X") && l.contains(" Y") && l.contains(" I") && l.contains(" J") && !l.contains('Z')));
    let changes: Vec<usize> = (0..lines.len()).filter(|&i| lines[i] == "M6").collect();
    assert_eq!(changes.iter().map(|&i| lines[i - 1]).collect::<Vec<_>>(), ["T1", "T2", "T1"]);
    for &i in &changes[1..] {
        assert_eq!(lines[i - 4], "M5", "spindle stopped before the change");
        assert_eq!(lines[i - 3], "G53 G0 Z0");
        assert_eq!(lines[i + 1], "G0 Z10.000");
        assert!(lines[i + 2].starts_with("M3 S"));
    }
    assert_eq!(b.program.tool_changes, 2);
    assert!(b.program.text.contains("M3 S18000"));
    assert!(b.program.text.contains("Z-18.300") && b.program.text.contains("Z-6.000"));
    assert!(b.program.text.contains("F1200") && b.program.text.contains("F2500"));
    assert_eq!(b.file, "part.nc");
    // one file per tool by default: three runs of operations, each a whole checked program
    assert_eq!(b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["part-1-T1.nc", "part-2-T2.nc", "part-3-T1.nc"]);
    for (name, text) in &b.files {
        let l: Vec<&str> = text.lines().collect();
        assert_eq!((l[0], l[l.len() - 2], l[l.len() - 1]), ("%", "M2", "%"), "{name}");
        assert_eq!(l.iter().filter(|x| **x == "M6").count(), 1, "{name}: one tool, no change inside");
        assert!(text.contains("zero Z on the stock"));
    }
    assert!(b.files[1].1.contains("(Operation: bore)") && !b.files[1].1.contains("(Operation: cut out)"));
    assert!(b.picture.contains("G-code: part-1-T1.nc, then part-2-T2.nc, then part-3-T1.nc"));
    // in one file when asked: for a controller with Manual tool change switched on
    let mut whole = plate_job();
    apply(&mut whole, "setup", &json!({"split_tools": false, "file": "plate.ngc"}), None).unwrap();
    let w = build(&whole, &sketches(), "plate").unwrap();
    assert_eq!(w.files.len(), 1);
    assert_eq!(w.files[0].0, "plate.ngc");
    assert_eq!(w.files[0].1, w.program.text);
    assert_eq!(w.picture_file(), "plate.svg");
    assert_eq!(b.warnings.len(), 1, "{:?}", b.warnings);
    assert!(b.warnings[0].contains("tool 1 is loaded more than once"));
    let mut tidy = plate_job();
    apply(&mut tidy, "move_down", &json!({"row": "op3"}), None).unwrap(); // bore last: one change
    let b2 = build(&tidy, &sketches(), "plate").unwrap();
    assert!(b2.warnings.is_empty(), "{:?}", b2.warnings);
    assert_eq!(b2.program.tool_changes, 1);
    let s = summary(&b);
    assert_eq!(s["Safety check"], "passed");
    assert_eq!(s["Tool changes"], "2");
    assert!(b.program.minutes > 1.0 && b.program.minutes < 30.0);
}

#[test]
fn build_refuses_what_cannot_be_cut() {
    let s = Some("PlateProfile");
    let mut job = default_job();
    apply(&mut job, "drill", &json!({"diameter": 7}), s).unwrap();
    assert!(build(&job, &sketches(), "x").err().unwrap().contains("no round holes"));

    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 8}), s).unwrap();
    apply(&mut job, "drill", &json!({"diameter": 6, "tool": 2}), s).unwrap();
    assert!(build(&job, &sketches(), "x").err().unwrap().contains("bigger than"));

    let mut job = default_job();
    apply(&mut job, "profile", &json!({"sketch": "Missing"}), s).unwrap();
    assert!(build(&job, &sketches(), "x").err().unwrap().contains("no sketch named Missing"));

    // an untabbed inside cut right through is allowed but flagged
    let mut job = default_job();
    apply(&mut job, "profile", &json!({"shapes": "round holes", "diameter": 30}), s).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    assert!(b.warnings[0].contains("loose piece"));
    assert!(b.program.text.contains("(warning: "));
}

#[test]
fn a_pocket_with_an_island_builds_from_a_second_sketch() {
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 4}), None).unwrap();
    apply(&mut job, "pocket", &json!({"sketch": "Island", "tool": 2, "depth": 5}), None).unwrap();
    apply(&mut job, "drill", &json!({"sketch": "Island", "tool": 2}), None).unwrap();
    apply(&mut job, "profile", &json!({"sketch": "Island"}), None).unwrap();
    let b = build(&job, &sketches(), "island").unwrap();
    assert_eq!(b.operations, 3);
    assert_eq!(b.program.tool_changes, 1);
}

#[test]
fn letters_are_v_carved_with_a_v_bit_only() {
    let mut sk = sketches();
    sk.insert("Sign".to_string(), serde_json::from_str(include_str!("sign-sketch.json")).unwrap());
    let mut job = default_job();
    let none = None;
    assert!(apply(&mut job, "vcarve", &json!({"sketch": "Sign"}), none).unwrap_err().contains("needs a V-bit"));
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7, "feed": 1000, "stepdown": 2}), none).unwrap();
    assert_eq!(job["tools"][1]["name"], "12.7 mm V-bit");
    assert!(apply(&mut job, "pocket", &json!({"sketch": "Sign", "tool": 3}), none).unwrap_err().contains("needs an end mill"));
    apply(&mut job, "vcarve", &json!({"name": "letters", "sketch": "Sign", "tool": 3, "depth": 5}), none).unwrap();
    apply(&mut job, "profile", &json!({"name": "cut out", "sketch": "Sign"}), none).unwrap();
    assert_eq!(job["ops"][0]["through"], false);
    assert!(apply(&mut job, "tool", &json!({"id": "t2", "kind": "end mill"}), none).unwrap_err().contains("cannot change"));

    let b = build(&job, &sk, "sign").unwrap();
    if let Ok(path) = std::env::var("ROUTER_CAM_DUMP_SIGN") {
        std::fs::write(&path, &b.program.text).unwrap(); // to check it with other tools
        std::fs::write(path.replace(".nc", ".svg"), &b.picture).unwrap();
    }
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert_eq!(b.program.tool_changes, 1);
    assert!(b.program.text.contains("(Tool 3: 12.7 mm V-bit, 12.700 mm)"));
    // letters 24 mm tall have strokes about 3 mm wide: a 60 degree bit goes about 2.6 mm deep
    let deepest = b.program.text.lines().skip_while(|l| *l != "T3").take_while(|l| *l != "T1").filter_map(|l| l.split('Z').nth(1)).filter_map(|z| z.split(' ').next()?.parse::<f64>().ok()).fold(0.0, f64::min);
    assert!(deepest < -1.5 && deepest > -5.0, "{deepest}");

    // a depth limit below what the letters need: cut along the edges, with a warning
    apply(&mut job, "vcarve", &json!({"id": "op1", "depth": 1}), none).unwrap();
    let b = build(&job, &sk, "sign").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("left standing")), "{:?}", b.warnings);
    assert!(!b.program.text.contains("Z-1.1"));
}

#[test]
fn a_wide_v_carve_is_cleared_flat_by_an_end_mill_first() {
    let sk = sketches();
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 90, "diameter": 12.7, "stepdown": 2}), None).unwrap();
    // the plate's 80 x 60 rectangle, far too wide for a 3 mm deep V-carve
    apply(&mut job, "vcarve", &json!({"name": "panel", "sketch": "PlateProfile", "tool": 3, "depth": 3}), None).unwrap();
    let b = build(&job, &sk, "x").unwrap();
    assert!(b.warnings[0].contains("left standing") && b.warnings[0].contains("clearing tool"), "{:?}", b.warnings);
    assert_eq!(b.operations, 1);

    assert!(apply(&mut job, "vcarve", &json!({"id": "op1", "clear_tool": 3}), None).unwrap_err().contains("needs an end mill"));
    assert!(apply(&mut job, "vcarve", &json!({"id": "op1", "clear_tool": 8}), None).unwrap_err().contains("no tool 8"));
    apply(&mut job, "vcarve", &json!({"id": "op1", "clear_tool": 1}), None).unwrap();
    assert!(apply(&mut job, "remove_tool", &json!({"row": "t1"}), None).unwrap_err().contains("used by an operation"));
    let b = build(&job, &sk, "x").unwrap();
    if let Ok(path) = std::env::var("ROUTER_CAM_DUMP_PANEL") {
        std::fs::write(&path, &b.picture).unwrap();
    }
    assert_eq!(b.operations, 2);
    assert_eq!(b.warnings.len(), 1, "{:?}", b.warnings);
    assert!(b.warnings[0].contains("fillet"));
    let text = &b.program.text;
    let (clear, carve) = (text.find("(Operation: panel: flat clearing)").unwrap(), text.find("(Operation: panel)").unwrap());
    assert!(clear < carve, "the end mill goes first");
    assert!(text[..carve].contains("T1\r\nM6") && text[carve - 80..carve].contains("T3\r\nM6"));
    assert!(text.contains("Z-3.000") && !text.contains("Z-3.1"));
    assert!(b.picture.contains("1. panel: flat clearing (pocket, to 3.00 mm; tool 1: 6 mm end mill)"));

    // renumbering the end mill carries the clearing with it
    apply(&mut job, "tool", &json!({"id": "t1", "number": 4}), None).unwrap();
    assert_eq!(job["ops"][0]["clear_tool"], 4);
    // letters are not too wide: no clearing operation appears
    let mut sk2 = sketches();
    sk2.insert("Sign".to_string(), serde_json::from_str(include_str!("sign-sketch.json")).unwrap());
    apply(&mut job, "vcarve", &json!({"id": "op1", "sketch": "Sign", "depth": 5}), None).unwrap();
    let b = build(&job, &sk2, "x").unwrap();
    assert_eq!(b.operations, 1);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
}

/// Cutting moves of a program as straight pieces (x0, y0, x1, y1, z0, z1),
/// arcs walked in steps of at most 0.05 mm. Read from the text alone.
fn cutting_pieces(text: &str) -> Vec<[f64; 6]> {
    let mut out = Vec::new();
    let (mut x, mut y, mut z) = (f64::NAN, f64::NAN, f64::NAN);
    for line in text.lines() {
        if line.starts_with('(') || line.starts_with("G53") || !line.starts_with('G') {
            continue;
        }
        let word = |l: char| line.split(' ').find(|w| w.starts_with(l)).and_then(|w| w[1..].parse::<f64>().ok());
        let (nx, ny, nz) = (word('X').unwrap_or(x), word('Y').unwrap_or(y), word('Z').unwrap_or(z));
        if line.starts_with("G1 ") {
            out.push([x, y, nx, ny, z, nz]);
        } else if line.starts_with("G2 ") || line.starts_with("G3 ") {
            let (cx, cy) = (x + word('I').unwrap(), y + word('J').unwrap());
            let r = (x - cx).hypot(y - cy);
            assert!((r - (nx - cx).hypot(ny - cy)).abs() < 0.0005, "arc ends at different radii: {line}");
            let (a0, a1) = ((y - cy).atan2(x - cx), (ny - cy).atan2(nx - cx));
            let turn = std::f64::consts::TAU;
            let sweep = if line.starts_with("G3") { (a1 - a0).rem_euclid(turn) } else { -(a0 - a1).rem_euclid(turn) };
            assert!(sweep.abs() < 3.01, "arc of more than half a turn: {line}");
            let n = (r * sweep.abs() / 0.05).ceil().max(1.0) as usize;
            let at = |i: usize| {
                let a = a0 + sweep * i as f64 / n as f64;
                (cx + r * a.cos(), cy + r * a.sin())
            };
            for i in 0..n {
                let (p, q) = (at(i), at(i + 1));
                out.push([p.0, p.1, q.0, q.1, z, z]);
            }
        }
        (x, y, z) = (nx, ny, nz);
    }
    out
}

#[test]
fn arcs_cut_the_same_path_as_the_straight_moves_they_replace() {
    let with = build(&plate_job(), &sketches(), "plate").unwrap();
    let mut job = plate_job();
    apply(&mut job, "setup", &json!({"arcs": false}), None).unwrap();
    let without = build(&job, &sketches(), "plate").unwrap();
    let (a, b) = (&with.program.text, &without.program.text);
    assert!(!b.contains("\nG2 ") && !b.contains("\nG3 "));
    let arcs = a.lines().filter(|l| l.starts_with("G2 ") || l.starts_with("G3 ")).count();
    assert!(arcs > 50, "{arcs} arcs");
    assert!(a.lines().count() * 2 < b.lines().count(), "{} lines with arcs, {} without", a.lines().count(), b.lines().count());
    assert!((with.program.cut_mm / without.program.cut_mm - 1.0).abs() < 0.001);

    // every point along the arcs is on the straight path at the same height, and the other way round
    let (pa, pb) = (cutting_pieces(a), cutting_pieces(b));
    let far = |from: &[[f64; 6]], to: &[[f64; 6]]| -> f64 {
        // the pieces of `to` by 5 mm square, so each point is only held against what is near it
        let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, s) in to.iter().enumerate() {
            let cell = |v: f64| (v / 5.0).floor() as i64;
            for gx in cell(s[0].min(s[2]) - 0.1)..=cell(s[0].max(s[2]) + 0.1) {
                for gy in cell(s[1].min(s[3]) - 0.1)..=cell(s[1].max(s[3]) + 0.1) {
                    grid.entry((gx, gy)).or_default().push(i);
                }
            }
        }
        let mut worst: f64 = 0.0;
        for s in from {
            let len = (s[2] - s[0]).hypot(s[3] - s[1]);
            let n = (len / 0.05).ceil().max(1.0) as usize;
            for i in 0..=n {
                let t = i as f64 / n as f64;
                let p = [s[0] + t * (s[2] - s[0]), s[1] + t * (s[3] - s[1]), s[4] + t * (s[5] - s[4])];
                let near = grid.get(&((p[0] / 5.0).floor() as i64, (p[1] / 5.0).floor() as i64));
                let mut best = f64::MAX;
                for &j in near.into_iter().flatten() {
                    let q = to[j];
                    let (dx, dy, dz) = (q[2] - q[0], q[3] - q[1], q[5] - q[4]);
                    let l2 = dx * dx + dy * dy + dz * dz;
                    let u = if l2 == 0.0 { 0.0 } else { (((p[0] - q[0]) * dx + (p[1] - q[1]) * dy + (p[2] - q[4]) * dz) / l2).clamp(0.0, 1.0) };
                    let d = ((p[0] - q[0] - u * dx).powi(2) + (p[1] - q[1] - u * dy).powi(2) + (p[2] - q[4] - u * dz).powi(2)).sqrt();
                    best = best.min(d);
                }
                worst = worst.max(best);
            }
        }
        worst
    };
    let (ab, ba) = (far(&pa, &pb), far(&pb, &pa));
    assert!(ab < 0.012 && ba < 0.012, "arcs stray {ab:.4} mm from the straight path, the straight path {ba:.4} mm from the arcs");
}

#[test]
fn default_feeds_follow_the_tool() {
    let mut job = default_job();
    let none: Option<&str> = None;
    assert_eq!((job["tools"][0]["feed"].as_f64(), job["tools"][0]["plunge"].as_f64()), (Some(2500.0), Some(1500.0)));
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175}), none).unwrap();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "diameter": 12.7}), none).unwrap();
    apply(&mut job, "tool", &json!({"number": 4, "diameter": 3.0, "feed": 2500}), none).unwrap();
    let feeds = |i: usize| (job["tools"][i]["feed"].as_f64().unwrap(), job["tools"][i]["plunge"].as_f64().unwrap());
    assert_eq!(feeds(1), (1300.0, 800.0), "a thinner end mill is fed less");
    assert_eq!(feeds(2), (2100.0, 1000.0), "a V-bit");
    let per_pass: Vec<f64> = (0..3).map(|i| job["tools"][i]["stepdown"].as_f64().unwrap()).collect();
    assert_eq!(per_pass, [2.5, 1.3, 2.5], "about 0.4 of the diameter, at most 2.5 mm");
    // a thin tool given a thick tool's feed is built, with a warning
    let mut job = plate_job();
    apply(&mut job, "tool", &json!({"number": 4, "diameter": 3.0, "feed": 2500}), none).unwrap();
    apply(&mut job, "profile", &json!({"name": "thin", "tool": 4, "shapes": "outlines"}), Some("PlateProfile")).unwrap();
    let b = build(&job, &sketches(), "plate").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("tool 4: a feed of 2500 mm/min is fast for a 3 mm end mill; about 1250 is usual")), "{:?}", b.warnings);
    assert!(!b.warnings.iter().any(|w| w.contains("tool 1: a feed")));
}

#[test]
fn tools_are_kept_in_a_library_between_designs() {
    let none: Option<&str> = None;
    let mut first = default_job();
    apply(&mut first, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 90, "diameter": 12.7, "feed": 1800}), none).unwrap();
    let library = library_with(&json!([]), &first);
    assert_eq!(library.as_array().unwrap().len(), 2);
    assert!(library[0].get("id").is_none(), "the library keeps no job ids");

    // a new design starts with them
    let fresh = new_job(&library, &Value::Null);
    let numbers = |job: &Value| job["tools"].as_array().unwrap().iter().map(|t| t["number"].as_i64().unwrap()).collect::<Vec<_>>();
    assert_eq!(numbers(&fresh), vec![1, 3]);
    assert_eq!(fresh["tools"][1]["feed"], 1800.0);
    assert_eq!(fresh["tools"][1]["angle"], 90.0);
    assert_eq!(numbers(&new_job(&json!([]), &Value::Null)), vec![1], "no library: the usual 6 mm end mill");
    assert_eq!(numbers(&new_job(&Value::Null, &Value::Null)), vec![1]);

    // a design with its own tool 1 keeps it and gains the rest
    let mut other = default_job();
    apply(&mut other, "tool", &json!({"id": "t1", "feed": 900}), none).unwrap();
    assert_eq!(add_from_library(&mut other, &library), 1);
    assert_eq!(numbers(&other), vec![1, 3]);
    assert_eq!(other["tools"][0]["feed"], 900.0, "its own tool 1 is untouched");
    assert_ne!(other["tools"][0]["id"], other["tools"][1]["id"]);
    assert_eq!(add_from_library(&mut other, &library), 0, "nothing new the second time");

    // saving again replaces by number and keeps the others
    let library = library_with(&library, &other);
    assert_eq!(library.as_array().unwrap().len(), 2);
    assert_eq!(library[0]["feed"], 900.0);
    let mut only = default_job();
    apply(&mut only, "tool", &json!({"id": "t1", "number": 7}), none).unwrap();
    let three = library_with(&library, &only);
    assert_eq!(three.as_array().unwrap().len(), 3);
    assert_eq!(library_numbers(&three), "1, 3, 7");

    // the Tools table says where each tool stands
    assert_eq!(library_state(&library, &other["tools"][0]), "saved");
    assert_eq!(library_state(&library, &first["tools"][0]), "differs", "the library's tool 1 has another feed");
    assert_eq!(library_state(&library, &only["tools"][0]), "no");
    assert_eq!(library_state(&Value::Null, &only["tools"][0]), "no");

    // a tool can be taken out again
    let (two, was) = library_without(&three, 3);
    assert!(was);
    assert_eq!(library_numbers(&two), "1, 7");
    let (same, was) = library_without(&two, 3);
    assert!(!was, "it is not there twice");
    assert_eq!(same, two);
    assert_eq!(library_numbers(&json!([])), "none");
}

#[test]
fn the_tools_way_is_given_for_drawing() {
    let none: Option<&str> = None;
    let mut job = default_job();
    apply(&mut job, "profile", &json!({"name": "cut out"}), Some("PlateProfile")).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    let deepest = cutting_pieces(&b.program.text).iter().map(|p| p[4].min(p[5])).fold(0.0, f64::min);
    let all: Vec<[f64; 3]> = b.path.iter().flat_map(|s| s.1.iter().copied()).collect();
    assert!(all.len() > 10, "{} points", all.len());
    assert!(b.path[0].0 && b.path[b.path.len() - 1].0, "it starts and ends with a rapid move");
    assert_eq!(all[0][2], 10.0, "it starts at the safe height");
    assert_eq!(all[all.len() - 1][2], 10.0, "and ends there");
    assert!(b.path.windows(2).all(|w| w[0].0 != w[1].0 && w[0].1.last() == w[1].1.first()), "rapids and cuts take turns, end to start");
    let low = |rapid: bool| b.path.iter().filter(|s| s.0 == rapid).flat_map(|s| s.1.iter()).map(|p| p[2]).fold(f64::MAX, f64::min);
    assert!((low(false) - deepest).abs() < 1e-6, "cuts as deep as the G-code: {} against {deepest}", low(false));
    let _ = none;
}

#[test]
fn a_v_carve_can_start_on_the_floor_of_a_pocket() {
    let none: Option<&str> = None;
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7, "stepdown": 2}), none).unwrap();
    apply(&mut job, "vcarve", &json!({"name": "panel", "tool": 3, "depth": 3}), Some("PlateProfile")).unwrap();
    let deepest = |job: &Value| {
        let b = build(job, &sketches(), "x").unwrap();
        cutting_pieces(&b.program.text).iter().map(|p| p[4].min(p[5])).fold(0.0, f64::min)
    };
    let flat = deepest(&job);
    apply(&mut job, "vcarve", &json!({"id": "op1", "start": 5}), none).unwrap();
    assert_eq!(job["ops"][0]["start"], 5.0);
    assert!((deepest(&job) - (flat - 5.0)).abs() < 1e-6, "every cut is 5 mm lower");
    let b = build(&job, &sketches(), "x").unwrap();
    assert!(b.picture.contains("from 5 mm down"), "the picture says where the carve starts");
    let e = apply(&mut job, "vcarve", &json!({"id": "op1", "start": 16}), none).unwrap_err();
    assert!(e.contains("more than the 18 mm stock"), "{e}");
}

/// Every X, Y, Z, I or J word of a program's moves, in order, without the full retracts.
fn words_of(text: &str, letter: char) -> Vec<f64> {
    text.lines()
        .filter(|l| l.starts_with('G') && !l.starts_with("G53") && !l.starts_with("G17"))
        .flat_map(|l| l.split(' '))
        .filter(|w| w.starts_with(letter))
        .filter_map(|w| w[1..].parse::<f64>().ok())
        .collect()
}

#[test]
fn a_job_stored_before_job_setup_existed_builds_the_same_program() {
    let now = build(&plate_job(), &sketches(), "plate").unwrap();
    let mut old = plate_job();
    let stock = old["stock"].as_object_mut().unwrap();
    for key in ["length", "width", "place", "origin", "z_zero", "machine", "travel_x", "travel_y", "travel_z"] {
        assert!(stock.remove(key).is_some(), "{key}");
    }
    let then = build(&old, &sketches(), "plate").unwrap();
    assert_eq!(now.program.text, then.program.text);
    assert_eq!(now.picture, then.picture);
    assert!(now.program.text.contains("(Z0 = top of stock. Units: mm)\r\n"));
    assert!(!now.datum.sized && now.datum.travel.is_none() && now.datum.origin == [0.0, 0.0] && now.datum.top == 0.0);
    // the stock is the drawing's extents, with the margin a cut round the outside needs
    assert_eq!(now.limits.bounds, [0.0, 0.0, 200.0, 120.0]);
    assert_eq!(now.limits.margin, 7.0);
}

#[test]
fn the_origin_and_z_zero_move_the_program_and_nothing_else() {
    let usual = build(&plate_job(), &sketches(), "plate").unwrap();
    // a 220 x 140 board with the 200 x 120 plate in its middle; X0 Y0 on the board's lower left corner
    let mut job = plate_job();
    apply(&mut job, "setup", &json!({"length": 220, "width": 140, "origin": "lower left"}), None).unwrap();
    let moved = build(&job, &sketches(), "plate").unwrap();
    assert_eq!(moved.datum.stock, [-10.0, -10.0, 210.0, 130.0]);
    assert_eq!(moved.datum.origin, [-10.0, -10.0]);
    assert_eq!(moved.limits.bounds, [0.0, 0.0, 220.0, 140.0]);
    assert!(moved.program.text.contains("(X0 Y0 = the stock's lower left corner. Z0 = top of stock. Units: mm)"));
    assert_eq!(usual.program.text.lines().count(), moved.program.text.lines().count());
    for (letter, by) in [('X', 10.0), ('Y', 10.0), ('Z', 0.0), ('I', 0.0), ('J', 0.0)] {
        let (a, b) = (words_of(&usual.program.text, letter), words_of(&moved.program.text, letter));
        assert_eq!(a.len(), b.len(), "{letter}");
        assert!(a.len() > 20);
        // arcs are worked out again from their rounded ends, so I and J may differ in the last digit
        // written to three decimals: a moved number may round the other way
        let slack = if "IJ".contains(letter) { 0.0021 } else { 0.0011 };
        assert!(a.iter().zip(&b).all(|(a, b)| (b - a - by).abs() <= slack), "{letter} is not moved by {by}");
    }
    // the tool's way drawn in the model stays where the sketch is
    assert_eq!(usual.path.len(), moved.path.len());
    assert_eq!(usual.path[1].1, moved.path[1].1);
    assert!(moved.picture.contains("Stock 220 x 140 x 18 mm, drawn in grey. Z0 is the top of the stock; X0 Y0 is the stock's lower left corner"));

    // the other corners and the centre
    for (origin, at) in [("lower right", [210.0, -10.0]), ("upper left", [-10.0, 130.0]), ("upper right", [210.0, 130.0]), ("centre", [100.0, 60.0]), ("sketch origin", [0.0, 0.0])] {
        apply(&mut job, "setup", &json!({"origin": origin}), None).unwrap();
        assert_eq!(build(&job, &sketches(), "plate").unwrap().datum.origin, at, "{origin}");
    }
    // the stock's corner on the sketch's origin instead of round the drawing
    apply(&mut job, "setup", &json!({"place": "corner at the sketch origin", "origin": "upper right"}), None).unwrap();
    let b = build(&job, &sketches(), "plate").unwrap();
    assert_eq!((b.datum.stock, b.datum.origin), ([0.0, 0.0, 220.0, 140.0], [220.0, 140.0]));
    assert!(words_of(&b.program.text, 'X').iter().all(|x| *x < 0.0), "everything is left of the upper right corner");

    // Z0 on the machine bed: every height is one stock thickness higher, the full retract is not
    let mut job = plate_job();
    apply(&mut job, "setup", &json!({"z_zero": "machine bed"}), None).unwrap();
    let bed = build(&job, &sketches(), "plate").unwrap();
    assert!(bed.program.text.contains("(X0 Y0 = the sketch's origin. Z0 = machine bed, top of stock at Z18. Units: mm)"));
    let (a, b) = (words_of(&usual.program.text, 'Z'), words_of(&bed.program.text, 'Z'));
    assert!(a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (b - a - 18.0).abs() < 0.0011));
    assert_eq!(words_of(&usual.program.text, 'X'), words_of(&bed.program.text, 'X'));
    assert!(bed.program.text.contains("G1 Z-0.300") || bed.program.text.contains(" Z-0.300"), "through cuts end 0.3 mm into the spoilboard");
    assert!(bed.program.text.contains("G0 Z28.000") && bed.program.text.matches("G53 G0 Z0\r\n").count() == usual.program.text.matches("G53 G0 Z0\r\n").count());
    assert!(bed.files.iter().all(|f| f.1.contains("zero Z on the machine bed")));
    assert_eq!(bed.limits.top, 18.0);
}

#[test]
fn a_program_that_leaves_the_stock_or_the_machine_is_refused() {
    let sk = sketches();
    let set = |p: Value| {
        let mut job = plate_job();
        apply(&mut job, "setup", &p, None).unwrap();
        build(&job, &sk, "plate")
    };
    // a board smaller than the 200 x 120 plate drawn on it
    let e = set(json!({"length": 150, "width": 100})).err().unwrap();
    assert!(e.contains("safety check") && e.contains("outside the stock"), "{e}");
    assert!(e.contains("cutting moves in all are outside the stock") && e.ends_with("The stock is 150 x 100 mm; the drawing is 200 x 120 mm"), "{e}");
    assert!(e.len() < 400, "one line to read, not one per move: {e}");
    // a board the plate's own size: the cut round the outside hangs over the edge by the tool's radius, which is allowed
    let b = set(json!({"length": 200, "width": 120})).unwrap();
    assert_eq!(b.limits.margin, 3.05);
    // half a millimetre less and the tool is off the stock
    assert!(set(json!({"length": 199, "width": 120})).err().unwrap().contains("outside the stock"));

    // the Woodworker takes it, with nothing to say
    let b = set(json!({"machine": "Onefinity Woodworker"})).unwrap();
    assert_eq!(b.datum.travel, Some([838.0, 838.0, 160.0]));
    assert_eq!(b.warnings.len(), 1, "only the tool change warning: {:?}", b.warnings);
    // machines too small in X, in Y and in Z (10 mm safe height + 18.3 mm deep = 28.3 mm)
    let e = set(json!({"machine": "custom", "travel_x": 150, "travel_y": 500, "travel_z": 160})).err().unwrap();
    assert!(e.contains("safety check") && e.contains("in X") && e.contains("more than the machine's 150 mm of travel") && !e.contains("in Y"), "{e}");
    let e = set(json!({"machine": "custom", "travel_x": 500, "travel_y": 100, "travel_z": 160})).err().unwrap();
    assert!(e.contains("in Y") && !e.contains("in X"), "{e}");
    let e = set(json!({"machine": "custom", "travel_x": 500, "travel_y": 500, "travel_z": 28})).err().unwrap();
    assert!(e.contains("moves over 28.3 mm in Z (-18.3 to 10)"), "{e}");
    assert!(set(json!({"machine": "custom", "travel_x": 500, "travel_y": 500, "travel_z": 28.3})).is_ok());
    // the same with Z0 on the bed, where the numbers in the file are different
    let e = set(json!({"machine": "custom", "travel_x": 500, "travel_y": 500, "travel_z": 28, "z_zero": "machine bed"})).err().unwrap();
    assert!(e.contains("moves over 28.3 mm in Z (-0.3 to 28)"), "{e}");
    // stock that cannot fit under or on the machine is said, not refused: where it is clamped is not known
    let b = set(json!({"machine": "custom", "travel_x": 210, "travel_y": 500, "travel_z": 28.3, "length": 400, "width": 130})).unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("the stock (400 x 130 mm) is bigger than the machine's working area (210 x 500 mm)")), "{:?}", b.warnings);
    assert!(!b.warnings.iter().any(|w| w.contains("of Z")), "18 mm of stock and 10 mm of safe height fit in 28.3 mm: {:?}", b.warnings);
    // a shallow job fits a machine its stock does not: said, since the bit must still clear the stock
    let mut job = default_job();
    apply(&mut job, "pocket", &json!({"depth": 6}), Some("PlateProfile")).unwrap();
    apply(&mut job, "setup", &json!({"machine": "custom", "travel_x": 500, "travel_y": 500, "travel_z": 20}), None).unwrap();
    let b = build(&job, &sk, "plate").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("the stock (18 mm) and the safe height (10 mm) together need 28 mm of Z; the machine has 20 mm")), "{:?}", b.warnings);
}

#[test]
fn job_setup_refuses_half_given_settings() {
    let mut job = plate_job();
    let before = job.clone();
    let err = |job: &mut Value, p: Value| apply(job, "setup", &p, None).unwrap_err();
    assert!(err(&mut job, json!({"length": 300})).contains("both a length and a width"));
    assert!(err(&mut job, json!({"origin": "middle"})).contains("origin must be one of: sketch origin, lower left"));
    assert!(err(&mut job, json!({"z_zero": "spoilboard"})).contains("top of the stock, machine bed"));
    assert!(err(&mut job, json!({"machine": "Shapeoko"})).contains("Onefinity Woodworker"));
    assert!(err(&mut job, json!({"machine": "custom", "travel_x": 800})).contains("travel in X, Y and Z"));
    assert_eq!(job, before);
    // a preset fills in its travel; going back to none switches the check off and keeps the rest
    assert_eq!(apply(&mut job, "setup", &json!({"machine": "Onefinity Foreman", "length": 600, "width": 300}), None).unwrap(), "stock 600 x 300 x 18 mm");
    assert_eq!((job["stock"]["travel_x"].as_f64(), job["stock"]["travel_y"].as_f64(), job["stock"]["travel_z"].as_f64()), (Some(1244.0), Some(1247.0), Some(160.0)));
    apply(&mut job, "setup", &json!({"machine": "none", "thickness": 12}), None).unwrap();
    assert_eq!(job["stock"]["length"], 600.0);
    assert_eq!(job["stock"]["file"], "part.nc");
    // a job with no sketch to size the stock from needs the size given
    assert!(router_cam_core::camjob::datum(&default_job()["stock"], None).unwrap_err().contains("length and a width"));
}

fn sign_sketches() -> HashMap<String, Value> {
    let mut sk = sketches();
    sk.insert("Sign".to_string(), serde_json::from_str(include_str!("sign-sketch.json")).unwrap());
    sk
}

/// The lowest Z a program's moves reach.
fn lowest(text: &str) -> f64 {
    words_of(text, 'Z').into_iter().fold(f64::MAX, f64::min)
}

/// A program's lines without its comments.
fn code(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.starts_with('(')).collect()
}

#[test]
fn facing_flattens_the_stock_and_later_cuts_start_from_the_new_surface() {
    let sk = sign_sketches();
    let none: Option<&str> = None;
    // the sign as it is cut without facing: letters with the V-bit, then cut out
    let mut plain = default_job();
    apply(&mut plain, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7}), none).unwrap();
    apply(&mut plain, "setup", &json!({"length": 140, "width": 60}), none).unwrap();
    let mut job = plain.clone();
    assert_eq!(apply(&mut job, "facing", &json!({"depth": 1}), none).unwrap(), "face the stock");
    for j in [&mut plain, &mut job] {
        apply(j, "vcarve", &json!({"name": "letters", "sketch": "Sign", "tool": 3, "depth": 5}), none).unwrap();
        apply(j, "profile", &json!({"name": "cut out", "sketch": "Sign"}), none).unwrap();
    }
    let op = &job["ops"][0];
    assert_eq!((op["type"].as_str(), op["shapes"].as_str(), op["sketch"].as_str(), op["through"].as_bool()), (Some("facing"), Some("stock"), Some(""), Some(false)));
    assert_eq!((op["stepover"].as_f64(), op["direction"].as_str(), op["outline"].as_bool()), (Some(0.5), Some("along X"), Some(true)));
    assert_eq!(sketches_needed(&job), ["Sign"]);

    let (a, b) = (build(&plain, &sk, "sign").unwrap(), build(&job, &sk, "sign").unwrap());
    assert_eq!(b.operations, 3);
    assert_eq!(b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["part-1-T1.nc", "part-2-T3.nc", "part-3-T1.nc"]);
    // the facing file: the 140 x 60 board, tool centre from edge to edge, 1 mm down in one pass
    let face = &b.files[0].1;
    let (xs, ys) = (words_of(face, 'X'), words_of(face, 'Y'));
    let span = |v: &[f64]| (v.iter().cloned().fold(f64::MAX, f64::min), v.iter().cloned().fold(f64::MIN, f64::max));
    assert_eq!((span(&xs), span(&ys)), ((-10.0, 130.0), (-10.0, 50.0)));
    assert_eq!(lowest(face), -1.0);
    assert!(face.contains("(Operation: face the stock)") && face.contains("zero Z on the stock"));
    // the files after it are run with Z zeroed on the faced surface: the letters are the very
    // moves of the unfaced job, the cut out stops at the same bed, now 17.3 mm down
    assert_eq!(b.file_tops, [0.0, 1.0, 1.0]);
    assert!(b.files[1].1.contains("(Fit this tool and zero Z on the faced surface before running)"));
    assert!(b.files[1].1.contains("[the surface as faced, 1 mm below the first top]"));
    // the V-carve is the same carve, 1 mm lower in the wood; only the rapid moves above it sit 1 mm higher
    let cutting = |t: &str| code(t).into_iter().filter(|l| !l.starts_with("G0")).map(String::from).collect::<Vec<_>>();
    assert!(cutting(&a.files[0].1) == cutting(&b.files[1].1), "the cutting moves differ");
    assert!(b.files[1].1.contains("G0 Z11.000") && b.files[1].1.contains("G0 Z3.000") && !b.files[1].1.contains("G0 Z10.000"));
    assert!((lowest(&a.files[1].1) + 18.3).abs() < 1e-9 && (lowest(&b.files[2].1) + 17.3).abs() < 1e-9);
    assert!(b.warnings.iter().any(|w| w.contains("zero Z on the faced surface")), "{:?}", b.warnings);
    // in the one program for the whole job, measured from the first top, everything is 1 mm lower
    assert!((lowest(&b.program.text) + 18.3).abs() < 1e-9);
    assert!(b.picture.contains("1. face the stock (facing, 1 mm off the top; tool 1: 6 mm end mill)"));

    // with Z0 on the bed nothing is zeroed again: every file measures from the bed
    apply(&mut job, "setup", &json!({"z_zero": "machine bed"}), none).unwrap();
    let bed = build(&job, &sk, "sign").unwrap();
    assert_eq!(bed.file_tops, [18.0, 18.0, 18.0]);
    assert!((lowest(&bed.files[0].1) - 17.0).abs() < 1e-9 && (lowest(&bed.files[2].1) + 0.3).abs() < 1e-9);
    assert!(!bed.warnings.iter().any(|w| w.contains("faced surface")) && bed.files.iter().all(|f| f.1.contains("zero Z on the machine bed")));

    // what is left of the stock limits what follows
    apply(&mut job, "facing", &json!({"id": "op1", "depth": 14}), none).unwrap();
    assert!(build(&job, &sk, "sign").err().unwrap().contains("letters: depth 5 mm is more than the 4 mm stock left after facing 14 mm off"));
    assert!(apply(&mut job, "facing", &json!({"id": "op1", "depth": 19}), none).unwrap_err().contains("more than the 18 mm stock"));
    assert!(apply(&mut job, "facing", &json!({"id": "op1", "stepover": 0.95}), none).unwrap_err().contains("stepover"));
    assert!(apply(&mut job, "facing", &json!({"id": "op1", "direction": "diagonal"}), none).unwrap_err().contains("along X or along Y"));
    assert!(apply(&mut job, "facing", &json!({"tool": 3}), none).unwrap_err().contains("needs an end mill"));
}

#[test]
fn a_spoilboard_is_faced_with_no_drawing_at_all() {
    let none: Option<&str> = None;
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"id": "t1", "name": "1 in surfacing bit", "diameter": 25.4, "feed": 2500, "plunge": 500, "stepdown": 0.5}), none).unwrap();
    apply(&mut job, "facing", &json!({"name": "flatten", "depth": 0.8, "stepover": 0.7, "direction": "along Y", "outline": false}), none).unwrap();
    // no drawing and no size: nothing says how big the area is
    let e = build(&job, &HashMap::new(), "x").err().unwrap();
    assert!(e.contains("give the stock a length and a width in Stock"), "{e}");
    apply(&mut job, "setup", &json!({"thickness": 19, "length": 600, "width": 400, "origin": "lower left", "z_zero": "machine bed", "machine": "Onefinity Woodworker"}), none).unwrap();
    let b = build(&job, &HashMap::new(), "x").unwrap();
    assert_eq!((b.datum.stock, b.files.len()), ([0.0, 0.0, 600.0, 400.0], 1));
    let text = &b.program.text;
    assert!((lowest(text) - 18.2).abs() < 1e-9, "0.8 mm off a 19 mm board, measured from the bed");
    assert!(text.contains("Z18.600") && text.contains("Z18.200"), "two passes of 0.4 mm");
    let xs = words_of(text, 'X');
    // lines along Y, 0.7 of 25.4 mm apart at most: 600 / 17.78 = 33.7, so 35 lines 17.65 mm apart
    let mut lines: Vec<i64> = xs.iter().map(|x| (x * 1000.0).round() as i64).collect();
    lines.sort();
    lines.dedup();
    assert_eq!(lines.len(), 35);
    assert!(lines.windows(2).all(|w| w[1] - w[0] <= 17780));
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    // an area the machine cannot reach across is refused
    apply(&mut job, "setup", &json!({"length": 900}), none).unwrap();
    assert!(build(&job, &HashMap::new(), "x").err().unwrap().contains("moves over 900.0 mm in X"));
}

#[test]
fn an_edge_is_chamfered_and_lines_are_engraved() {
    let mut sk = HashMap::new();
    sk.insert("Tag".to_string(), serde_json::from_str::<Value>(include_str!("lines-sketch.json")).unwrap());
    let s = Some("Tag");
    let mut job = default_job();
    // both need the right bit
    assert!(apply(&mut job, "chamfer", &json!({}), s).unwrap_err().contains("a chamfer needs a V-bit"));
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 90, "diameter": 12.7, "stepdown": 2}), s).unwrap();
    assert!(apply(&mut job, "chamfer", &json!({"tool": 3, "width": 6, "tip_offset": 0.5}), s).unwrap_err().contains("needs a bit at least 13 mm wide; tool 3 is 12.7 mm"));
    assert!(apply(&mut job, "chamfer", &json!({"tool": 3, "side": "both"}), s).unwrap_err().contains("auto, outside or inside"));
    assert!(apply(&mut job, "engrave", &json!({"tool": 3, "depth": 20}), s).unwrap_err().contains("more than the 18 mm stock"));

    assert_eq!(apply(&mut job, "engrave", &json!({"tool": 3, "depth": 0.6}), s).unwrap(), "engrave open lines");
    assert_eq!(apply(&mut job, "chamfer", &json!({"tool": 3}), s).unwrap(), "chamfer outlines");
    apply(&mut job, "profile", &json!({"name": "cut out"}), s).unwrap();
    let c = &job["ops"][1];
    assert_eq!((c["width"].as_f64(), c["tip_offset"].as_f64(), c["depth"].as_f64(), c["through"].as_bool()), (Some(1.0), Some(0.5), Some(1.5000000000000002), Some(false)));

    let b = build(&job, &sk, "tag").unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert_eq!(b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["part-1-T3.nc", "part-2-T1.nc"]);
    let v = &b.files[0].1;
    let (engraved, chamfered) = v.split_once("(Operation: chamfer outlines)").unwrap();
    // the engraving: 0.6 mm deep along the L and the arc, the arc written as arcs
    assert!(engraved.contains("G0 X10.000 Y10.000") && engraved.contains("G1 Z-0.600") && engraved.contains("G1 X60.000") && engraved.contains("G1 Y30.000"));
    assert!((lowest(engraved) + 0.6).abs() < 1e-9);
    assert!(engraved.lines().filter(|l| l.starts_with("G3 ")).count() >= 2, "half a turn is written as two arcs or more");
    // the chamfer: a 90 degree bit 0.5 mm outside the 120 x 40 edge, 1.5 mm deep
    assert!((lowest(chamfered) + 1.5).abs() < 1e-9);
    let (xs, ys) = (words_of(chamfered, 'X'), words_of(chamfered, 'Y'));
    let span = |v: &[f64]| (v.iter().cloned().fold(f64::MAX, f64::min), v.iter().cloned().fold(f64::MIN, f64::max));
    assert_eq!((span(&xs), span(&ys)), ((-0.5, 120.5), (-0.5, 40.5)));
    assert!(b.picture.contains("2. chamfer outlines (chamfer, 1 mm wide, 1.5 mm deep; tool 3: 12.7 mm V-bit)"));
    assert!(b.picture.contains("1. engrave open lines (engrave, to 0.6 mm;"));
    // the lines count towards the drawing's size but are not drawn as shapes to cut out
    assert_eq!(b.limits.bounds, [0.0, 0.0, 120.0, 40.0]);

    // a 60 degree bit goes deeper for the same width: 1.5 / tan 30
    apply(&mut job, "tool", &json!({"id": "t2", "angle": 60}), s).unwrap();
    let b = build(&job, &sk, "tag").unwrap();
    assert!((lowest(b.files[0].1.split_once("(Operation: chamfer outlines)").unwrap().1) + 2.598).abs() < 1e-9);
    // an end mill engraves a groove along a shape's edge, on the line
    apply(&mut job, "engrave", &json!({"id": "op1", "tool": 1, "shapes": "outlines", "depth": 0.4}), s).unwrap();
    let b = build(&job, &sk, "tag").unwrap();
    let groove = b.program.text.split_once("(Operation: engrave open lines)").unwrap().1.split_once("(Operation").unwrap().0;
    assert!(span(&words_of(groove, 'X')) == (0.0, 120.0) && span(&words_of(groove, 'Y')) == (0.0, 40.0) && (lowest(groove) + 0.4).abs() < 1e-9);
    // a sketch with no loose lines has nothing to engrave along
    let mut job = default_job();
    apply(&mut job, "engrave", &json!({"sketch": "PlateProfile"}), None).unwrap();
    assert!(build(&job, &sketches(), "x").err().unwrap().contains("sketch PlateProfile has no open lines to cut"));
    // a sketch of lines alone, no closed shape, is engraved all the same
    let mut only = serde_json::from_str::<Value>(include_str!("lines-sketch.json")).unwrap();
    only["profiles"] = json!([]);
    let mut sk = HashMap::new();
    sk.insert("Lines".to_string(), only);
    let mut job = default_job();
    apply(&mut job, "engrave", &json!({"sketch": "Lines", "depth": 1}), None).unwrap();
    let b = build(&job, &sk, "x").unwrap();
    assert_eq!(b.program.text.matches("(Operation: ").count(), 1);
    assert_eq!(b.limits.bounds, [0.0, 0.0, 120.0, 40.0], "all six lines are loose now");
}

#[test]
fn profiles_and_pockets_take_dogbone_or_t_bone_corners() {
    let mut sk = HashMap::new();
    sk.insert("Joint".to_string(), serde_json::from_str::<Value>(include_str!("joint-sketch.json")).unwrap());
    let s = Some("Joint");
    let mut job = default_job();
    assert!(apply(&mut job, "pocket", &json!({"corners": "round"}), s).unwrap_err().contains("as cut, dogbone, t-bone"));
    apply(&mut job, "pocket", &json!({"name": "slot", "depth": 6}), s).unwrap();
    apply(&mut job, "profile", &json!({"name": "cut out"}), s).unwrap();
    assert_eq!(job["ops"][0]["corners"], json!("as cut"));
    let before = build(&job, &sk, "joint").unwrap();

    apply(&mut job, "pocket", &json!({"id": "op1", "corners": "dogbone"}), s).unwrap();
    apply(&mut job, "profile", &json!({"id": "op2", "corners": "t-bone"}), s).unwrap();
    let b = build(&job, &sk, "joint").unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert!(b.picture.contains("1. slot (pocket, to 6 mm, 4 dogbone corners;") && b.picture.contains("2. cut out (profile, through, 2 t-bone corners;"), "{}", b.picture);
    let (slot, cut) = b.program.text.split_once("(Operation: cut out)").unwrap();
    // the slot's corner at X30 Y15: the 6 mm tool's centre comes to 3 mm from it, along the bisector
    let e = 3.0 / 2f64.sqrt();
    assert!(slot.contains(&format!("X{:.3} Y{:.3}", 30.0 + e, 15.0 + e)) && slot.contains(&format!("X{:.3} Y{:.3}", 70.0 - e, 27.0 - e)));
    // the notch (20 wide, 15 deep, its floor at Y45): a T-bone runs along the 20 mm floor into the 15 mm side walls
    // (the tool's centre goes from X57 Y48 to X60, onto the side wall's line, and back; Y is not repeated)
    let onto = |text: &str, x: &str| text.lines().filter(|l| l.starts_with(&format!("G1 X{x}")) && !l.contains('Y')).count();
    assert!(onto(cut, "60.000") >= 2 && onto(cut, "40.000") >= 2 && onto(cut, "57.000") >= 2 && onto(cut, "43.000") >= 2, "{cut}");
    let cut_before = before.program.text.split_once("(Operation: cut out)").unwrap().1;
    // (without the T-bones the tool only crosses those lines elsewhere: fewer such moves)
    assert!(onto(cut_before, "60.000") + onto(cut_before, "40.000") + 4 <= onto(cut, "60.000") + onto(cut, "40.000"));
    assert!(b.program.cut_mm > before.program.cut_mm);
    // only those moves are new: the program without them is the old one
    assert_eq!(before.program.text.matches("(Operation").count(), b.program.text.matches("(Operation").count());

    // nothing to relieve, or no room to: said, and cut as drawn
    let mut job = default_job();
    apply(&mut job, "profile", &json!({"name": "bore", "sketch": "PlateProfile", "shapes": "round holes", "diameter": 30, "corners": "dogbone", "tabs": 2}), None).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("bore: no sharp inside corners between straight edges to give a dogbone; cut as drawn")), "{:?}", b.warnings);
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"id": "t1", "diameter": 22}), s).unwrap();
    apply(&mut job, "profile", &json!({"name": "cut out", "corners": "dogbone"}), s).unwrap();
    let b = build(&job, &sk, "joint").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("cut out: 2 of 2 inside corners get no dogbone: the tool does not fit into them")), "{:?}", b.warnings);
}

#[test]
fn a_material_fills_in_a_tools_starting_feeds() {
    use router_cam_core::camjob::material_preset;
    // softwood is the plugin's own defaults; the others are slower and shallower
    assert_eq!(material_preset("softwood", "end mill", 6.0), Some((2500.0, 1500.0, 2.5, 18000)));
    assert_eq!(material_preset("hardwood", "end mill", 6.0), Some((1750.0, 750.0, 1.8, 18000)));
    assert_eq!(material_preset("plywood", "end mill", 6.35), Some((2250.0, 1050.0, 2.3, 18000)));
    assert_eq!(material_preset("MDF", "end mill", 6.0), Some((2500.0, 1200.0, 2.5, 18000)));
    assert_eq!(material_preset("acrylic", "end mill", 6.0), Some((1500.0, 450.0, 1.3, 12000)));
    assert_eq!(material_preset("hardwood", "end mill", 3.175), Some((900.0, 400.0, 0.9, 18000)));
    assert_eq!(material_preset("hardwood", "v-bit", 12.7), Some((1450.0, 500.0, 1.8, 18000)));
    assert_eq!(material_preset("steel", "end mill", 6.0), None);
    for m in ["softwood", "hardwood", "plywood", "MDF", "acrylic"] {
        for d in [0.5, 1.0, 3.175, 6.0, 12.7, 25.4] {
            let (feed, plunge, step, _) = material_preset(m, "end mill", d).unwrap();
            let (soft, _, soft_step, _) = material_preset("softwood", "end mill", d).unwrap();
            assert!(feed >= 50.0 && plunge >= 50.0 && plunge <= feed && feed <= soft && step >= 0.1 && step <= soft_step && step <= d.max(0.1), "{m} {d}");
        }
    }

    let mut job = default_job();
    // no material: exactly the tool as before, and no new field
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    assert!(job["tools"][1].get("material").is_none());
    assert!(apply(&mut job, "tool", &json!({"number": 3, "material": "steel"}), None).unwrap_err().contains("as entered, softwood, hardwood, plywood, MDF, acrylic"));
    // chosen: its numbers replace what the form held, and the reply says they are a starting point
    let said = apply(&mut job, "tool", &json!({"number": 3, "diameter": 6, "material": "hardwood", "feed": 9000, "plunge": 9000, "stepdown": 9, "rpm": 24000}), None).unwrap();
    assert_eq!(said, "tool 3: hardwood starting point, feed 1750, plunge 750 mm/min, 1.8 mm per pass, 18000 rpm; try it on scrap first");
    let t = &job["tools"][2];
    assert_eq!((t["feed"].as_f64(), t["plunge"].as_f64(), t["stepdown"].as_f64(), t["rpm"].as_i64(), t["material"].as_str()), (Some(1750.0), Some(750.0), Some(1.8), Some(18000), Some("hardwood")));
    assert!(t.get("preset_applied").is_none());
    // then the numbers are the user's: an edit that keeps the material keeps what is typed
    let said = apply(&mut job, "tool", &json!({"id": "t3", "material": "hardwood", "feed": 1500, "diameter": 6}), None).unwrap();
    assert_eq!(said, "tool 3");
    assert_eq!((job["tools"][2]["feed"].as_f64(), job["tools"][2]["plunge"].as_f64()), (Some(1500.0), Some(750.0)));
    // a new diameter or material fills them in again
    apply(&mut job, "tool", &json!({"id": "t3", "diameter": 3.175}), None).unwrap();
    assert_eq!((job["tools"][2]["feed"].as_f64(), job["tools"][2]["stepdown"].as_f64()), (Some(900.0), Some(0.9)));
    let said = apply(&mut job, "tool", &json!({"id": "t3", "material": "acrylic"}), None).unwrap();
    assert!(said.contains("acrylic starting point") && said.contains("12000 rpm"));
    // back to "as entered": nothing changes but the label goes
    apply(&mut job, "tool", &json!({"id": "t3", "material": "as entered"}), None).unwrap();
    assert!(job["tools"][2].get("material").is_none());
    assert_eq!(job["tools"][2]["rpm"].as_i64(), Some(12000));
    // the program uses them: an acrylic tool's feed and speed are what is written
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"id": "t1", "material": "acrylic"}), None).unwrap();
    apply(&mut job, "pocket", &json!({"depth": 3}), Some("PlateProfile")).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    assert!(b.program.text.contains("M3 S12000") && b.program.text.contains("F1500") && b.program.text.contains("F450") && !b.program.text.contains("F2500"));
}

#[test]
fn an_inlay_is_a_pocket_and_a_mirrored_plug_on_its_own_board() {
    let mut sk = HashMap::new();
    sk.insert("Inlay".to_string(), serde_json::from_str::<Value>(include_str!("inlay-sketch.json")).unwrap());
    let s = Some("Inlay");
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175}), s).unwrap();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7, "stepdown": 2}), s).unwrap();
    let inlay = |part: &str, more: Value| {
        let mut p = json!({"part": part, "shapes": "outlines", "tool": 3, "clear_tool": 2, "depth": 5, "plug_start": 2.5, "plug_flat": 2.5, "margin": 8});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    // what cannot work is refused when the form is applied
    let e = |p: Value| apply(&mut job.clone(), "inlay", &p, s).unwrap_err();
    assert!(e(inlay("pocket", json!({"tool": 1}))).contains("an inlay is carved with a V-bit"));
    assert!(e(inlay("pocket", json!({"plug_start": 5}))).contains("it must go in less than the pocket's depth, to leave a gap for glue"));
    assert!(e(inlay("plug", json!({"plug_start": 10, "depth": 11, "plug_flat": 9}))).contains("the plug is cut 19 mm deep (10 + 9), more than the 18 mm stock"));
    assert!(e(inlay("pocket", json!({"depth": 12, "plug_start": 6}))).contains("is 13.9 mm wide at the top; tool 3 is 12.7 mm"));
    assert!(e(inlay("lid", json!({}))).contains("part must be pocket or plug"));

    // the pocket: V-carved 5 mm deep, its floor cleared first by the end mill
    let mut pocket = job.clone();
    assert_eq!(apply(&mut pocket, "inlay", &inlay("pocket", json!({})), s).unwrap(), "inlay pocket");
    let b = build(&pocket, &sk, "inlay").unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert_eq!(b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["part-1-T2.nc", "part-2-T3.nc"]);
    assert!(b.files.iter().all(|f| (lowest(&f.1) + 5.0).abs() < 1e-9));
    assert!(b.picture.contains("inlay pocket (inlay, pocket, 5 mm deep; tool 3"), "{}", b.picture);
    assert_eq!(b.limits.bounds, [0.0, 0.0, 90.0, 40.0]);
    let span = |v: &[f64]| (v.iter().cloned().fold(f64::MAX, f64::min), v.iter().cloned().fold(f64::MIN, f64::max));
    let (x, y) = (span(&words_of(&b.program.text, 'X')), span(&words_of(&b.program.text, 'Y')));
    assert!(x.0 >= 0.0 && x.1 <= 90.0 && y.0 >= 0.0 && y.1 <= 40.0, "the pocket's cuts stay inside the shapes: {x:?} {y:?}");

    // the plug: everything round the shapes inside a border 8 mm out, 2.5 + 2.5 mm deep, as a mirror image
    let mut plug = job.clone();
    apply(&mut plug, "inlay", &inlay("plug", json!({})), s).unwrap();
    let b = build(&plug, &sk, "inlay").unwrap();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert!(b.files.iter().all(|f| (lowest(&f.1) + 5.0).abs() < 1e-9));
    assert!(b.picture.contains("inlay plug (inlay, plug, mirrored, 2.5 mm into the pocket, cut 5 mm deep; tool 3"), "{}", b.picture);
    assert_eq!(b.limits.bounds, [-8.0, -8.0, 98.0, 48.0], "the border is the plug's drawing");
    let (x, y) = (span(&words_of(&b.program.text, 'X')), span(&words_of(&b.program.text, 'Y')));
    assert!(x.0 >= -8.0 && x.1 <= 98.0 && y.0 >= -8.0 && y.1 <= 48.0 && x.0 < -5.0 && x.1 > 95.0, "{x:?} {y:?}");
    // mirrored left to right about X45: the square's round hole, drawn about X75 Y15, is cleared about X15 Y15,
    // and where it was drawn is now the top of the triangle's plug, untouched
    let (mut at, mut near_hole, mut near_drawn) = ([0.0f64; 3], 0, 0);
    for l in b.program.text.lines().filter(|l| l.starts_with("G1 ") || l.starts_with("G0 ")) {
        for (i, c) in ['X', 'Y', 'Z'].iter().enumerate() {
            if let Some(v) = words_of(l, *c).first() {
                at[i] = *v;
            }
        }
        if l.starts_with("G1 ") && at[2] < -4.9 {
            near_hole += ((at[0] - 15.0).hypot(at[1] - 15.0) < 4.0) as usize;
            near_drawn += ((at[0] - 75.0).hypot(at[1] - 15.0) < 4.0) as usize;
        }
    }
    assert!(near_hole > 3 && near_drawn == 0, "{near_hole} {near_drawn}");

    // no clearing tool, or one too thick to let the plug seat: refused, with what would work
    let mut bare = job.clone();
    apply(&mut bare, "inlay", &inlay("plug", json!({"clear_tool": 0})), s).unwrap();
    assert!(build(&bare, &sk, "x").err().unwrap().contains("the plug has a flat floor the V-bit cannot clear; name a flat clearing tool"));
    let mut thick = job.clone();
    apply(&mut thick, "inlay", &inlay("pocket", json!({"clear_tool": 1})), s).unwrap();
    let said = build(&thick, &sk, "x").err().unwrap();
    assert!(said.contains("the 6 mm clearing tool leaves wood standing in narrow places or sharp corners of the pocket's floor") && said.contains("A clearing tool of 2.9 mm or less always clears enough"), "{said}");
    // with a thin rest tool after it the thick clearing tool is fine: the rest cuts come
    // after the flat clearing and before the V-bit, and the pocket's carving is unchanged
    assert!(apply(&mut thick, "inlay", &inlay("pocket", json!({"clear_tool": 0, "rest_tool": 2})), s).unwrap_err().contains("name a flat clearing tool as well as tool 2"));
    assert!(apply(&mut thick, "inlay", &inlay("pocket", json!({"clear_tool": 2, "rest_tool": 1})), s).unwrap_err().contains("must be thinner than the flat clearing tool: tool 1 is 6 mm, tool 2 is 3.175 mm"));
    apply(&mut thick, "inlay", &inlay("pocket", json!({"id": "op1", "clear_tool": 1, "rest_tool": 2})), s).unwrap();
    let b = build(&thick, &sk, "x").unwrap();
    let text = &b.program.text;
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("no {what} in {text}"));
    assert!(at("(Operation: inlay pocket: flat clearing)") < at("(Operation: inlay pocket: rest cuts)") && at("(Operation: inlay pocket: rest cuts)") < at("(Operation: inlay pocket)"));
    assert!(b.picture.contains("inlay pocket: rest cuts (what the flat clearing left of the floor in"), "{}", b.picture);
    // the plug shares a job only with facing its own board
    let mut mixed = plug.clone();
    apply(&mut mixed, "profile", &json!({"name": "cut out"}), s).unwrap();
    assert!(build(&mixed, &sk, "x").err().unwrap().contains("inlay plug: an inlay's plug is cut from its own board, so it cannot be in one job with cut out"));
    let mut faced = plug.clone();
    apply(&mut faced, "facing", &json!({"depth": 1}), s).unwrap();
    apply(&mut faced, "move_up", &json!({"row": "op2"}), s).unwrap();
    apply(&mut faced, "setup", &json!({"length": 120, "width": 70, "split_tools": false}), s).unwrap();
    let b = build(&faced, &sk, "x").unwrap();
    assert!((lowest(&b.program.text) + 6.0).abs() < 1e-9, "the plug is cut from the faced surface");
}

#[test]
fn a_pocket_takes_a_thinner_rest_tool_for_its_corners() {
    let mut sk = HashMap::new();
    sk.insert("Joint".to_string(), serde_json::from_str::<Value>(include_str!("joint-sketch.json")).unwrap());
    let s = Some("Joint");
    let mut job = default_job();
    apply(&mut job, "pocket", &json!({"name": "slot", "depth": 6}), s).unwrap();
    assert_eq!(job["ops"][0]["rest_tool"], json!(0));
    let before = build(&job, &sk, "joint").unwrap();

    // the rest tool must exist, be an end mill, and be the thinner of the two
    assert!(apply(&mut job, "pocket", &json!({"id": "op1", "rest_tool": 2}), s).unwrap_err().contains("there is no tool 2 for the rest cuts"));
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit"}), None).unwrap();
    apply(&mut job, "tool", &json!({"number": 4, "diameter": 8}), None).unwrap();
    assert!(apply(&mut job, "pocket", &json!({"id": "op1", "rest_tool": 3}), s).unwrap_err().contains("rest cuts need an end mill"));
    assert!(apply(&mut job, "pocket", &json!({"id": "op1", "rest_tool": 4}), s).unwrap_err().contains("must be thinner than the pocket's tool: tool 4 is 8 mm, tool 1 is 6 mm"));
    apply(&mut job, "pocket", &json!({"id": "op1", "rest_tool": 2}), s).unwrap();
    // a tool named as a rest tool is in use
    let t2 = job["tools"][1]["id"].as_str().unwrap().to_string();
    assert!(apply(&mut job, "remove_tool", &json!({"row": t2}), None).unwrap_err().contains("used by an operation"));

    let b = build(&job, &sk, "joint").unwrap();
    assert!(b.picture.contains("slot: rest cuts (what the 6 mm tool left in 4 corners or narrow places, to 6 mm;"), "{}", b.picture);
    // the pocket itself is cut exactly as before; the rest cuts follow it with the thin tool
    let (pocket, rest) = b.program.text.split_once("(Operation: slot: rest cuts)").unwrap();
    let old = before.program.text.split_once("(Operation: slot)").unwrap().1;
    let old_cuts: Vec<&str> = old.lines().filter(|l| l.starts_with("G1") || l.starts_with("G2") || l.starts_with("G3")).collect();
    let new_cuts: Vec<&str> = pocket.split_once("(Operation: slot)").unwrap().1.lines().filter(|l| l.starts_with("G1") || l.starts_with("G2") || l.starts_with("G3")).collect();
    assert_eq!(old_cuts, new_cuts);
    assert!(rest.contains("T2") || pocket.contains("T2"), "{rest}");
    // far less cutting than the pocket, and it reaches the slot's floor
    assert!(b.program.cut_mm - before.program.cut_mm < 0.5 * before.program.cut_mm, "{} {}", b.program.cut_mm, before.program.cut_mm);
    assert!(rest.contains("Z-6.000"));

    // a tool that fits everywhere the thin one does leaves it nothing: said, and left out
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    apply(&mut job, "pocket", &json!({"name": "bore", "sketch": "PlateProfile", "shapes": "round holes", "diameter": 30, "depth": 3, "rest_tool": 2}), None).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("bore: tool 1 reaches everything tool 2 could, so the rest tool has nothing to cut and is left out")), "{:?}", b.warnings);
    assert!(!b.program.text.contains("rest cuts"));
}

#[test]
fn a_v_carves_flat_clearing_takes_a_rest_tool() {
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7}), None).unwrap();
    // a rest tool follows a flat clearing tool, and is the thinner of the two
    assert!(apply(&mut job, "vcarve", &json!({"sketch": "PlateProfile", "tool": 3, "depth": 3, "rest_tool": 2}), None).unwrap_err().contains("name a flat clearing tool as well as tool 2"));
    assert!(apply(&mut job, "vcarve", &json!({"sketch": "PlateProfile", "tool": 3, "depth": 3, "clear_tool": 2, "rest_tool": 1}), None).unwrap_err().contains("must be thinner than the flat clearing tool"));
    apply(&mut job, "vcarve", &json!({"sketch": "PlateProfile", "name": "panel", "tool": 3, "depth": 3, "clear_tool": 1}), None).unwrap();
    let before = build(&job, &sketches(), "x").unwrap();
    apply(&mut job, "vcarve", &json!({"id": "op1", "rest_tool": 2}), None).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    println!("{:?}\n{}", b.warnings, b.picture.lines().filter(|l| l.contains("panel")).collect::<Vec<_>>().join("\n"));
    let text = &b.program.text;
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("no {what}"));
    assert!(at("(Operation: panel: flat clearing)") < at("(Operation: panel: rest cuts)") && at("(Operation: panel: rest cuts)") < at("(Operation: panel)"));
    // the clearing and the carving are cut as before; only the rest cuts are new
    let cuts_of = |t: &str, op: &str| -> Vec<String> {
        t.split_once(&format!("(Operation: {op})")).unwrap().1.lines().take_while(|l| !l.starts_with("(Operation")).filter(|l| l.starts_with("G1") || l.starts_with("G2") || l.starts_with("G3")).map(String::from).collect()
    };
    assert_eq!(cuts_of(text, "panel"), cuts_of(&before.program.text, "panel"));
    assert_eq!(cuts_of(text, "panel: flat clearing"), cuts_of(&before.program.text, "panel: flat clearing"));
    assert!(b.warnings.iter().any(|w| w.contains("keep a fillet the size of the rest tool")), "{:?}", b.warnings);
    assert!(b.program.cut_mm > before.program.cut_mm && b.program.cut_mm - before.program.cut_mm < 0.3 * before.program.cut_mm);
}

/// A 30 x 20 mm block whose top slopes from 6 mm high at X0 to 10 mm at X30, as two triangles.
fn wedge() -> HashMap<String, Mesh> {
    let positions = vec![[0.0, 0.0, 6.0], [30.0, 0.0, 10.0], [30.0, 20.0, 10.0], [0.0, 20.0, 6.0]];
    HashMap::from([(String::new(), Mesh { positions, triangles: vec![[0, 1, 2], [0, 2, 3]], tolerance: 0.0 })])
}

#[test]
fn a_job_too_big_for_one_file_is_written_in_parts() {
    use router_cam_core::gcode::MAX_FILE;
    use router_cam_core::preview::MAX_BYTES;
    // a 120 x 90 mm block, its top sloping and covered in small bumps, so that nothing in its path is straight
    let (nx, ny) = (401usize, 301usize);
    let z = |i: usize, j: usize| 12.0 - i as f64 * 0.015 + (i as f64 * 0.45).sin() * (j as f64 * 0.4).cos();
    let positions = (0..ny).flat_map(|j| (0..nx).map(move |i| [i as f64 * 0.3, j as f64 * 0.3, z(i, j)])).collect();
    let triangles = (0..ny - 1).flat_map(|j| (0..nx - 1).map(move |i| (j * nx + i) as u32)).flat_map(|a| [[a, a + 1, a + nx as u32], [a + 1, a + 1 + nx as u32, a + nx as u32]]).collect();
    let bodies = HashMap::from([(String::new(), Mesh { positions, triangles, tolerance: 0.0 })]);
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 2}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "bumps", "tool": 2, "rough_tool": 1, "stepover": 0.1}), None).unwrap();
    apply(&mut job, "setup", &json!({"file": "bumps.nc"}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &bodies, "x").unwrap();
    let names: Vec<&str> = b.files.iter().map(|f| f.0.as_str()).collect();
    assert!(names.len() > 2 && names[0] == "bumps-1-T1.nc" && names[1] == "bumps-2-T2-part1.nc" && names[2] == "bumps-2-T2-part2.nc", "{names:?}");
    assert!(b.files.iter().all(|f| f.1.len() <= MAX_FILE) && b.files.len() == b.file_tops.len());
    assert!(b.picture.len() <= MAX_BYTES, "{}", b.picture.len());
    assert!(b.files[1].1.contains("(Fit this tool and zero Z on the stock before running)"));
    assert!(b.files[2].1.contains("(Carries on from part 1: leave the tool, the stock and the zeros as they were for it)"));
    assert!(b.warnings.iter().any(|w| w.contains("run bumps-2-T2-part1.nc to bumps-2-T2-part")), "{:?}", b.warnings);
    // one file for all tools: a part says which tool it starts with
    apply(&mut job, "setup", &json!({"split_tools": false}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &bodies, "x").unwrap();
    assert!(b.files.len() > 1 && b.files[0].0 == "bumps-part1.nc", "{}", b.files[0].0);
    assert!(b.files[1..].iter().all(|f| f.1.contains("(Carries on from part ")));
}

#[test]
fn a_relief_is_roughed_and_carved_from_a_body() {
    let mut job = default_job();
    // a ball nose is a tool type of its own, for reliefs only
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 3}), None).unwrap();
    apply(&mut job, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7}), None).unwrap();
    assert_eq!(job["tools"][1]["name"], "3 mm ball nose");
    assert!(apply(&mut job, "tool", &json!({"number": 4, "kind": "bull nose"}), None).unwrap_err().contains("an end mill, a v-bit, a ball nose, a tapered ball nose, a bowl bit or a roundover bit"));
    assert!(apply(&mut job, "pocket", &json!({"sketch": "PlateProfile", "tool": 2}), None).unwrap_err().contains("is a ball nose, which is for carving a relief"));
    assert!(apply(&mut job, "relief", &json!({"tool": 3}), None).unwrap_err().contains("is a V-bit; a relief is carved with a ball nose, or an end mill"));
    assert!(apply(&mut job, "relief", &json!({"tool": 2, "rough_tool": 3}), None).unwrap_err().contains("roughing needs an end mill or a ball nose"));
    assert!(apply(&mut job, "relief", &json!({"tool": 2, "rough_tool": 9}), None).unwrap_err().contains("there is no tool 9 to rough with"));
    // it needs no sketch, and asks for the body it names ("" is the first)
    apply(&mut job, "relief", &json!({"name": "slope", "tool": 2, "rough_tool": 1, "stepover": 0.2}), None).unwrap();
    assert_eq!(job["ops"][0]["shapes"], "model");
    assert!(sketches_needed(&job).is_empty());
    assert_eq!(bodies_needed(&job), vec![String::new()]);
    assert!(build(&job, &HashMap::new(), "x").err().unwrap().contains("slope: the design has no body to carve"));
    assert!(apply(&mut job, "remove_tool", &json!({"row": "t1"}), None).unwrap_err().contains("tool 1 is used by an operation"), "a roughing tool is in use");

    let b = build_with(&job, &HashMap::new(), &wedge(), "x").unwrap();
    // the drawn path is lifted to the model's top, which is not at the design's Z 0
    assert_eq!(b.model_top, 10.0);
    assert_eq!(build(&plate_job(), &sketches(), "x").unwrap().model_top, 0.0, "a job cut from sketches is drawn where it is");
    let text = &b.program.text;
    println!("{:?}\n{}", b.warnings, text.lines().filter(|l| l.starts_with('(')).collect::<Vec<_>>().join("\n"));
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("no {what}"));
    assert!(at("(Operation: slope: roughing)") < at("(Operation: slope)"));
    assert!(b.picture.contains("3.99 mm deep, passes 0.6 mm apart, ridges about 0.030 mm"), "what the carving is, in the drawing's list: {}", b.picture.lines().filter(|l| l.contains("slope")).collect::<Vec<_>>().join("\n"));
    // Z0 is the model's highest point: nothing goes below the low end of the slope (a 3 mm ball
    // there sits 6 + 1.5 (1 / cos - 1) = 6.013 mm up, the slope rising 4 in 30), and the
    // ball's tip touches Z0 along the high edge
    let zs: Vec<f64> = text.lines().filter(|l| l.starts_with("G1")).filter_map(|l| l.split_whitespace().find(|w| w.starts_with('Z')).and_then(|w| w[1..].parse().ok())).collect();
    let (low, high) = zs.iter().fold((f64::MAX, f64::MIN), |a, z| (a.0.min(*z), a.1.max(*z)));
    assert!((low + 3.987).abs() < 0.005 && high.abs() < 1e-9, "{low} {high}");
    // the stock is the model's box, and the cuts stay on it
    assert_eq!(b.limits.bounds, [0.0, 0.0, 30.0, 20.0]);
    // a big mesh is read in full only where a relief of that body asks for it
    assert!(!mesh_in_full(&job, ""));
    let mut full = job.clone();
    apply(&mut full, "relief", &json!({"id": "op1", "big_mesh": true}), None).unwrap();
    assert!(mesh_in_full(&full, "") && !mesh_in_full(&full, "Other"));
    apply(&mut full, "relief", &json!({"id": "op1", "depth": 0}), None).unwrap();
    assert!(mesh_in_full(&full, ""), "another edit keeps it");
    // a model deeper than the stock is refused, unless the cut is held to a depth
    apply(&mut job, "setup", &json!({"thickness": 3}), None).unwrap();
    assert!(build_with(&job, &HashMap::new(), &wedge(), "x").err().unwrap().contains("goes 4 mm down from its highest point, more than the 3 mm stock"));
    apply(&mut job, "relief", &json!({"id": "op1", "depth": 2.5}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &wedge(), "x").unwrap();
    assert!(b.picture.contains("2.5 mm deep"));
    // an end mill carves too, with a warning about the steps it leaves
    apply(&mut job, "relief", &json!({"id": "op1", "tool": 1, "rough_tool": 0}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &wedge(), "x").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("a flat end mill leaves steps")), "{:?}", b.warnings);
    // a job that would take too long to work out on the 0.1 mm grid is followed more coarsely, and says so
    let mut big = wedge();
    for p in big.get_mut("").unwrap().positions.iter_mut() {
        *p = [p[0] * 5.0, p[1] * 5.0, p[2]];
    }
    apply(&mut job, "tool", &json!({"number": 4, "kind": "ball nose", "diameter": 6}), None).unwrap();
    apply(&mut job, "setup", &json!({"thickness": 18}), None).unwrap();
    apply(&mut job, "relief", &json!({"id": "op1", "tool": 4, "depth": 0, "stepover": 0.02}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &big, "x").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("followed on a 0.2") && w.contains("not 0.1")), "{:?}", b.warnings);
}

#[test]
fn every_built_job_is_simulated() {
    let b = build(&plate_job(), &sketches(), "x").unwrap();
    let s = &b.simulated;
    // four 6 mm holes, a pocket 6 mm deep, a 30 mm bore on tabs and the cut-out, in 18 mm stock
    assert!(s.crashes.is_empty());
    assert!((s.deepest - 18.0).abs() < 1e-6, "{}", s.deepest);
    assert!(s.through_cm2 > 30.0 && s.through_cm2 < 50.0, "{}", s.through_cm2);
    assert!(s.removed_cm3 > 90.0 && s.removed_cm3 < 115.0, "{}", s.removed_cm3);
    assert!(b.simulated_line().starts_with(&format!("{} cm\u{b3} of wood removed, deepest 18 mm, ", (s.removed_cm3 * 10.0).round() / 10.0)), "{}", b.simulated_line());
    assert_eq!(b.cut_picture_file(), "part-cut.png");
    let png = b.cut_picture();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']) && png.len() < 1_048_576);
    // the pocket's floor is 6 mm down in the simulated board (its middle, clear of the island sketch's shapes)
    let k = &s.stock;
    let depths: Vec<i64> = k.h.iter().map(|z| (-z * 100.0).round() as i64).collect();
    assert!(depths.iter().filter(|d| **d == 600).count() as f64 * k.cell * k.cell > 500.0, "a floor of some size at 6 mm");
    // a board whose size is given is simulated as that board, no more
    let mut job = plate_job();
    apply(&mut job, "setup", &json!({"length": 220, "width": 140, "origin": "lower left"}), None).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    let k = &b.simulated.stock;
    assert!((k.nx as f64 * k.cell - 220.0).abs() < 2.0 * k.cell && (k.ny as f64 * k.cell - 140.0).abs() < 2.0 * k.cell);
    assert_eq!(summary(&b)["Simulated"], json!(b.simulated_line()));
}

/// A sketch of rectangles (min x, min y, max x, max y), as the app describes one.
fn rect_sketch(rects: &[[f64; 4]]) -> Value {
    let (mut curves, mut profiles) = (Vec::new(), Vec::new());
    for (n, r) in rects.iter().enumerate() {
        let c = [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]];
        let ids: Vec<String> = (0..4).map(|k| format!("l{}", n * 4 + k + 1)).collect();
        for k in 0..4 {
            curves.push(json!({"id": ids[k], "type": "line", "start_at": c[k], "end_at": c[(k + 1) % 4]}));
        }
        profiles.push(json!({"curves": ids, "holes": []}));
    }
    json!({"curves": curves, "profiles": profiles})
}

/// Where the cutting moves of one operation go, in X and Y: (min x, min y, max x, max y).
fn cut_extent(text: &str, op: &str) -> [f64; 4] {
    let part = text.split_once(&format!("(Operation: {op})")).unwrap_or_else(|| panic!("no {op}")).1;
    let (mut x, mut y) = (f64::NAN, f64::NAN);
    let mut e = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for l in part.lines().take_while(|l| !l.starts_with("(Operation") && !l.starts_with("M5")) {
        for w in l.split_whitespace() {
            match w.as_bytes()[0] {
                b'X' => x = w[1..].parse().unwrap(),
                b'Y' => y = w[1..].parse().unwrap(),
                _ => {}
            }
        }
        if l.starts_with("G1") || l.starts_with("G2") || l.starts_with("G3") {
            e = [e[0].min(x), e[1].min(y), e[2].max(x), e[3].max(y)];
        }
    }
    e
}

#[test]
fn a_relief_keeps_to_a_boundary_sketch() {
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 3}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "slope", "tool": 2, "rough_tool": 1, "stepover": 0.2}), None).unwrap();
    assert_eq!(job["ops"][0]["boundary"], "");
    assert_eq!(job["ops"][0]["boundary_edge"], "inside the line");
    let open = build_with(&job, &HashMap::new(), &wedge(), "x").unwrap();

    // the boundary is a sketch of the design, read with the others
    apply(&mut job, "relief", &json!({"id": "op1", "boundary": "Edge"}), None).unwrap();
    assert_eq!(sketches_needed(&job), vec!["Edge".to_string()]);
    assert!(build_with(&job, &HashMap::new(), &wedge(), "x").err().unwrap().contains("the design has no sketch named Edge"));
    assert!(apply(&mut job, "relief", &json!({"id": "op1", "boundary_edge": "outside"}), None).unwrap_err().contains("inside the line or on the line"));
    let sk = |rects: &[[f64; 4]]| HashMap::from([("Edge".to_string(), rect_sketch(rects))]);
    let within = |e: [f64; 4], lim: [f64; 4]| e[0] >= lim[0] - 0.011 && e[1] >= lim[1] - 0.011 && e[2] <= lim[2] + 0.011 && e[3] <= lim[3] + 0.011;

    // inside the line: no tool's edge crosses it (3 mm ball, 6 mm end mill), and the ball comes right up to it
    let b = build_with(&job, &sk(&[[5.0, 4.0, 25.0, 16.0]]), &wedge(), "x").unwrap();
    println!("{:?}\n{}", b.warnings, b.picture.lines().filter(|l| l.contains("slope")).collect::<Vec<_>>().join("\n"));
    let (f, r) = (cut_extent(&b.program.text, "slope"), cut_extent(&b.program.text, "slope: roughing"));
    assert!(within(f, [6.5, 5.5, 23.5, 14.5]), "{f:?}");
    assert!(within(r, [8.0, 7.0, 22.0, 13.0]), "{r:?}");
    assert!(f[0] < 6.511 && f[1] < 5.511 && f[2] > 23.489 && f[3] > 14.489, "{f:?}");
    assert!(r[0] < 8.011 && r[1] < 7.011 && r[2] > 21.989 && r[3] > 12.989, "{r:?}");
    assert!(b.picture.contains("kept to Edge (40% of the model)"), "{}", b.picture.lines().filter(|l| l.contains("slope")).collect::<Vec<_>>().join("\n"));
    assert!(b.program.cut_mm < 0.5 * open.program.cut_mm);
    assert!(b.simulated.crashes.is_empty());
    // the stock is still the model's box
    assert_eq!(b.limits.bounds, [0.0, 0.0, 30.0, 20.0]);

    // on the line: the ball's centre runs to the line, and the end mill's edge goes no further than the ball's
    apply(&mut job, "relief", &json!({"id": "op1", "boundary_edge": "on the line"}), None).unwrap();
    let b = build_with(&job, &sk(&[[5.0, 4.0, 25.0, 16.0]]), &wedge(), "x").unwrap();
    let (f, r) = (cut_extent(&b.program.text, "slope"), cut_extent(&b.program.text, "slope: roughing"));
    assert!(within(f, [5.0, 4.0, 25.0, 16.0]) && f[0] < 5.011 && f[1] < 4.011 && f[2] > 24.989 && f[3] > 15.989, "the cuts run along all four sides: {f:?}");
    // (at the high end of the slope there is less than the allowance to take off, so roughing stops short of it)
    assert!(r[0] < 6.511 && r[1] < 5.511 && r[3] > 14.489, "{r:?}");
    assert!(within(r, [6.5, 5.5, 23.5, 14.5]), "{r:?}");

    // a part of the boundary too narrow for the roughing tool: said, with how deep the finishing tool then cuts
    apply(&mut job, "relief", &json!({"id": "op1", "boundary_edge": "inside the line"}), None).unwrap();
    let b = build_with(&job, &sk(&[[10.0, 4.0, 25.0, 16.0], [1.0, 2.0, 5.0, 18.0]]), &wedge(), "x").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("tool 1 cannot rough everywhere inside the boundary") && w.contains("mm deep there in one pass")), "{:?}", b.warnings);
    let f = cut_extent(&b.program.text, "slope");
    assert!(within(f, [2.5, 3.5, 23.5, 16.5]) && f[0] < 2.61, "{f:?}");

    // a sketch drawn on the model's top, with its own origin and its X the other way: placed by its plane
    let mut on_top = rect_sketch(&[[-23.0, 3.0, -3.0, 15.0]]);
    on_top["world_plane"] = json!({"origin": [2.0, 1.0, 10.0], "x_dir": [-1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]});
    let b = build_with(&job, &HashMap::from([("Edge".to_string(), on_top.clone())]), &wedge(), "x").unwrap();
    let f = cut_extent(&b.program.text, "slope");
    assert!(within(f, [6.5, 5.5, 23.5, 14.5]) && f[0] < 6.61 && f[2] > 23.39, "{f:?}");
    on_top["world_plane"]["y_dir"] = json!([0.0, 0.0, 1.0]);
    assert!(build_with(&job, &HashMap::from([("Edge".to_string(), on_top)]), &wedge(), "x").err().unwrap().contains("sketch Edge is not drawn level"));
    // a boundary clear of the model leaves nothing to carve
    assert!(build_with(&job, &sk(&[[40.0, 4.0, 60.0, 16.0]]), &wedge(), "x").err().unwrap().contains("slope: the boundary leaves the tool nowhere to go on the model"));
    // "none" takes the boundary away again; an empty field leaves it
    apply(&mut job, "relief", &json!({"id": "op1", "boundary": ""}), None).unwrap();
    assert_eq!(job["ops"][0]["boundary"], "Edge");
    apply(&mut job, "relief", &json!({"id": "op1", "boundary": "None"}), None).unwrap();
    assert_eq!(job["ops"][0]["boundary"], "");
    assert!(sketches_needed(&job).is_empty());
    assert_eq!(build_with(&job, &HashMap::new(), &wedge(), "x").unwrap().program.text, open.program.text);
}

/// A machine with a tool changer and a tool setter: the job is one file, Z is zeroed once, the
/// file says which tools it needs, and after each change the tool comes down only over the work.
#[test]
fn a_tool_changer_gets_one_file_and_comes_down_only_over_the_work() {
    let mut job = plate_job();
    apply(&mut job, "setup", &json!({"atc": true}), None).unwrap(); // "one file per tool" is still on: the changer overrides it
    assert_eq!(job["stock"]["split_tools"], true);
    let b = build(&job, &sketches(), "plate").unwrap();
    assert_eq!(b.files.len(), 1);
    assert_eq!(b.files[0].0, "part.nc");
    assert_eq!(b.files[0].1, b.program.text);
    let text = &b.program.text;
    assert!(text.contains("(For a tool changer with a tool setter. Zero Z once, on the stock, with a tool the machine has measured)"), "{}", &text[..600]);
    assert!(text.contains("(Tool numbers are those of the controller's tool table:)"));
    assert!(text.contains("(  T1 = 6 mm end mill, 6 mm)") && text.contains("(  T2 = 3.175 mm end mill, 3.175 mm)"), "{}", &text[..600]);
    assert_eq!(text.matches(" mm)\r\n(  T").count() + 1, 2, "each tool listed once");
    assert!(!text.contains("Fit this tool"));
    // nothing the controller's own list of codes lacks, and no pause that would stop the changer
    for word in ["G43", "G49", "M0\r", "M1\r", "M98"] {
        assert!(!text.contains(word), "{word}");
    }
    let l: Vec<&str> = text.lines().collect();
    let changes: Vec<usize> = (0..l.len()).filter(|i| l[*i] == "M6").collect();
    assert_eq!(changes.len(), 3);
    for (k, &i) in changes.iter().enumerate() {
        assert!(l[i - 1].starts_with('T') && l[i - 1][1..].parse::<u32>().is_ok(), "{}", l[i - 1]);
        if k > 0 {
            // spindle off and fully up before the change
            assert_eq!((l[i - 4], l[i - 3]), ("M5", "G53 G0 Z0"));
        }
        // after it: fully up, spindle on, sideways to the work, and only then down
        assert_eq!(l[i + 1], "G53 G0 Z0");
        assert!(l[i + 2].starts_with("M3 S"));
        let moves: Vec<&str> = l[i + 3..].iter().copied().filter(|x| x.starts_with('G')).take(2).collect();
        assert!(moves[0].starts_with("G0 X") && moves[0].contains(" Y") && !moves[0].contains('Z'), "{}", moves[0]);
        assert!(moves[1].starts_with("G0 Z"), "{}", moves[1]);
    }
    assert_eq!(summary(&b)["Tool changes"], "2");
    // the setting stays when something else in the setup is changed
    apply(&mut job, "setup", &json!({"file": "plate.nc"}), None).unwrap();
    assert_eq!(job["stock"]["atc"], true);
    // on the bed, the note says so
    apply(&mut job, "setup", &json!({"z_zero": "machine bed"}), None).unwrap();
    let bed = build(&job, &sketches(), "plate").unwrap();
    assert!(bed.program.text.contains("Zero Z once, on the machine bed,"));
    assert_eq!(bed.files.len(), 1);

    // without a changer, in one file: the vendor post's order (up to the safe height after M6) is kept
    let mut whole = plate_job();
    apply(&mut whole, "setup", &json!({"split_tools": false}), None).unwrap();
    assert_eq!(whole["stock"]["atc"], false);
    let w = build(&whole, &sketches(), "plate").unwrap();
    let l: Vec<&str> = w.program.text.lines().collect();
    for i in (0..l.len()).filter(|i| l[*i] == "M6") {
        assert_eq!(l[i + 1], "G0 Z10.000");
        // and the way back to the work is always written in full, X and Y both
        let back = l[i + 2..].iter().find(|x| x.starts_with("G0 X")).unwrap();
        assert!(back.contains(" Y"), "{back}");
    }
    assert!(!w.program.text.contains("tool changer"));
}

#[test]
fn a_tapered_ball_nose_is_a_tool_for_reliefs() {
    let mut job = default_job();
    // its ball sets the starting numbers, not the width of its shank
    apply(&mut job, "tool", &json!({"number": 2, "kind": "tapered ball nose", "diameter": 6.35, "tip_radius": 0.5, "taper": 4.82}), None).unwrap();
    let t = job["tools"][1].clone();
    assert_eq!((t["name"].as_str(), t["feed"].as_f64(), t["plunge"].as_f64(), t["stepdown"].as_f64()), (Some("R0.5 tapered ball nose"), Some(400.0), Some(250.0), Some(0.4)));
    let id = t["id"].as_str().unwrap().to_string();
    // changing one number keeps the others; a material is filled in again when the tip changes
    apply(&mut job, "tool", &json!({"id": id, "material": "hardwood"}), None).unwrap();
    let first = job["tools"][1]["feed"].as_f64().unwrap();
    apply(&mut job, "tool", &json!({"id": id, "tip_radius": 1}), None).unwrap();
    assert_eq!((job["tools"][1]["taper"].as_f64(), job["tools"][1]["tip_radius"].as_f64()), (Some(4.82), Some(1.0)));
    assert!(job["tools"][1]["feed"].as_f64().unwrap() > first);
    for (bad, why) in [(json!({"tip_radius": 3.3}), "wider above its tip"), (json!({"taper": 0}), "taper must be"), (json!({"tip_radius": 0}), "tip_radius must be")] {
        let mut p = bad.clone();
        p["id"] = json!(id);
        let e = apply(&mut job, "tool", &p, None).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    // an ordinary tool has neither
    apply(&mut job, "tool", &json!({"number": 3, "diameter": 3, "tip_radius": 1, "taper": 5}), None).unwrap();
    assert!(job["tools"][2]["tip_radius"].is_null() && job["tools"][2]["taper"].is_null());
    assert!(apply(&mut job, "pocket", &json!({"sketch": "PlateProfile", "tool": 2}), None).unwrap_err().contains("is a ball nose, which is for carving a relief"));
    assert!(apply(&mut job, "vcarve", &json!({"sketch": "PlateProfile", "tool": 2}), None).is_err());

    apply(&mut job, "relief", &json!({"name": "slope", "tool": 2, "rough_tool": 1, "stepover": 0.1}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &wedge(), "x").unwrap();
    assert!(b.picture.contains("passes 0.2 mm apart, ridges about 0.005 mm"), "a tenth of its ball");
    assert!(b.files.len() == 2 && b.files[1].1.contains("R0.5 tapered ball nose"), "{:?}", b.files.iter().map(|f| &f.0).collect::<Vec<_>>());
    assert!(!b.warnings.iter().any(|w| w.contains("is fast for") || w.contains("in one pass")), "{:?}", b.warnings);
    // a feed for a thick tool, and nothing roughed first
    apply(&mut job, "tool", &json!({"id": id, "feed": 2500, "stepdown": 10}), None).unwrap();
    apply(&mut job, "relief", &json!({"id": "op1", "rough_tool": 0}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &wedge(), "x").unwrap();
    assert!(b.warnings.iter().any(|w| w.contains("is fast for a tapered ball nose with a 1 mm tip radius; about 850 is usual")), "{:?}", b.warnings);
}

/// How high the wood stands in a finished job.
fn wood(b: &router_cam_core::camjob::Built, x: f64, y: f64) -> f64 {
    let s = &b.simulated.stock;
    s.h[(((y - s.y0) / s.cell) as usize) * s.nx + ((x - s.x0) / s.cell) as usize] as f64
}

/// How far a point is from the sides of a closed shape.
fn from_sides(shape: &[[f64; 2]], p: [f64; 2]) -> f64 {
    let n = shape.len();
    (0..n).map(|i| {
        let (a, b) = (shape[i], shape[(i + 1) % n]);
        let (d, e) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
        let t = ((e[0] * d[0] + e[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
        (e[0] - t * d[0]).hypot(e[1] - t * d[1])
    }).fold(f64::MAX, f64::min)
}

#[test]
fn a_bowl_bit_pockets_a_tray_with_a_flat_floor_rounded_into_the_wall() {
    let mut sk = HashMap::new();
    sk.insert("Joint".to_string(), serde_json::from_str::<Value>(include_str!("joint-sketch.json")).unwrap());
    let slot = [[30.0, 15.0], [70.0, 15.0], [70.0, 27.0], [30.0, 27.0]]; // the sketch's own slot
    for (depth, corner, d) in [(6.0f64, 2.0f64, 8.0f64), (1.0, 2.0, 8.0), (6.0, 3.9, 8.0), (3.0, 0.5, 6.0)] {
        let mut job = default_job();
        apply(&mut job, "tool", &json!({"number": 2, "kind": "bowl bit", "diameter": d, "corner_radius": corner, "stepover": 0.5}), None).unwrap();
        apply(&mut job, "pocket", &json!({"name": "tray", "depth": depth, "tool": 2, "sketch": "Joint"}), None).unwrap();
        let b = build(&job, &sk, "tray").unwrap();
        assert!(b.picture.contains(&format!("the floor rounded up to the wall, R{corner}")), "{}", b.picture);
        let c = b.simulated.stock.cell;
        let (mut y, mut ridge) = (10.0 + c / 2.0, 0.0f64);
        while y < 32.0 {
            let mut x = 25.0 + c / 2.0;
            while x < 75.0 {
                let z = wood(&b, x, y);
                let inside = x > 30.0 && x < 70.0 && y > 15.0 && y < 27.0;
                let off = from_sides(&slot, [x, y]);
                if !inside {
                    assert!(z == 0.0 || off < c, "cut outside the line at {x} {y}: {z}");
                } else if (x - 30.0).min(70.0 - x) > d / 2.0 && off > 0.1 {
                    // along the long sides: the quarter circle, ending on the drawn line where the cut is shallow
                    let narrow = if depth < corner { corner - (2.0 * corner * depth - depth * depth).sqrt() } else { 0.0 };
                    let up = corner - narrow - off;
                    let want = if narrow + off < corner { (-depth + corner - (corner * corner - up * up).sqrt()).min(0.0) } else { -depth };
                    assert!(z > want - 0.03 * (1.0 + corner), "too deep at {x} {y}: {z} for {want}");
                    if off > corner {
                        ridge = ridge.max(z + depth);
                    }
                }
                x += c;
            }
            y += c;
        }
        // (a bit with next to no flat leaves a little more: its passes are no closer than 0.05 of its width)
        assert!(ridge < 0.03, "{depth} {corner}: {ridge}");
        // the wall's foot on the long side, at mid length
        let foot = wood(&b, 50.0, 15.0 + 0.3);
        assert!(foot > -depth + 0.02 && foot < 0.0, "{foot}");
    }
}

#[test]
fn a_bowl_bits_floor_is_flat_into_sharp_corners() {
    // a tray with two 28 degree corners, where passes the usual distance apart leave ridges
    let shape = [[0.0, 0.0], [120.0, 0.0], [60.0, 15.0 * 2.0]];
    let line = |i: usize| json!({"id": format!("l{i}"), "type": "line", "construction": false, "start": format!("l{i}.start"), "end": format!("l{i}.end"), "start_at": shape[i], "end_at": shape[(i + 1) % 3], "length": 1.0});
    let mut sk = serde_json::from_str::<Value>(include_str!("joint-sketch.json")).unwrap();
    sk["constraints"] = json!([]);
    sk["curves"] = json!([line(0), line(1), line(2)]);
    let frame = [[-10.0, -10.0], [130.0, -10.0], [130.0, 40.0], [-10.0, 40.0]];
    for i in 0..4 {
        let l = json!({"id": format!("f{i}"), "type": "line", "construction": false, "start": format!("f{i}.start"), "end": format!("f{i}.end"), "start_at": frame[i], "end_at": frame[(i + 1) % 4], "length": 1.0});
        sk["curves"].as_array_mut().unwrap().push(l);
    }
    sk["profiles"] = json!([
        {"area_mm2": 5200.0, "centroid_sketch": [60.0, 15.0], "curves": ["f0", "f1", "f2", "f3"], "holes": [["l0", "l1", "l2"]], "index": 0},
        {"area_mm2": 1800.0, "centroid_sketch": [60.0, 10.0], "curves": ["l0", "l1", "l2"], "holes": [], "index": 1}
    ]);
    let sk = HashMap::from([("Tray".to_string(), sk)]);
    let mut job = default_job();
    let bit = json!({"number": 2, "kind": "bowl bit", "diameter": 12.7, "corner_radius": 3.175, "stepover": 0.4});
    apply(&mut job, "tool", &bit, None).unwrap();
    apply(&mut job, "pocket", &json!({"name": "tray", "depth": 5, "tool": 2, "sketch": "Tray"}), None).unwrap();
    let b = build(&job, &sk, "tray").unwrap();
    // everywhere along the middle of the corner that the bit's flat can stand on
    let mut x = 28.0;
    while x < 60.0 {
        let y = x * (30.0f64.atan2(60.0) / 2.0).tan();
        assert!((wood(&b, x, y) + 5.0).abs() < 0.02, "{x} {y}: {}", wood(&b, x, y));
        x += 0.1;
    }
}

#[test]
fn a_thinner_bowl_bit_finishes_a_trays_corners_and_others_are_refused() {
    let mut sk = HashMap::new();
    sk.insert("Joint".to_string(), serde_json::from_str::<Value>(include_str!("joint-sketch.json")).unwrap());
    let s = Some("Joint");
    let mut job = default_job();
    let tool = |job: &mut Value, p: Value| apply(job, "tool", &p, None);
    // rounded all the way in, it is a ball nose
    assert!(tool(&mut job, json!({"kind": "bowl bit", "diameter": 12, "corner_radius": 6})).unwrap_err().contains("is a ball nose"));
    tool(&mut job, json!({"number": 2, "kind": "bowl bit", "diameter": 10, "corner_radius": 1.5})).unwrap();
    tool(&mut job, json!({"number": 3, "kind": "bowl bit", "diameter": 5, "corner_radius": 1.5})).unwrap();
    tool(&mut job, json!({"number": 4, "kind": "bowl bit", "diameter": 5, "corner_radius": 1})).unwrap();
    tool(&mut job, json!({"number": 5, "kind": "v-bit"})).unwrap();
    tool(&mut job, json!({"number": 6, "kind": "ball nose", "diameter": 5})).unwrap();
    assert_eq!(job["tools"][1]["name"], "10 mm bowl bit");
    let no = |job: &Value, entry: &str, p: Value| apply(&mut job.clone(), entry, &p, s).unwrap_err();
    for (entry, needs) in [("profile", "an end mill"), ("drill", "an end mill"), ("vcarve", "a V-bit"), ("chamfer", "a V-bit or a roundover bit"), ("facing", "an end mill"), ("relief", "a ball nose, or an end mill")] {
        assert_eq!(no(&job, entry, json!({"tool": 2})), format!("tool 2 is a bowl bit, which is for pockets with a rounded floor and for grooves; a {entry} needs {needs}"));
    }
    assert!(no(&job, "pocket", json!({"tool": 2, "through": true})).contains("do not cut cleanly through"));
    assert!(no(&job, "pocket", json!({"tool": 2, "corners": "dogbone"})).contains("parts with square edges"));
    assert!(no(&job, "pocket", json!({"tool": 1, "rest_tool": 3})).contains("tool 3 is a bowl bit; rest cuts need an end mill"));
    assert!(no(&job, "pocket", json!({"tool": 1, "rest_tool": 6})).contains("tool 6 is a ball nose; rest cuts need an end mill"));
    assert!(no(&job, "pocket", json!({"tool": 2, "rest_tool": 1})).contains("a thinner bowl bit with the same corner radius, 1.5 mm"));
    assert!(no(&job, "pocket", json!({"tool": 2, "rest_tool": 4})).contains("a thinner bowl bit with the same corner radius, 1.5 mm"));
    assert!(no(&job, "vcarve", json!({"tool": 5, "clear_tool": 2})).contains("tool 2 is a bowl bit; flat clearing needs an end mill"));
    assert!(no(&job, "vcarve", json!({"tool": 5, "clear_tool": 6})).contains("tool 6 is a ball nose; flat clearing needs an end mill"));
    assert!(no(&job, "relief", json!({"tool": 6, "rough_tool": 2})).contains("tool 2 is a bowl bit; roughing needs"));

    apply(&mut job, "pocket", &json!({"name": "tray", "tool": 2, "depth": 4, "rest_tool": 3}), s).unwrap();
    let b = build(&job, &sk, "tray").unwrap();
    assert!(b.picture.contains("what the 10 mm tool left in 4 corners"), "{}", b.picture);
    // in the corner (30, 15), on the arc the 5 mm bit leaves: rounded there, flat behind it
    let at = |from: f64| wood(&b, 32.5 - from / 2f64.sqrt(), 17.5 - from / 2f64.sqrt());
    assert!((at(0.0) + 4.0).abs() < 0.001 && (at(0.9) + 4.0).abs() < 0.02, "{} {}", at(0.0), at(0.9));
    assert!(at(2.2) > -3.6 && at(2.2) < -2.0 && at(2.7) == 0.0, "{} {}", at(2.2), at(2.7));
    // no ridge where the two bits' cuts meet
    for k in 0..60 {
        let t = k as f64 * 0.1;
        assert!((wood(&b, 32.5 + t, 17.5 + t * 0.5) + 4.0).abs() < 0.02, "{t}");
    }
    // a tool changed under a job is caught when it is worked out
    let id = job["tools"][2]["id"].as_str().unwrap().to_string();
    apply(&mut job, "tool", &json!({"id": id, "corner_radius": 1}), None).unwrap();
    assert!(build(&job, &sk, "tray").err().unwrap().starts_with("tray: after a bowl bit the rest tool must be"));
}

#[test]
fn a_ball_nose_engraves_a_round_groove() {
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 10}), None).unwrap();
    apply(&mut job, "engrave", &json!({"name": "juice groove", "sketch": "PlateProfile", "shapes": "round holes", "diameter": 30, "tool": 2, "depth": 4}), None).unwrap();
    let b = build(&job, &sketches(), "x").unwrap();
    assert!((b.simulated.deepest - 4.0).abs() < 0.01, "{}", b.simulated.deepest);
    // 4 mm deep, a 10 mm ball is 9.8 mm wide: a ring that wide along a 30 mm circle, a part of a circle in section
    let area = 25.0 * (0.2f64).acos() - 1.0 * (25.0f64 - 1.0).sqrt();
    let volume = area * std::f64::consts::PI * 30.0 / 1000.0;
    assert!((b.simulated.removed_cm3 - volume).abs() < 0.03 * volume, "{} {volume}", b.simulated.removed_cm3);
}

#[test]
fn a_roundover_bit_rounds_the_edges_of_a_part_over() {
    let mut sk = HashMap::new();
    sk.insert("Lines".to_string(), serde_json::from_str::<Value>(include_str!("lines-sketch.json")).unwrap());
    sk.extend(sketches());
    for (d, r) in [(12.7, 6.35f64), (12.0, 3.0)] {
        let mut job = default_job();
        apply(&mut job, "tool", &json!({"number": 2, "kind": "roundover bit", "diameter": d, "round_radius": r}), None).unwrap();
        // the width asked for is a V-bit's: this bit leaves its own radius
        assert_eq!(apply(&mut job, "chamfer", &json!({"tool": 2, "sketch": "Lines", "width": 40}), None).unwrap(), "round over outlines");
        let b = build(&job, &sk, "x").unwrap();
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
        assert!(b.picture.contains(&format!("(chamfer, the edge rounded over, R{r};")), "{}", b.picture);
        // the 120 x 40 board: a quarter circle in from every side, corners too, the rest untouched
        let c = b.simulated.stock.cell;
        let round = |e: f64| if e >= r { 0.0 } else { -r + (r * r - (r - e) * (r - e)).sqrt() };
        let (mut y, mut n) = (c / 2.0, 0);
        while y < 40.0 {
            let mut x = c / 2.0;
            while x < 120.0 {
                let e = x.min(120.0 - x).min(y).min(40.0 - y);
                if e > c {
                    // (a cell's middle is up to half a cell from the point asked for: the edge starts steep)
                    let z = wood(&b, x, y);
                    assert!(z > round(e - c / 2.0) - 0.01 && z < round(e + c / 2.0) + 0.01, "R{r} at {x} {y}: {z} for {}", round(e));
                    n += 1;
                }
                x += c;
            }
            y += c;
        }
        assert!(n > 10_000);
    }

    // the rim of a 30 mm hole, after the hole is cut: only its edge goes
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "roundover bit", "diameter": 10, "round_radius": 3}), None).unwrap();
    let hole = json!({"sketch": "PlateProfile", "shapes": "round holes", "diameter": 30});
    let with = |more: Value| { let mut p = hole.clone(); p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); p };
    apply(&mut job, "pocket", &with(json!({"depth": 8})), None).unwrap();
    let before = build(&job, &sk, "x").unwrap().simulated.removed_cm3;
    apply(&mut job, "chamfer", &with(json!({"tool": 2})), None).unwrap();
    let b = build(&job, &sk, "x").unwrap();
    // a ring whose section is a square less a quarter circle, its middle 0.223 of the radius in from the edge
    let section = 9.0 * (1.0 - std::f64::consts::FRAC_PI_4);
    let volume = section * 2.0 * std::f64::consts::PI * (15.0 + 0.2234 * 3.0) / 1000.0;
    assert!((b.simulated.removed_cm3 - before - volume).abs() < 0.03 * volume, "{} {volume}", b.simulated.removed_cm3 - before);

    assert!(!b.warnings.iter().any(|w| w.contains("small ledge")), "{:?}", b.warnings);
    // in a slot drawn with sharp corners, which a pocket leaves round, it leaves a ledge: said
    sk.insert("Joint".to_string(), serde_json::from_str::<Value>(include_str!("joint-sketch.json")).unwrap());
    let mut slot = job.clone();
    slot["ops"] = json!([]);
    apply(&mut slot, "chamfer", &json!({"tool": 2, "sketch": "Joint", "shapes": "inner shapes"}), None).unwrap();
    let w = build(&slot, &sk, "x").unwrap().warnings;
    assert!(w.len() == 1 && w[0].contains("leaves a small ledge there"), "{w:?}");

    // what it cannot do
    let s = Some("Lines");
    let no = |job: &Value, entry: &str, p: Value| apply(&mut job.clone(), entry, &p, s).unwrap_err();
    for entry in ["profile", "pocket", "engrave", "facing"] {
        assert_eq!(no(&job, entry, json!({"tool": 2})), format!("tool 2 is a roundover bit, which is for rounding edges over with a chamfer; a {entry} needs an end mill"));
    }
    assert!(no(&job, "relief", json!({"tool": 2})).contains("a relief needs a ball nose, or an end mill"));
    apply(&mut job, "tool", &json!({"number": 4, "kind": "roundover bit", "diameter": 4, "round_radius": 1}), None).unwrap();
    assert!(no(&job, "pocket", json!({"tool": 1, "rest_tool": 4})).contains("tool 4 is a roundover bit; rest cuts need an end mill"));
    assert!(no(&job, "tool", json!({"kind": "roundover bit", "diameter": 8, "round_radius": 5})).contains("R5 needs a diameter of 10 mm or more"));
    assert!(no(&job, "chamfer", json!({"tool": 1})).contains("a chamfer needs a V-bit"));
    apply(&mut job, "tool", &json!({"number": 3, "kind": "roundover bit", "diameter": 40, "round_radius": 20}), None).unwrap();
    assert!(no(&job, "chamfer", json!({"tool": 3})).contains("rounding over goes 20 mm deep, the bit's radius, more than the 18 mm stock"));
}

/// A board 200 x 100 x 18 mm, its corner on the sketch's origin, X0 Y0 on its lower left
/// corner: a pocket in the top, and one in the bottom drawn where it is seen from above.
fn two_sided_job() -> (Value, HashMap<String, Value>) {
    let sk = HashMap::from([("Top".to_string(), rect_sketch(&[[20.0, 20.0, 60.0, 50.0]])), ("Under".to_string(), rect_sketch(&[[120.0, 30.0, 170.0, 60.0]]))]);
    let mut job = default_job();
    apply(&mut job, "setup", &json!({"length": 200, "width": 100, "place": "corner at the sketch origin", "origin": "lower left", "file": "box.nc"}), None).unwrap();
    apply(&mut job, "profile", &json!({"name": "top pocket", "sketch": "Top", "depth": 5, "through": false}), None).unwrap();
    apply(&mut job, "profile", &json!({"name": "under pocket", "sketch": "Under", "depth": 4, "through": false, "face": "bottom"}), None).unwrap();
    (job, sk)
}

#[test]
fn a_board_is_cut_from_both_sides_the_bottom_mirrored() {
    use router_cam_core::camjob::{side_jobs, two_sided};
    let (mut job, sk) = two_sided_job();
    assert_eq!(job["ops"][0]["face"], "top");
    assert!(two_sided(&job));
    assert!(apply(&mut job, "inlay", &json!({"sketch": "Top", "face": "bottom", "tool": 1}), None).is_err());
    let sides = side_jobs(&job);
    assert_eq!(sides.iter().map(|j| j["stock"]["file"].as_str().unwrap()).collect::<Vec<_>>(), ["box-top.nc", "box-bottom.nc"]);
    let top = build(&sides[0], &sk, "x").unwrap();
    let bottom = build(&sides[1], &sk, "x").unwrap();
    // each side cuts only its own operations
    assert!(top.program.text.contains("(Operation: top pocket)") && !top.program.text.contains("under pocket"));
    assert!(bottom.program.text.contains("(Operation: under pocket)") && !bottom.program.text.contains("top pocket"));
    // the top as drawn; the bottom turned over left to right: X becomes 200 - X
    let e = cut_extent(&top.program.text, "top pocket");
    assert!((e[0] - 17.0).abs() < 0.01 && (e[2] - 63.0).abs() < 0.01 && (e[1] - 17.0).abs() < 0.01, "{e:?}");
    let e = cut_extent(&bottom.program.text, "under pocket");
    assert!((e[0] - 27.0).abs() < 0.01 && (e[2] - 83.0).abs() < 0.01 && (e[1] - 27.0).abs() < 0.01 && (e[3] - 63.0).abs() < 0.01, "{e:?}");
    assert!(lowest(&bottom.program.text) > -4.01 && lowest(&bottom.program.text) < -3.99);
    // what to do at the machine, in the G-code and for the panel
    assert!(top.turn.as_deref().unwrap().contains("Side 1 of 2") && top.turn.as_deref().unwrap().contains("run box-bottom.nc"), "{:?}", top.turn);
    assert!(bottom.turn.as_deref().unwrap().contains("its left edge going to the right; zero X and Y again on the stock's lower left corner as it now lies"), "{:?}", bottom.turn);
    assert!(bottom.program.text.contains("(Side 2 of 2, the bottom"));
    // drawn in the design, the bottom's cuts are back where they were drawn, up from the bottom face
    let p = bottom.placed([27.0, 40.0, -4.0]);
    assert!((p[0] - 173.0).abs() < 1e-9 && (p[1] - 40.0).abs() < 1e-9 && (p[2] - (-14.0)).abs() < 1e-9, "{p:?}");
    // turned over front to back instead: Y becomes 100 - Y
    apply(&mut job, "setup", &json!({"flip": "front to back"}), None).unwrap();
    let bottom = build(&side_jobs(&job)[1], &sk, "x").unwrap();
    let e = cut_extent(&bottom.program.text, "under pocket");
    assert!((e[0] - 117.0).abs() < 0.01 && (e[1] - 37.0).abs() < 0.01 && (e[3] - 73.0).abs() < 0.01, "{e:?}");
    assert!(bottom.turn.as_deref().unwrap().contains("its front edge going to the back"));
    // a top faced first leaves the bottom that much thinner
    apply(&mut job, "facing", &json!({"name": "flatten", "tool": 1, "depth": 1}), None).unwrap();
    let bottom = build(&side_jobs(&job)[1], &sk, "x").unwrap();
    assert_eq!(bottom.limits.thickness, 17.0);
}

#[test]
fn a_job_cut_from_both_sides_must_be_found_again_after_turning_over() {
    let (mut job, sk) = two_sided_job();
    let side = |job: &Value| router_cam_core::camjob::side_jobs(job)[1].clone();
    apply(&mut job, "setup", &json!({"origin": "sketch origin"}), None).unwrap();
    assert!(build(&side(&job), &sk, "x").err().unwrap().contains("needs X0 Y0 at a corner or the centre of the stock"));
    apply(&mut job, "setup", &json!({"origin": "lower left", "length": 0, "width": 0}), None).unwrap();
    assert!(build(&side(&job), &sk, "x").err().unwrap().contains("needs the stock's length and width"));
    // a job cut from the top only is as it was
    let (mut job, _) = two_sided_job();
    apply(&mut job, "profile", &json!({"id": "op2", "face": "top"}), None).unwrap();
    assert_eq!(router_cam_core::camjob::side_jobs(&job).len(), 1);
    assert!(router_cam_core::camjob::side_jobs(&job)[0]["stock"]["cut_side"].is_null());
}

#[test]
fn alignment_pins_are_drilled_on_the_line_the_board_turns_over_about() {
    use router_cam_core::camjob::side_jobs;
    let (mut job, sk) = two_sided_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 6}), None).unwrap();
    assert!(apply(&mut job, "setup", &json!({"pin_tool": 2}), None).unwrap_err().contains("not an end mill"));
    apply(&mut job, "tool", &json!({"number": 3, "diameter": 6.35}), None).unwrap();
    apply(&mut job, "setup", &json!({"pin_tool": 3, "pin_depth": 8, "origin": "sketch origin"}), None).unwrap();
    let sides = side_jobs(&job);
    let top = build(&sides[0], &sk, "x").unwrap();
    let text = &top.program.text;
    // first, before the rest: through the board and 8 mm into the spoilboard, at X100, in the gaps
    // either side of the drawing (Y 17 to 63, as cut, in a board 100 deep)
    assert!(text.find("(Operation: alignment pins)").unwrap() < text.find("(Operation: top pocket)").unwrap());
    let pins: String = text.split_once("(Operation: alignment pins)").unwrap().1.split("(Operation").next().unwrap().to_string();
    assert!(pins.contains("X100.000 Y10.000") && pins.contains("G0 Y80.000") && pins.matches(" X").count() == 1, "{pins}");
    assert!((lowest(&pins) + 26.0).abs() < 1e-6, "{}", lowest(&pins));
    assert!(top.turn.as_deref().unwrap().contains("go 8 mm into the spoilboard") && top.turn.as_deref().unwrap().contains("6.35 mm dowels"));
    // the bottom goes onto them, the machine's zero left alone
    let bottom = build(&sides[1], &sk, "x").unwrap();
    assert!(!bottom.program.text.contains("alignment pins)"));
    assert!(bottom.turn.as_deref().unwrap().contains("onto 6.35 mm dowels in the alignment holes; X0 Y0 stays where it was"), "{:?}", bottom.turn);
    assert!(bottom.limits.max_overcut <= 1.0);
    // no room between the drawing and the board's edges
    apply(&mut job, "setup", &json!({"width": 70}), None).unwrap();
    assert!(build(&side_jobs(&job)[0], &sk, "x").err().unwrap().contains("no room for the alignment pins"));
}

#[test]
fn a_model_is_carved_from_both_sides() {
    use router_cam_core::camjob::side_jobs;
    // the wedge is 4 mm high (Z 6 to 10); in an 18 mm board its top is the board's top, so its
    // underside lies 14 mm above the board's bottom face
    let bodies = wedge();
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 3}), None).unwrap();
    apply(&mut job, "setup", &json!({"length": 100, "width": 50, "place": "corner at the sketch origin", "origin": "lower left"}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "upper", "tool": 2, "rough_tool": 1, "stepover": 0.2, "depth": 3}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "lower", "tool": 2, "rough_tool": 1, "stepover": 0.2, "depth": 16, "face": "bottom"}), None).unwrap();
    let sides = side_jobs(&job);
    let top = build_with(&sides[0], &HashMap::new(), &bodies, "x").unwrap();
    let bottom = build_with(&sides[1], &HashMap::new(), &bodies, "x").unwrap();
    // the top is carved 3 mm deep and this 16, in 18 mm: the model would come loose
    assert!(bottom.warnings.iter().any(|w| w.contains("the two sides meet") && w.contains("set this operation's Deepest cut to 14 mm")), "{:?}", bottom.warnings);
    assert!(bottom.files[0].1.contains("(Side 2 of 2, the bottom"), "the first file of the side says how the board lies");
    // from below, the model lies at X 70 to 100 (turned over left to right)
    let e = cut_extent(&bottom.program.text, "lower");
    println!("{e:?} lowest {}", lowest(&bottom.program.text));
    assert!((lowest(&bottom.program.text) + 16.0).abs() < 0.01);
    // its underside, a plane 14 mm (at X 0, now X 100) to 18 mm (at X 30, now 70) from the face
    for (x, want) in [(95.0, -14.0 - 4.0 * 5.0 / 30.0), (85.0, -14.0 - 4.0 * 15.0 / 30.0)] {
        let w = wood(&bottom, x, 10.0);
        println!("x {x}: {w} want {want}");
        assert!((w - want).abs() < 0.3, "{w} {want}");
    }
    // 10 mm from the bottom leaves 5 mm of wood between the floors; 13 leaves 2
    apply(&mut job, "relief", &json!({"id": "op2", "depth": 10}), None).unwrap();
    let w = build_with(&side_jobs(&job)[1], &HashMap::new(), &bodies, "x").unwrap().warnings;
    assert!(w.iter().any(|w| w.contains("a web 5 mm thick") && w.contains("to 14 mm to leave 1 mm")), "{w:?}");
    apply(&mut job, "relief", &json!({"id": "op2", "depth": 13}), None).unwrap();
    let w = build_with(&side_jobs(&job)[1], &HashMap::new(), &bodies, "x").unwrap().warnings;
    assert!(!w.iter().any(|w| w.contains("web")), "{w:?}");
    // a model higher than the board cannot be carved from both sides
    apply(&mut job, "relief", &json!({"id": "op2", "depth": 0}), None).unwrap();
    apply(&mut job, "setup", &json!({"thickness": 3}), None).unwrap();
    let side = side_jobs(&job)[1].clone();
    let e = build_with(&side, &HashMap::new(), &bodies, "x").err().unwrap();
    assert!(e.contains("the whole model must fit in the stock"), "{e}");
}

/// A ball of triangles, `n` bands from pole to pole.
fn sphere(r: f64, c: [f64; 3], n: usize) -> Mesh {
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    let m = 2 * n;
    for i in 0..=n {
        let th = std::f64::consts::PI * i as f64 / n as f64;
        for j in 0..m {
            let ph = 2.0 * std::f64::consts::PI * j as f64 / m as f64;
            positions.push([c[0] + r * th.sin() * ph.cos(), c[1] + r * th.sin() * ph.sin(), c[2] + r * th.cos()]);
        }
    }
    for i in 0..n {
        for j in 0..m {
            let a = (i * m + j) as u32; let b = (i * m + (j + 1) % m) as u32;
            let cc = a + m as u32; let d = b + m as u32;
            triangles.push([a, b, d]); triangles.push([a, d, cc]);
        }
    }
    Mesh { positions, triangles, tolerance: 0.01 }
}

/// A round disc of triangles, `r` across its middle, from `z0` to `z1`, `n` sides.
fn disc(r: f64, c: [f64; 2], z0: f64, z1: f64, n: usize) -> Mesh {
    let mut positions = vec![[c[0], c[1], z0], [c[0], c[1], z1]];
    for z in [z0, z1] {
        for j in 0..n {
            let a = 2.0 * std::f64::consts::PI * j as f64 / n as f64;
            positions.push([c[0] + r * a.cos(), c[1] + r * a.sin(), z]);
        }
    }
    let mut triangles = Vec::new();
    for j in 0..n as u32 {
        let k = (j + 1) % n as u32;
        let (lo, lk, hi, hk) = (2 + j, 2 + k, 2 + n as u32 + j, 2 + n as u32 + k);
        triangles.extend([[0, lk, lo], [1, hi, hk], [lo, lk, hk], [lo, hk, hi]]);
    }
    Mesh { positions, triangles, tolerance: 0.01 }
}

#[test]
fn a_model_with_straight_sides_is_carved_round_from_both_sides() {
    use router_cam_core::camjob::side_jobs;
    // a disc 16 mm thick in a 19 mm board: its side is all its widest point. Each side carves down round it
    // as deep as its Deepest cut says, past the widest point, so that the two meet at a 1 mm web
    let bodies = HashMap::from([(String::new(), disc(25.0, [55.0, 45.0], 0.0, 16.0, 96))]);
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 3}), None).unwrap();
    apply(&mut job, "setup", &json!({"thickness": 19, "length": 110, "width": 90, "place": "corner at the sketch origin", "origin": "lower left"}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "upper", "tool": 2, "rough_tool": 1, "stepover": 0.3, "depth": 10}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "lower", "tool": 2, "rough_tool": 1, "stepover": 0.3, "depth": 8, "face": "bottom"}), None).unwrap();
    let sides = side_jobs(&job);
    let top = build_with(&sides[0], &HashMap::new(), &bodies, "x").unwrap();
    let bottom = build_with(&sides[1], &HashMap::new(), &bodies, "x").unwrap();
    assert!(!bottom.warnings.iter().any(|w| w.contains("web") || w.contains("meet")), "{:?}", bottom.warnings);
    // in the corners of the box round the disc, clear of it, both sides reach their Deepest cut (from 0.46.0
    // to 0.46.1 they stopped at the disc's top and bottom faces, leaving its side and a 16 mm web uncut);
    // on the disc, the top leaves its top face, 3 mm below the board's top, the bottom its underside
    let (wt, wb) = (wood(&top, 55.0 + 22.0, 45.0 + 22.0), wood(&bottom, 110.0 - 55.0 - 22.0, 45.0 + 22.0));
    assert!((wt + 10.0).abs() < 0.3 && (wb + 8.0).abs() < 0.3, "{wt} {wb}");
    let (ct, cb) = (wood(&top, 55.0, 45.0), wood(&bottom, 55.0, 45.0));
    assert!(ct > -0.1 && cb < -2.7 && cb > -3.3, "{ct} {cb}");
}

#[test]
fn a_ball_standing_free_is_carved_without_cutting_into_its_steep_sides() {
    // the finishing pass, thinned to fewer points, must not cut into the ball's near-vertical
    // sides: there a point close to a straight move is still well above or below it at its own X and Y
    for depth in [22.0, 18.0, 0.0] {
        let bodies = HashMap::from([(String::new(), sphere(20.0, [60.0, 40.0, 0.0], 120))]);
        let mut job = default_job();
        apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 6}), None).unwrap();
        apply(&mut job, "setup", &json!({"thickness": 45, "length": 140, "width": 100, "origin": "lower left"}), None).unwrap();
        apply(&mut job, "relief", &json!({"name": "upper half", "tool": 2, "rough_tool": 1, "stepover": 0.15, "depth": depth}), None).unwrap();
        if let Err(e) = build_with(&job, &HashMap::new(), &bodies, "x") {
            panic!("depth {depth}: {e}");
        }
    }
}

#[test]
fn a_model_on_a_bigger_board_stands_on_a_flat_floor_with_room_round_it() {
    // a ball 30 mm across in a 100 x 80 board, carved 12 mm deep: the carving takes in a margin round
    // the model's 30 mm box, the roughing tool's 6 mm and 1 mm more, so that both tools reach the floor
    // beside it. Up to 0.48.0 only the box was carved: its corners were sunk into the waste, wood stood
    // between them along each side, and the roughing tool's wider edge stepped past the finish
    let bodies = HashMap::from([(String::new(), sphere(15.0, [50.0, 40.0, 0.0], 90))]);
    let mut job = default_job();
    apply(&mut job, "tool", &json!({"number": 2, "kind": "ball nose", "diameter": 3}), None).unwrap();
    apply(&mut job, "setup", &json!({"thickness": 20, "length": 100, "width": 80, "origin": "lower left"}), None).unwrap();
    apply(&mut job, "relief", &json!({"name": "ball", "tool": 2, "rough_tool": 1, "stepover": 0.15, "depth": 12}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &bodies, "x").unwrap();
    assert!(b.warnings.is_empty() && b.simulated.crashes.is_empty(), "{:?}", b.warnings);
    // the floor, all round the ball, out to the margin: beside its sides and at its box's corners
    for (x, y) in [(50.0, 22.0), (50.0, 58.0), (31.0, 40.0), (69.0, 40.0), (36.0, 26.0), (64.0, 54.0), (30.5, 20.5), (69.5, 59.5)] {
        let w = wood(&b, x, y);
        assert!((w + 12.0).abs() < 0.05, "at {x} {y}: {w}");
    }
    // past the margin's edge, 7 mm out from the box, the board is untouched
    for (x, y) in [(27.0, 40.0), (73.0, 40.0), (50.0, 17.0), (50.0, 63.0)] {
        assert_eq!(wood(&b, x, y), 0.0, "at {x} {y}");
    }
    // both tools' edges stop at that line, and come right up to it
    let near = |e: [f64; 4], lim: [f64; 4]| (0..4).all(|k| (e[k] - lim[k]).abs() < 0.011);
    let (f, r) = (cut_extent(&b.program.text, "ball"), cut_extent(&b.program.text, "ball: roughing"));
    assert!(near(f, [29.5, 19.5, 70.5, 60.5]), "{f:?}");
    assert!(near(r, [31.0, 21.0, 69.0, 59.0]), "{r:?}");
    // nothing is said of a boundary
    assert!(!b.picture.contains("kept to"));

    // a board edge nearer than that: the carving goes to it, and the tools past it
    let bodies = HashMap::from([(String::new(), sphere(15.0, [18.0, 40.0, 0.0], 90))]);
    apply(&mut job, "setup", &json!({"place": "corner at the sketch origin"}), None).unwrap();
    let b = build_with(&job, &HashMap::new(), &bodies, "x").unwrap();
    let w = wood(&b, 1.0, 40.0);
    assert!((w + 12.0).abs() < 0.05, "{w}");
    let f = cut_extent(&b.program.text, "ball");
    assert!(f[0] < 0.01 && (f[2] - 38.5).abs() < 0.011, "{f:?}");
}

#[test]
fn a_job_is_imported_only_when_it_is_one_and_loses_nothing() {
    let (old, new) = (plate_job(), default_job());
    assert!(importable(&new, &json!({"job": old})).is_ok());
    assert_eq!(normalise(&old), old);
    for bad in [json!({}), json!({"job": null}), json!({"job": {"stock": {}, "tools": []}}), json!({"job": "text"})] {
        assert!(importable(&new, &bad).unwrap_err().contains("storage.get"), "{bad}");
    }
    assert!(importable(&old, &json!({"job": old})).unwrap_err().contains("4 operations"));
    assert!(importable(&old, &json!({"job": old, "replace": true})).is_ok());
}

#[test]
fn a_new_design_starts_with_the_machine_last_used() {
    let none: Option<&str> = None;
    let mut first = default_job();
    apply(&mut first, "setup", &json!({"machine": "Onefinity Foreman", "origin": "lower left", "z_zero": "machine bed", "safe_z": 15, "atc": true, "arcs": false,
        "thickness": 12, "length": 300, "width": 200, "file": "first.nc", "fit_clearance": 0.3}), none).unwrap();
    let fresh = new_job(&json!([]), &machine_of(&first));
    let s = &fresh["stock"];
    assert_eq!(s["machine"], "Onefinity Foreman");
    assert_eq!(s["travel_y"], 1247.0);
    assert_eq!((&s["origin"], &s["z_zero"]), (&json!("lower left"), &json!("machine bed")));
    assert_eq!((&s["safe_z"], &s["atc"], &s["arcs"]), (&json!(15.0), &json!(true), &json!(false)));
    // the piece of wood and the file are the other design's own
    assert_eq!((&s["thickness"], &s["length"], &s["file"], &s["fit_clearance"]), (&json!(18.0), &json!(0.0), &json!("part.nc"), &json!(0.1)));

    // a custom machine keeps its travel
    apply(&mut first, "setup", &json!({"machine": "custom", "travel_x": 500, "travel_y": 400, "travel_z": 90}), none).unwrap();
    assert_eq!(new_job(&json!([]), &machine_of(&first))["stock"]["travel_x"], 500.0);

    // settings this version does not know are dropped, not half used
    for bad in [json!({"machine": "Shapeoko", "safe_z": 15}), json!("no object"), json!({"machine": "custom"})] {
        assert_eq!(new_job(&json!([]), &bad)["stock"], default_job()["stock"], "{bad}");
    }
}

#[test]
fn a_duplicate_follows_its_operation() {
    let mut job = plate_job();
    let names = |job: &Value| job["ops"].as_array().unwrap().iter().map(|o| o["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(apply(&mut job, "duplicate_op", &json!({"row": "op2"}), None).unwrap(), "pocket copy");
    assert_eq!(names(&job), ["holes", "pocket", "pocket copy", "bore", "cut out"]);
    assert_eq!(job["ops"][2]["id"], "op5");
    assert_eq!(job["ops"][2]["depth"], job["ops"][1]["depth"]);
    // a copy of the copy is numbered
    assert_eq!(apply(&mut job, "duplicate_op", &json!({"row": "op5"}), None).unwrap(), "pocket copy 2");
    // changing the copy leaves the first alone
    apply(&mut job, "pocket", &json!({"id": "op5", "depth": 3}), None).unwrap();
    assert_eq!((&job["ops"][1]["depth"], &job["ops"][2]["depth"]), (&json!(6.0), &json!(3.0)));
    assert!(apply(&mut job, "duplicate_op", &json!({"row": "t1"}), None).unwrap_err().contains("select an operation"));
    assert!(build(&job, &sketches(), "x").is_ok());
}

#[test]
fn only_a_job_without_reliefs_is_quick_to_check() {
    let mut job = default_job();
    assert!(!quick(&job), "nothing to check yet");
    job["ops"] = json!([{"id": "op1", "type": "profile"}]);
    assert!(quick(&job));
    job["ops"] = json!([{"id": "op1", "type": "profile"}, {"id": "op2", "type": "relief"}]);
    assert!(!quick(&job));
}

#[test]
fn a_build_can_be_told_to_stop() {
    let job = plate_job();
    stop_when(Some(|| true));
    assert_eq!(build(&job, &sketches(), "x").err().unwrap(), STOPPED);
    // wherever it is stopped, the answer is that it was: never a job that passed, or another fault
    thread_local!(static LEFT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    for asked in 0..1000 {
        LEFT.set(asked);
        stop_when(Some(|| { let n = LEFT.get(); LEFT.set(n.saturating_sub(1)); n == 0 }));
        match build(&job, &sketches(), "x") {
            Err(e) => assert!(e.contains(STOPPED), "{e}"),
            Ok(_) => { assert!(asked > 5, "asked {asked}"); break }
        }
    }
    stop_when(Some(|| false));
    assert!(build(&job, &sketches(), "x").is_ok());
    stop_when(None);
    assert!(build(&job, &sketches(), "x").is_ok());
}

#[test]
fn the_stock_is_a_board_under_the_face_the_cuts_start_from() {
    use router_cam_core::camjob;
    let none = HashMap::new();
    let mut job = camjob::new_job(&json!([]), &json!({}));
    // nothing says how big it is, and no Stock form has asked for it to be shown
    assert_eq!(camjob::board(&job, &sketches(), &none, None).unwrap(), None);
    assert_eq!(camjob::shows_stock(&job), None);
    camjob::apply(&mut job, "setup", &json!({"thickness": 12, "length": 300, "width": 200}), None).unwrap();
    assert_eq!(camjob::shows_stock(&job), Some(true));
    let b = camjob::board(&job, &sketches(), &none, None).unwrap().unwrap();
    assert_eq!((b.corner, b.size, b.zero), ([0.0, 0.0, -12.0], [300.0, 200.0, 12.0], [0.0; 3]));
    // with no cut yet, it is centred on what is drawn all the same
    let b = camjob::board(&job, &sketches(), &none, Some([100.0, 50.0, 200.0, 90.0])).unwrap().unwrap();
    assert_eq!((b.corner, b.zero), ([0.0, -30.0, -12.0], [0.0; 3]));
    // it lies where the build puts the stock, sized or not
    let name = sketches().keys().next().unwrap().clone();
    camjob::apply(&mut job, "profile", &json!({"tabs": 0}), Some(&name)).unwrap();
    for size in [json!({}), json!({"origin": "upper right"}), json!({"length": 0, "width": 0, "origin": "centre"})] {
        camjob::apply(&mut job, "setup", &size, None).unwrap();
        let d = camjob::build(&job, &sketches(), "t").unwrap().datum;
        // (what stands for the drawing is not looked at once there is a cut)
        let camjob::Board { corner: at, size: by, zero } = camjob::board(&job, &sketches(), &none, Some([900.0, 900.0, 901.0, 901.0])).unwrap().unwrap();
        assert_eq!([at[0], at[1], at[0] + by[0], at[1] + by[1]], d.stock);
        assert_eq!(zero, [d.origin[0], d.origin[1], 0.0]);
    }
    // the choice goes on to the next design, either way
    camjob::apply(&mut job, "setup", &json!({"show_stock": false}), None).unwrap();
    assert_eq!(camjob::shows_stock(&camjob::new_job(&json!([]), &camjob::machine_of(&job))), Some(false));
}
