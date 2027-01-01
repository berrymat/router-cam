//! Flat panels from bodies. The fixtures are what SolidCraft's `model.faces` and
//! `model.edges` return for the bodies of a small design (`router-cam/tests/panels.sc`):
//!   Base     200 x 120 x 18 lying on the XY plane: a 40 x 18 slot through it, a round hole
//!            of 10 mm through it, a 30 x 60 recess 6 mm deep in its top
//!   Upright  80 x 100 x 18 standing in the slot: an 80 x 100 board with a 40 x 18 tab
//!   Shelf    150 x 80 x 18 with its four corners rounded to 10 mm and a 12 mm rebate 9 mm
//!            deep along one long edge of its lower face
//!   Block    a 40 mm cube with one edge rounded over: not a panel
//! and of a second (built by a script, not kept as a design):
//!   Door     200 x 120 x 18: in its top a 30 x 60 recess 6 mm deep and a round one 16 across,
//!            3 deep; a 10 mm hole through; underneath a 60 x 20 groove 5 mm deep with a 6 mm
//!            hole through its floor, and a round recess 20 across, 4 deep
//!   Lid      150 x 80 x 18: a 20 x 20 recess 5 deep in its top, a rebate 12 wide and 9 deep
//!            along an edge underneath
//!   Frame    150 x 80 x 18: a rebate 12 wide, 6 deep, along an edge of each face
use std::collections::HashMap;

use router_cam_core::camjob::{self, add_parts, part_sketches};
use router_cam_core::panel::{flatten, Curve, Panel};
use serde_json::{json, Value};

fn panel(name: &str) -> Result<Panel, String> {
    let text = match name {
        "Base" => include_str!("panel-base.json"),
        "Upright" => include_str!("panel-upright.json"),
        "Shelf" => include_str!("panel-shelf.json"),
        "Door" => include_str!("panel-door.json"),
        "Lid" => include_str!("panel-lid.json"),
        "Frame" => include_str!("panel-frame.json"),
        _ => include_str!("panel-block.json"),
    };
    let v: Value = serde_json::from_str(text).unwrap();
    flatten(name, &v["faces"], &v["edges"])
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn a_board_lying_flat_gives_its_outline_cuts_and_recess() {
    let p = panel("Base").unwrap();
    assert!(near(p.thickness, 18.0));
    assert!(near(p.size[0], 200.0) && near(p.size[1], 120.0));
    assert_eq!(p.outline.curves.len(), 4);
    assert!(near(p.outline.area(), 200.0 * 120.0));
    // the slot and the round hole go through
    assert_eq!(p.cuts.len(), 2);
    let slot = p.cuts.iter().find(|c| c.circle().is_none()).unwrap();
    assert_eq!(slot.extents().map(|v| v.round()), [80.0, 51.0, 120.0, 69.0]);
    let hole = p.cuts.iter().find(|c| c.circle().is_some()).unwrap();
    assert!(near(hole.circle().unwrap(), 10.0));
    assert!(matches!(&hole.curves[0], Curve::Circle { c, .. } if near(c[0], 170.0) && near(c[1], 60.0)));
    // the recess is in the top, 6 mm deep, and does not reach the edge
    assert_eq!(p.recesses.len(), 1);
    let r = &p.recesses[0];
    assert!(near(r.depth, 6.0) && !r.open && r.islands.is_empty());
    assert_eq!(r.outer.extents().map(|v| v.round()), [20.0, 30.0, 50.0, 90.0]);
    assert_eq!(p.depths(), vec![(6.0, false)]);
    assert!(p.recesses.iter().all(|r| !r.under) && !p.two_sided());
}

#[test]
fn a_board_standing_up_is_laid_flat_with_its_tab() {
    let p = panel("Upright").unwrap();
    assert!(near(p.thickness, 18.0));
    // 100 tall and 18 of tab: the longest edge lies along X
    assert!(near(p.size[0], 118.0) && near(p.size[1], 80.0), "{:?}", p.size);
    assert_eq!(p.outline.curves.len(), 8);
    assert!(near(p.outline.area(), 80.0 * 100.0 + 40.0 * 18.0));
    assert!(p.cuts.is_empty() && p.recesses.is_empty());
}

#[test]
fn round_corners_stay_arcs_and_a_recess_underneath_turns_the_panel_over() {
    let p = panel("Shelf").unwrap();
    assert!(near(p.size[0], 150.0) && near(p.size[1], 80.0));
    let arcs: Vec<&Curve> = p.outline.curves.iter().filter(|c| matches!(c, Curve::Arc { .. })).collect();
    assert_eq!(arcs.len(), 4);
    for a in arcs {
        if let Curve::Arc { a, c, .. } = a {
            assert!(near((a[0] - c[0]).hypot(a[1] - c[1]), 10.0));
        }
    }
    // four quarter circles of radius 10 off a 150 x 80 rectangle (the loop is measured along 5 degree chords)
    let exact = 150.0 * 80.0 - (4.0 - std::f64::consts::PI) * 100.0;
    assert!((p.outline.area() - exact).abs() < 0.5, "{}", p.outline.area());
    // the rebate was modelled in the lower face: it is cut from above, and runs out at the edge
    assert_eq!(p.recesses.len(), 1);
    assert!(near(p.recesses[0].depth, 9.0) && p.recesses[0].open);
    let e = p.recesses[0].outer.extents();
    assert!(near(e[2] - e[0], 150.0) && near(e[3] - e[1], 12.0), "{e:?}");
}

#[test]
fn a_body_that_is_not_a_panel_says_why() {
    let e = panel("Block").unwrap_err();
    assert!(e.contains("rounded-over"), "{e}");
    // a face that leans
    let mut v: Value = serde_json::from_str(include_str!("panel-upright.json")).unwrap();
    let side = v["faces"]["faces"].as_array_mut().unwrap().iter_mut().find(|f| f["area"].as_f64().unwrap() < 2000.0).unwrap();
    side["plane_normal"] = json!([0.6, 0.8, 0.0]);
    let e = flatten("Upright", &v["faces"], &v["edges"]).unwrap_err();
    assert!(e.contains("not square"), "{e}");
    // a sculpted face
    let mut v: Value = serde_json::from_str(include_str!("panel-upright.json")).unwrap();
    v["faces"]["faces"][2]["surface_type"] = json!("spline");
    // a surface that is not a plane or a cylinder still passes as a wall while every edge of it
    // runs straight through the sheet or lies flat in it: a corner rounded with Fillet is one
    assert!(flatten("Upright", &v["faces"], &v["edges"]).is_ok());
    // one of its edges bulging on the way through: no longer a wall
    let face = v["faces"]["faces"][2]["name"].as_str().unwrap().to_string();
    let of_face = |e: &Value| e["name"].as_str().unwrap().split('|').any(|n| n == face);
    let through = v["edges"]["edges"].as_array_mut().unwrap().iter_mut().find(|e| of_face(e) && (e["length"].as_f64().unwrap() - 18.0).abs() < 1e-6).unwrap();
    through["length"] = json!(19.0);
    let e = flatten("Upright", &v["faces"], &v["edges"]).unwrap_err();
    assert!(e.contains("does not run straight through the sheet"), "{e}");
    // an edge that is neither a line nor an arc: longer than any arc through its three points
    let mut v: Value = serde_json::from_str(include_str!("panel-shelf.json")).unwrap();
    let curved = v["edges"]["edges"].as_array_mut().unwrap().iter_mut().find(|e| (e["length"].as_f64().unwrap() - 15.707963).abs() < 1e-3).unwrap();
    curved["length"] = json!(17.5);
    assert!(flatten("Shelf", &v["faces"], &v["edges"]).unwrap_err().contains("not an arc"));
}

fn job() -> Value {
    camjob::normalise(&json!({}))
}

fn all() -> Vec<(String, Result<Panel, String>)> {
    ["Base", "Upright", "Shelf", "Block"].iter().map(|b| (b.to_string(), panel(b))).collect()
}

fn names(job: &Value) -> Vec<String> {
    job["ops"].as_array().unwrap().iter().map(|o| format!("{} | {} {} | {}", o["name"].as_str().unwrap(), o["type"].as_str().unwrap(), o["shapes"].as_str().unwrap(), o["sketch"].as_str().unwrap())).collect()
}

#[test]
fn panels_become_operations_and_the_rest_is_left_out_with_a_reason() {
    let mut j = job();
    let did = add_parts(&mut j, &all(), &json!({})).unwrap();
    assert_eq!(did.added, ["Base", "Upright", "Shelf"]);
    assert_eq!(did.left_out.len(), 1);
    assert_eq!(did.left_out[0].0, "Block");
    assert_eq!(
        names(&j),
        [
            "Base: recess 6 mm deep | pocket inner shapes | body:Base@6",
            "Base: slots | pocket inner shapes | body:Base",
            "Base: 10 mm holes | pocket round holes | body:Base",
            "Base: cut out | profile outlines | body:Base",
            "Upright: cut out | profile outlines | body:Upright",
            "Shelf: recess 9 mm deep | pocket inner shapes | body:Shelf@9",
            "Shelf: cut out | profile outlines | body:Shelf",
        ]
    );
    assert_eq!(did.ops, 7);
    let ops = j["ops"].as_array().unwrap();
    // recesses are pockets of their own depth; slots and outlines go through; corners are relieved
    assert_eq!((ops[0]["through"].as_bool(), ops[0]["depth"].as_f64()), (Some(false), Some(6.0)));
    assert_eq!(ops[1]["through"], json!(true));
    // only where there is a sharp inside corner to relieve: the recess, the slot, the shoulders of
    // the tab, the rebate's ends; not round holes, a plain rectangle or rounded corners
    let corners: Vec<&str> = ops.iter().map(|o| o["corners"].as_str().unwrap_or("-")).collect();
    assert_eq!(corners, ["dogbone", "dogbone", "as cut", "as cut", "dogbone", "dogbone", "as cut"]);
    assert_eq!((ops[3]["tabs"].as_i64(), ops[3]["through"].as_bool()), (Some(4), Some(true)));
    assert_eq!(j["parts"], json!(["Base", "Upright", "Shelf"]));
    assert!(did.notes.iter().any(|n| n.contains("Shelf") && n.contains("edge")), "{:?}", did.notes);

    // again for one body: its operations are made afresh, the others stay
    let again = add_parts(&mut j, &[("Upright".to_string(), panel("Upright"))], &json!({"tabs": 2, "corners": "t-bone"})).unwrap();
    assert_eq!(again.ops, 1);
    assert_eq!(j["ops"].as_array().unwrap().len(), 7);
    let last = j["ops"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((last["name"].as_str(), last["tabs"].as_i64(), last["corners"].as_str()), (Some("Upright: cut out"), Some(2), Some("t-bone")));
    assert_eq!(j["parts"], json!(["Base", "Upright", "Shelf"]));

    assert!(add_parts(&mut j, &all(), &json!({"corners": "round"})).is_err());
    // a new tool with no number given takes the lowest free one
    let mut numbered = job();
    assert_eq!(camjob::apply(&mut numbered, "tool", &json!({"diameter": 3}), None).unwrap(), "tool 2");

    // nothing that is a panel: the job is left alone and the reason is given
    let before = j.clone();
    let e = add_parts(&mut j, &[("Block".to_string(), panel("Block"))], &json!({})).err().unwrap();
    assert!(e.contains("Block is not a flat panel"), "{e}");
    assert_eq!(j, before);
    // a hole the tool does not go into is left out and said
    let mut thick = job();
    camjob::apply(&mut thick, "tool", &json!({"number": 2, "diameter": 12}), None).unwrap();
    let did = add_parts(&mut thick, &[("Base".to_string(), panel("Base"))], &json!({"tool": 2})).unwrap();
    assert!(did.notes.iter().any(|n| n.contains("10 mm holes are narrower")), "{:?}", did.notes);
    assert!(!names(&thick).iter().any(|n| n.contains("holes")));
}

fn panels() -> HashMap<String, Result<Panel, String>> {
    all().into_iter().collect()
}

/// The X and Y extents of the cutting moves of the program.
fn cut_extents(text: &str) -> [f64; 4] {
    let (mut x, mut y, mut b) = (0.0, 0.0, [f64::MAX, f64::MAX, f64::MIN, f64::MIN]);
    for line in text.lines().filter(|l| l.starts_with('G')) {
        for w in line.split_whitespace() {
            match (w.chars().next(), w[1..].parse::<f64>()) {
                (Some('X'), Ok(v)) => x = v,
                (Some('Y'), Ok(v)) => y = v,
                _ => {}
            }
        }
        if !line.starts_with("G0 ") {
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    b
}

#[test]
fn the_panels_are_cut_side_by_side_in_a_row() {
    let mut j = job();
    add_parts(&mut j, &all(), &json!({})).unwrap();
    assert_eq!(camjob::part_bodies(&j), ["Base", "Upright", "Shelf"]);
    let sk = part_sketches(&j, &panels()).unwrap();
    assert_eq!(sk.len(), 5);
    // 6 mm tool: 15 mm between panels. Base 0..200, Upright 215..333, Shelf 348..498
    let left = |name: &str| sk[name]["curves"].as_array().unwrap().iter().filter_map(|c| c["start_at"][0].as_f64()).fold(f64::MAX, f64::min);
    assert!(near(left("body:Base"), 0.0) && near(left("body:Upright"), 215.0) && near(left("body:Shelf"), 348.0));
    let b = camjob::build(&j, &sk, "parts").unwrap();
    assert_eq!(b.operations, 7);
    // the cut-outs run half a tool outside the row of panels
    let e = cut_extents(&b.program.text);
    assert!((e[0] + 3.0).abs() < 0.01 && (e[2] - 501.0).abs() < 0.01 && (e[1] + 3.0).abs() < 0.01 && (e[3] - 123.0).abs() < 0.01, "{e:?}");
    assert!(b.simulated.through_cm2 > 0.0);

    // a body that is gone, or no longer flat, or has lost its recess, stops the build with a reason
    let mut gone = panels();
    gone.remove("Upright");
    assert!(part_sketches(&j, &gone).unwrap_err().contains("no body named Upright"));
    let mut bent = panels();
    bent.insert("Upright".into(), Err("face F1 is a cone".into()));
    assert!(part_sketches(&j, &bent).unwrap_err().contains("Upright cannot be cut as a flat panel: face F1 is a cone"));
    let mut filled = panels();
    filled.get_mut("Base").unwrap().as_mut().unwrap().recesses.clear();
    assert!(part_sketches(&j, &filled).unwrap_err().contains("no recess 6 mm deep"));
}

#[test]
fn on_a_sheet_the_panels_fill_rows_inside_it() {
    let mut j = job();
    add_parts(&mut j, &all(), &json!({})).unwrap();
    let corner = |sk: &HashMap<String, Value>, name: &str| {
        let at = |i: usize| sk[name]["curves"].as_array().unwrap().iter().filter_map(|c| c["start_at"][i].as_f64()).fold(f64::MAX, f64::min);
        (at(0), at(1))
    };
    let close = |a: (f64, f64), b: (f64, f64)| near(a.0, b.0) && near(a.1, b.1);
    // a 400 x 300 sheet, 15 mm between panels and 7.5 mm in from the edges, the largest panel
    // first: Base (200 x 120) and Shelf (150 x 80) fill the first row, Upright (118 x 80) starts
    // the next above the Base
    j["stock"]["length"] = json!(400.0);
    j["stock"]["width"] = json!(300.0);
    j["stock"]["place"] = json!(camjob::PLACES[1]);
    let sk = part_sketches(&j, &panels()).unwrap();
    assert!(close(corner(&sk, "body:Base"), (7.5, 7.5)), "{:?}", corner(&sk, "body:Base"));
    assert!(close(corner(&sk, "body:Shelf"), (222.5, 7.5)), "{:?}", corner(&sk, "body:Shelf"));
    assert!(close(corner(&sk, "body:Upright"), (7.5, 142.5)), "{:?}", corner(&sk, "body:Upright"));
    // a recess moves with its panel
    assert!(corner(&sk, "body:Shelf@9").0 > 222.0);
    // every cut is on the sheet: the build's own check passes, and the cut-outs reach half a
    // tool outside the Shelf on the right and the Upright at the top
    let b = camjob::build(&j, &sk, "parts").unwrap();
    let e = cut_extents(&b.program.text);
    assert!(e[0] >= 0.0 && e[1] >= 0.0 && (e[2] - 375.5).abs() < 0.01 && (e[3] - 225.5).abs() < 0.01, "{e:?}");

    // on 300 x 240 the Shelf starts the second row and the Upright goes beside it
    j["stock"]["length"] = json!(300.0);
    j["stock"]["width"] = json!(240.0);
    let sk = part_sketches(&j, &panels()).unwrap();
    assert!(close(corner(&sk, "body:Shelf"), (7.5, 142.5)) && close(corner(&sk, "body:Upright"), (172.5, 142.5)));

    assert_eq!(camjob::part_sheets(&j, &panels()).unwrap(), [["Base", "Upright", "Shelf"]]);
    assert_eq!(camjob::sheet_jobs(&j, &camjob::part_sheets(&j, &panels()).unwrap()), [j.clone()]);
}

#[test]
fn parts_that_need_more_than_one_sheet_are_cut_as_a_job_for_each() {
    let mut j = job();
    add_parts(&mut j, &all(), &json!({})).unwrap();
    // a drawn sketch's operation stays with the first sheet
    camjob::apply(&mut j, "drill", &json!({"name": "pegs", "sketch": "Pegs", "tool": 1, "depth": 5}), None).unwrap();
    j["stock"]["length"] = json!(300.0);
    j["stock"]["width"] = json!(200.0);
    j["stock"]["place"] = json!(camjob::PLACES[1]);
    j["stock"]["file"] = json!("shelf.nc");
    // 300 x 200 holds the Base (200 x 120) and nothing beside or above it: the Upright and the
    // Shelf go side by side on a second sheet, from its corner
    let sheets = camjob::part_sheets(&j, &panels()).unwrap();
    assert_eq!(sheets, [vec!["Base"], vec!["Upright", "Shelf"]]);
    let sk = part_sketches(&j, &panels()).unwrap();
    let corner = |name: &str| {
        let at = |i: usize| sk[name]["curves"].as_array().unwrap().iter().filter_map(|c| c["start_at"][i].as_f64()).fold(f64::MAX, f64::min);
        (at(0), at(1))
    };
    assert!(near(corner("body:Base").0, 7.5) && near(corner("body:Shelf").0, 7.5) && near(corner("body:Shelf").1, 7.5));
    assert!(near(corner("body:Upright").0, 172.5) && near(corner("body:Shelf@9").1, 7.5));

    let jobs = camjob::sheet_jobs(&j, &sheets);
    assert_eq!(jobs.len(), 2);
    assert_eq!((jobs[0]["stock"]["file"].as_str(), jobs[1]["stock"]["file"].as_str()), (Some("shelf-sheet1.nc"), Some("shelf-sheet2.nc")));
    assert_eq!(names(&jobs[0]).iter().map(|n| n.split(" | ").next().unwrap().to_string()).collect::<Vec<_>>(), ["Base: recess 6 mm deep", "Base: slots", "Base: 10 mm holes", "Base: cut out", "pegs"]);
    assert_eq!(names(&jobs[1]).iter().map(|n| n.split(" | ").next().unwrap().to_string()).collect::<Vec<_>>(), ["Upright: cut out", "Shelf: recess 9 mm deep", "Shelf: cut out"]);
    // the second sheet's job builds by itself, passes its check on the sheet and names its own files
    let b = camjob::build(&jobs[1], &sk, "shelf-sheet2.nc").unwrap();
    assert_eq!((b.operations, b.file.as_str(), b.picture_file().as_str()), (3, "shelf-sheet2.nc", "shelf-sheet2.svg"));
    let e = cut_extents(&b.program.text);
    assert!(e[0] >= 0.0 && e[1] >= 0.0 && e[2] < 300.0 && e[3] < 200.0, "{e:?}");

    // a panel is turned a quarter turn when its sheet has room for it only that way: on 310 x 200
    // the Upright (118 x 80) stands beside the Base, 80 wide and 118 high, its tab upwards
    j["stock"]["length"] = json!(310.0);
    let placed = camjob::part_placed(&j, &panels()).unwrap();
    assert_eq!(placed.iter().map(|p| (p.0.as_str(), p.1.sheet, p.1.turned)).collect::<Vec<_>>(), [("Base", 0, false), ("Upright", 0, true), ("Shelf", 1, false)]);
    let sk = part_sketches(&j, &panels()).unwrap();
    let span = |name: &str, i: usize| {
        let v: Vec<f64> = sk[name]["curves"].as_array().unwrap().iter().filter_map(|c| c["start_at"][i].as_f64()).collect();
        (v.iter().cloned().fold(f64::MAX, f64::min), v.iter().cloned().fold(f64::MIN, f64::max))
    };
    let ((x0, x1), (y0, y1)) = (span("body:Upright", 0), span("body:Upright", 1));
    assert!(near(x0, 222.5) && near(x1, 302.5) && near(y0, 7.5) && near(y1, 125.5), "{x0} {x1} {y0} {y1}");
    let mut first = camjob::sheet_jobs(&j, &camjob::part_sheets(&j, &panels()).unwrap()).remove(0);
    first["ops"].as_array_mut().unwrap().retain(|o| o["name"] != "pegs"); // its sketch is not drawn here
    let b = camjob::build(&first, &sk, "shelf-sheet1.nc").unwrap();
    let e = cut_extents(&b.program.text);
    assert!(e[2] < 310.0 && e[3] < 200.0, "{e:?}");

    // a panel no sheet holds, even alone, stops the build and is named
    j["stock"]["width"] = json!(125.0);
    j["stock"]["length"] = json!(210.0);
    let e = part_sketches(&j, &panels()).unwrap_err();
    assert!(e.contains("body Base does not fit the stock") && e.contains("200 x 120 mm") && e.contains("210 x 125 mm"), "{e}");
    assert!(camjob::part_sheets(&j, &panels()).is_err());
}

/// The widest the tool's centre goes in Y while cutting inside the rectangle x0..x1.
fn y_reach(text: &str, x0: f64, x1: f64, deeper_than: f64) -> (f64, f64) {
    let (mut x, mut y, mut z, mut lo, mut hi) = (0.0, 0.0, 0.0, f64::MAX, f64::MIN);
    for line in text.lines().filter(|l| l.starts_with('G')) {
        for w in line.split_whitespace() {
            match (w.chars().next(), w[1..].parse::<f64>()) {
                (Some('X'), Ok(v)) => x = v,
                (Some('Y'), Ok(v)) => y = v,
                (Some('Z'), Ok(v)) => z = v,
                _ => {}
            }
        }
        if z < -deeper_than && x > x0 && x < x1 && y > 20.0 && y < 100.0 {
            lo = lo.min(y);
            hi = hi.max(y);
        }
    }
    (lo, hi)
}

#[test]
fn slots_get_the_fit_clearance_and_the_sheets_real_thickness() {
    let slot_width = |stock: Value| -> f64 {
        let mut j = job();
        camjob::apply(&mut j, "setup", &stock, None).unwrap();
        add_parts(&mut j, &[("Base".to_string(), panel("Base"))], &json!({"corners": "as cut"})).unwrap();
        let b = camjob::build(&j, &part_sketches(&j, &panels()).unwrap(), "parts").unwrap();
        // the slot's long walls, from where the tool's centre goes at full depth inside the slot, plus the 6 mm tool
        let (lo, hi) = y_reach(&b.program.text, 81.0, 119.0, 10.0);
        hi - lo + 6.0
    };
    // as modelled, 18 mm, with nothing added
    assert!((slot_width(json!({"fit_clearance": 0})) - 18.0).abs() < 0.01);
    // 0.1 mm on each side by default
    assert!((slot_width(json!({})) - 18.2).abs() < 0.01);
    // a sheet that measures 17.6 mm: the slot takes that, not the modelled 18
    assert!((slot_width(json!({"thickness": 17.6, "fit_clearance": 0.15})) - 17.9).abs() < 0.01);

    // the difference is said once, and round holes keep their size
    let mut j = job();
    camjob::apply(&mut j, "setup", &json!({"thickness": 17.6}), None).unwrap();
    let did = add_parts(&mut j, &[("Base".to_string(), panel("Base"))], &json!({})).unwrap();
    assert!(did.notes.iter().any(|n| n.contains("modelled 18 mm thick")));
    let b = camjob::build(&j, &part_sketches(&j, &panels()).unwrap(), "parts").unwrap();
    assert_eq!(b.warnings.iter().filter(|w| w.contains("modelled 18 mm thick")).count(), 1, "{:?}", b.warnings);

    // a hand-drawn sketch is cut as drawn whatever the clearance
    let mut drawn = job();
    let sketch: Value = serde_json::from_str(include_str!("joint-sketch.json")).unwrap();
    let mut sk = HashMap::new();
    sk.insert("Joint".to_string(), sketch);
    camjob::apply(&mut drawn, "pocket", &json!({"sketch": "Joint", "through": true}), None).unwrap();
    let a = camjob::build(&drawn, &sk, "joint").unwrap().program.text;
    camjob::apply(&mut drawn, "setup", &json!({"fit_clearance": 0.5}), None).unwrap();
    assert_eq!(a, camjob::build(&drawn, &sk, "joint").unwrap().program.text);
}

/// A 200 x 100 panel 18 thick, as Parts from bodies draws it, with what is cut into its top edge.
fn edge_sketch(top: &[[f64; 2]]) -> Value {
    let mut pts = vec![[0.0, 100.0], [0.0, 0.0], [200.0, 0.0], [200.0, 100.0]];
    pts.extend_from_slice(top);
    let curves: Vec<Value> = (0..pts.len()).map(|i| json!({"id": format!("c{}", i + 1), "type": "line", "start_at": pts[i], "end_at": pts[(i + 1) % pts.len()]})).collect();
    let ids: Vec<String> = (0..pts.len()).map(|i| format!("c{}", i + 1)).collect();
    json!({"curves": curves, "profiles": [{"curves": ids, "holes": []}], "part": {"body": "Lap", "thickness": 18.0}})
}

/// How far the tool's centre goes while it cuts at full depth inside the window x0..x1, y0..y1:
/// its least and greatest X, and its least Y.
fn reach_in(text: &str, x0: f64, x1: f64, y0: f64, y1: f64) -> (f64, f64, f64) {
    let (mut x, mut y, mut z, mut r) = (0.0, 0.0, 0.0, (f64::MAX, f64::MIN, f64::MAX));
    for line in text.lines().filter(|l| l.starts_with('G')) {
        for w in line.split_whitespace() {
            match (w.chars().next(), w[1..].parse::<f64>()) {
                (Some('X'), Ok(v)) => x = v,
                (Some('Y'), Ok(v)) => y = v,
                (Some('Z'), Ok(v)) => z = v,
                _ => {}
            }
        }
        if z < -17.0 && x > x0 && x < x1 && y > y0 && y < y1 {
            r = (r.0.min(x), r.1.max(x), r.2.min(y));
        }
    }
    r
}

#[test]
fn a_notch_in_the_outline_gets_the_fit_clearance_and_a_tab_does_not() {
    let cut = |sketch: Value, thickness: f64| {
        let mut j = job();
        j["stock"]["thickness"] = json!(thickness);
        camjob::apply(&mut j, "profile", &json!({"sketch": "body:Lap", "shapes": "outlines", "tool": 1, "through": true, "tabs": 0, "corners": "as cut"}), None).unwrap();
        camjob::build(&j, &HashMap::from([("body:Lap".to_string(), sketch)]), "lap").unwrap()
    };
    // a notch 18 wide and 50 deep in the top edge, for a cross-lap: X 91..109, floor at Y 50
    let notch = || edge_sketch(&[[109.0, 100.0], [109.0, 50.0], [91.0, 50.0], [91.0, 100.0]]);
    // 0.1 mm clearance, 6 mm tool: the walls are cut at 90.9 and 109.1, the floor at 49.9
    let b = cut(notch(), 18.0);
    let (lo, hi, floor) = reach_in(&b.program.text, 85.0, 115.0, 40.0, 95.0);
    assert!(near2(lo, 93.9) && near2(hi, 106.1) && near2(floor, 52.9), "{lo} {hi} {floor}");
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    // a sheet that measures 17.5: the notch takes it, 17.7 wide about the same middle, and says so
    let b = cut(notch(), 17.5);
    let (lo, hi, _) = reach_in(&b.program.text, 85.0, 115.0, 40.0, 95.0);
    assert!(near2(lo, 94.15) && near2(hi, 105.85), "{lo} {hi}");
    assert!(b.warnings.iter().any(|w| w.contains("Lap is modelled 18 mm thick") && w.contains("notches")), "{:?}", b.warnings);
    // no clearance asked for: as modelled
    let mut j = job();
    j["stock"]["fit_clearance"] = json!(0.0);
    camjob::apply(&mut j, "profile", &json!({"sketch": "body:Lap", "shapes": "outlines", "tool": 1, "through": true, "tabs": 0, "corners": "as cut"}), None).unwrap();
    let b = camjob::build(&j, &HashMap::from([("body:Lap".to_string(), notch())]), "lap").unwrap();
    let (lo, hi, floor) = reach_in(&b.program.text, 85.0, 115.0, 40.0, 95.0);
    assert!(near2(lo, 94.0) && near2(hi, 106.0) && near2(floor, 53.0), "{lo} {hi} {floor}");

    // a tab 40 wide standing 18 above the edge: its shoulders are not notches, it keeps its size
    // (the panel is then 82 high with the tab to 100)
    let tab = edge_sketch(&[[200.0, 82.0], [120.0, 82.0], [120.0, 100.0], [80.0, 100.0], [80.0, 82.0], [0.0, 82.0]]);
    let b = cut(tab, 18.0);
    // the tool goes round the tab's corners half its width outside them: X 77 to 123
    let (lo, hi, _) = reach_in(&b.program.text, 60.0, 140.0, 90.0, 104.0);
    assert!(near2(lo, 77.0) && near2(hi, 123.0), "{lo} {hi}");
}

fn near2(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.011
}

#[test]
fn recesses_in_both_faces_are_cut_from_both_sides() {
    let p = panel("Door").unwrap();
    // two recesses open to each face: the modelled top stays up
    assert!(near(p.size[0], 200.0) && near(p.size[1], 120.0));
    assert_eq!(p.depths(), vec![(3.0, false), (6.0, false), (4.0, true), (5.0, true)]);
    assert!(p.two_sided());
    let groove = p.recesses.iter().find(|r| r.under && near(r.depth, 5.0)).unwrap();
    assert_eq!(groove.outer.extents().map(|v| v.round()), [80.0, 80.0, 140.0, 100.0]);
    assert!(!groove.open);
    // the groove's and the round recess's mouths in the lower face are not holes through;
    // the 6 mm hole through the groove's floor is, though it never reaches the lower face
    let mut holes: Vec<f64> = p.cuts.iter().map(|c| c.circle().unwrap()).collect();
    holes.sort_by(f64::total_cmp);
    assert_eq!(holes.len(), 2, "{:?}", p.cuts.iter().map(|c| c.extents()).collect::<Vec<_>>());
    assert!(near(holes[0], 6.0) && near(holes[1], 10.0));

    // a rebate underneath turns the panel over: the outline is read from the lower face, which
    // a rebate would cut into, so the rebate goes up and the recess is cut from below
    let lid = panel("Lid").unwrap();
    assert!(near(lid.size[0], 150.0) && near(lid.size[1], 80.0));
    let rebate = lid.recesses.iter().find(|r| r.open).unwrap();
    assert!(near(rebate.depth, 9.0) && !rebate.under);
    let under = lid.recesses.iter().find(|r| r.under).unwrap();
    assert!(near(under.depth, 5.0) && !under.open && lid.cuts.is_empty());
    // rebates in both faces cannot be
    let e = panel("Frame").unwrap_err();
    assert!(e.contains("rebates) in both of its faces"), "{e}");
}

/// Where the tool's centre goes in X while it cuts `z` deep.
fn x_at_depth(text: &str, z: f64) -> [f64; 2] {
    let (mut x, mut at, mut b) = (0.0, 0.0, [f64::MAX, f64::MIN]);
    for line in text.lines().filter(|l| l.starts_with('G')) {
        for w in line.split_whitespace() {
            match (w.chars().next(), w[1..].parse::<f64>()) {
                (Some('X'), Ok(v)) => x = v,
                (Some('Z'), Ok(v)) => at = v,
                _ => {}
            }
        }
        if (at - z).abs() < 0.01 {
            b = [b[0].min(x), b[1].max(x)];
        }
    }
    b
}

#[test]
fn a_panel_with_recesses_in_both_faces_is_turned_over_and_cut_out_from_below() {
    use router_cam_core::camjob::side_jobs;
    let mut j = job();
    let did = add_parts(&mut j, &[("Door".to_string(), panel("Door"))], &json!({"corners": "as cut"})).unwrap();
    let faces: Vec<String> = j["ops"].as_array().unwrap().iter().map(|o| format!("{} | {} | {}", o["name"].as_str().unwrap(), o["sketch"].as_str().unwrap(), o["face"].as_str().unwrap_or("top"))).collect();
    assert_eq!(
        faces,
        [
            "Door: 16 mm holes, 3 mm deep | body:Door@3 | top",
            "Door: recess 6 mm deep | body:Door@6 | top",
            "Door: 20 mm holes, 4 mm deep from below | body:Door@4 from below | bottom",
            "Door: recess 5 mm deep from below | body:Door@5 from below | bottom",
            "Door: 6 mm holes | body:Door | top",
            "Door: 10 mm holes | body:Door | top",
            "Door: cut out | body:Door | bottom",
        ]
    );
    assert!(did.notes.iter().any(|n| n.contains("Door has recesses in both faces")), "{:?}", did.notes);
    // cut from both sides, the sheet needs a size and a corner (or pins) to be found again
    assert!(did.notes.iter().any(|n| n.contains("give the sheet's length and width, and X0 Y0 on a corner of the sheet, or alignment pins in Stock")), "{:?}", did.notes);
    camjob::apply(&mut j, "setup", &json!({"length": 240, "width": 160, "origin": "lower left", "place": "corner at the sketch origin"}), None).unwrap();
    let again = add_parts(&mut j, &[("Door".to_string(), panel("Door"))], &json!({"corners": "as cut"})).unwrap();
    assert!(!again.notes.iter().any(|n| n.contains("to turn the sheet over")), "{:?}", again.notes);

    let sk = part_sketches(&j, &HashMap::from([("Door".to_string(), panel("Door"))])).unwrap();
    let sides = side_jobs(&j);
    assert_eq!(sides.len(), 2);
    let top = camjob::build(&sides[0], &sk, "door").unwrap();
    let bottom = camjob::build(&sides[1], &sk, "door").unwrap();
    assert!(!top.program.text.contains("cut out") && bottom.program.text.contains("cut out"));
    // the door lies 7.5 mm in from the sheet's corner (half the 15 mm gap a 6 mm tool needs): its
    // groove, X 87.5 to 147.5 from above, is X 92.5 to 152.5 turned over left to right on the 240 mm
    // sheet; the 6 mm tool's centre keeps 3 mm and the 0.1 mm fit clearance inside that
    let g = x_at_depth(&bottom.program.text, -5.0);
    assert!((g[0] - 95.4).abs() < 0.05 && (g[1] - 149.6).abs() < 0.05, "{g:?}");
    assert!(!top.program.text.contains("from below") && bottom.program.text.contains("Door: recess 5 mm deep from below"));
    // the hole through the groove's floor is cut from the top, at X 117.5
    assert!(top.program.text.contains("X117.500") || top.program.text.contains("X117.5"), "the 6 mm hole");
}
