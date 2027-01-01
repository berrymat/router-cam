//! Shapes clicked in the model: kept with the operation, found again after the sketch changes.
use std::collections::HashMap;

use router_cam_core::camjob::{apply, build, default_job, only_op, tool_choices, v_width, form_fields, form_op, form_hook, walls, PICKED};
use router_cam_core::sketch::{find_pick, found_ref, pick, pick_ref, picked};
use serde_json::{json, Value};

fn sign() -> Value {
    serde_json::from_str(include_str!("sign-sketch.json")).unwrap()
}

/// The places in the sketch's list of the letters: what lies inside the board's outline.
fn letters(s: &Value) -> Vec<usize> {
    let board = s["profiles"].as_array().unwrap().iter().find(|p| p["curves"].as_array().unwrap().len() == 4 && !p["holes"].as_array().unwrap().is_empty()).unwrap();
    let set = |v: &Value| { let mut c: Vec<String> = v.as_array().unwrap().iter().map(|c| c.as_str().unwrap().into()).collect(); c.sort(); c };
    let holes: Vec<_> = board["holes"].as_array().unwrap().iter().map(set).collect();
    s["profiles"].as_array().unwrap().iter().enumerate().filter(|(_, p)| holes.contains(&set(&p["curves"]))).map(|(i, _)| i).collect()
}

fn job() -> Value {
    let mut j = default_job();
    apply(&mut j, "tool", &json!({"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7, "feed": 1000, "plunge": 400, "stepdown": 2}), None).unwrap();
    j
}

/// The same sketch with every curve called something else, as when its text is written afresh.
fn renamed(s: &Value) -> Value {
    let mut text = s.to_string();
    for c in s["curves"].as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        text = text.replace(&format!("\"{id}\""), &format!("\"new-{id}\""));
    }
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_pick_is_found_when_the_list_is_in_another_order() {
    let s = sign();
    let i = letters(&s)[0];
    let k = pick(&s, i).unwrap();
    let mut t = s.clone();
    t["profiles"].as_array_mut().unwrap().reverse();
    let n = s["profiles"].as_array().unwrap().len();
    assert_eq!(find_pick(&t, &k), Some(n - 1 - i));
}

#[test]
fn a_pick_is_found_by_its_place_when_its_curves_are_new() {
    let s = sign();
    for i in letters(&s) {
        assert_eq!(find_pick(&renamed(&s), &pick(&s, i).unwrap()), Some(i));
    }
}

#[test]
fn a_pick_is_found_when_the_shape_moved() {
    let s = sign();
    let i = letters(&s)[0];
    let k = pick(&s, i).unwrap();
    let mut t = s.clone();
    t["profiles"][i]["centroid_sketch"] = json!([500.0, 500.0]);
    assert_eq!(find_pick(&t, &k), Some(i));
}

#[test]
fn a_shape_that_is_gone_is_said_not_replaced() {
    let s = sign();
    let all = letters(&s);
    let picks: Vec<Value> = all.iter().map(|i| pick(&s, *i).unwrap()).collect();
    let mut t = renamed(&s);
    t["profiles"].as_array_mut().unwrap().remove(all[0]);
    let e = picked(&t, &picks, false).err().unwrap();
    assert!(e.contains(&format!("1 of the {} picked shapes", all.len())), "{e}");
    assert!(pick(&s, 999).is_err());
}

fn cut(job: &Value) -> f64 {
    let b = build(job, &HashMap::from([("Sign".to_string(), sign())]), "sign").unwrap();
    b.simulated.removed_cm3
}

#[test]
fn picking_every_letter_cuts_what_inner_shapes_cuts_and_one_letter_less() {
    let s = sign();
    let with = |params: Value| { let mut j = job(); apply(&mut j, "vcarve", &params, None).unwrap(); j };
    let picks = |of: &[usize]| of.iter().map(|i| pick(&s, *i).unwrap()).collect::<Vec<_>>();
    let all = letters(&s);
    let rule = cut(&with(json!({"sketch": "Sign", "tool": 3, "depth": 4})));
    let every = with(json!({"sketch": "Sign", "tool": 3, "depth": 4, "picked": picks(&all)}));
    assert_eq!(every["ops"][0]["shapes"], PICKED);
    assert!((cut(&every) - rule).abs() < 1e-6 * rule, "{} against {rule}", cut(&every));
    let one = cut(&with(json!({"sketch": "Sign", "tool": 3, "depth": 4, "picked": picks(&all[..1])})));
    assert!(one > 0.05 * rule && one < 0.95 * rule, "{one} of {rule}");
}

#[test]
fn a_kind_of_shape_replaces_the_picks_and_neither_keeps_them() {
    let s = sign();
    let mut j = job();
    let k = pick(&s, letters(&s)[0]).unwrap();
    apply(&mut j, "vcarve", &json!({"sketch": "Sign", "tool": 3, "picked": [k]}), None).unwrap();
    let id = j["ops"][0]["id"].clone();
    apply(&mut j, "vcarve", &json!({"id": id, "depth": 2}), None).unwrap();
    assert_eq!(j["ops"][0]["picked"], json!([k]));
    apply(&mut j, "vcarve", &json!({"id": id, "shapes": "inner shapes"}), None).unwrap();
    assert_eq!(j["ops"][0]["shapes"], "inner shapes");
    assert!(j["ops"][0]["picked"].is_null());
    let e = apply(&mut j, "vcarve", &json!({"id": id, "shapes": PICKED}), None).unwrap_err();
    assert!(e.contains("click the shapes"), "{e}");
}

#[test]
fn tools_chosen_by_name_become_numbers_and_a_number_given_stands() {
    let j = job();
    let f = |p: Value| form_op("vcarve", &p, &j).unwrap();
    assert_eq!(f(json!({}))["tool"], 3, "the first V-bit");
    assert_eq!(f(json!({"bit": "7"}))["tool"], 7);
    assert_eq!(f(json!({"bit": "7", "tool": 1}))["tool"], 1);
    let flat = f(json!({"wide": "flat bottom", "clear_bit": "1", "rest_bit": ""}));
    assert_eq!((&flat["clear_tool"], &flat["rest_tool"]), (&json!(1), &json!(0)));
    assert_eq!(f(json!({"wide": "v only"}))["clear_tool"], 0);
    assert_eq!(f(json!({"wide": "v only", "clear_tool": 1}))["clear_tool"], 1);
    assert!(form_op("vcarve", &json!({}), &default_job()).unwrap_err().contains("add a V-bit first"));
    assert!(form_op("vcarve", &json!({"wide": "flat bottom"}), &j).is_err());
}

#[test]
fn an_operation_goes_through_its_form_unchanged() {
    let mut j = job();
    apply(&mut j, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    apply(&mut j, "vcarve", &json!({"name": "letters", "sketch": "Sign", "tool": 3, "depth": 3, "start": 1, "clear_tool": 1, "rest_tool": 2}), None).unwrap();
    let before = j.clone();
    let back = form_op("vcarve", &form_fields(&j["ops"][0]), &j).unwrap();
    apply(&mut j, "vcarve", &back, None).unwrap();
    assert_eq!(j["ops"], before["ops"]);
}

#[test]
fn the_form_lists_tools_by_name_and_says_how_wide_the_bit_cuts() {
    let j = job();
    assert_eq!(tool_choices(&j, &["v-bit"]), vec![json!({"const": "3", "title": "T3: 60\u{b0} V-bit, 12.7 mm"})]);
    let h = form_hook("vcarve", &j, &json!({"depth": 6}), &[], &[]);
    assert_eq!(h["bit"]["default"], "3");
    assert!(h["depth"]["hint"].as_str().unwrap().contains("6.93 mm"), "{h}");
    assert!(h["shapes"]["visible"].is_null());
    assert_eq!(form_hook("vcarve", &j, &json!({"picks": [{"type": "profile"}]}), &[], &[])["shapes"]["visible"], false);
    assert!(form_hook("vcarve", &default_job(), &json!({}), &[], &[])["bit"]["hint"].as_str().unwrap().contains("no V-bit"));
    assert!((v_width(&json!({"angle": 60, "diameter": 5.0}), 50.0) - 5.0).abs() < 1e-9, "never wider than the bit");
}

#[test]
fn a_preview_hangs_each_cut_from_the_boards_face() {
    let mut j = job();
    apply(&mut j, "vcarve", &json!({"sketch": "Sign", "tool": 3, "depth": 4}), None).unwrap();
    apply(&mut j, "profile", &json!({"sketch": "Sign", "tool": 1}), None).unwrap();
    let one = only_op(&j, j["ops"][0]["id"].as_str());
    assert_eq!(one["ops"].as_array().unwrap().len(), 1);
    assert_eq!(only_op(&j, None)["ops"][0]["type"], "profile");
    let b = build(&one, &HashMap::from([("Sign".to_string(), sign())]), "sign").unwrap();
    let (all, left) = walls(&b.path, 1000, None, |p| p);
    assert_eq!(left, 0);
    let deepest = all.iter().flat_map(|w| &w.1).map(|p| p[2]).fold(0.0, f64::min);
    assert!((deepest + b.simulated.deepest).abs() < 0.05, "{deepest} against {}", b.simulated.deepest);
    for (top, tip) in &all {
        assert!(top.len() == tip.len() && top.len() > 1);
        assert!(top.iter().zip(tip).all(|(a, b)| a[2] > b[2] && a[0] == b[0] && a[1] == b[1]));
        let ends = (top[0], top[top.len() - 1]);
        assert!(top.len() == 2 || (ends.0[0] - ends.1[0]).hypot(ends.0[1] - ends.1[1]) >= 0.02, "no closed wall");
    }
    let (some, left) = walls(&b.path, 3, None, |p| p);
    assert_eq!((some.len(), left), (3, all.len() - 3));
}

fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// A job with one operation, on the sketch given, and what it cuts.
fn made(kind: &str, sketch: &Value, name: &str, mut params: Value, picks: &[Value]) -> Result<router_cam_core::camjob::Built, String> {
    let mut j = job();
    apply(&mut j, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    params["sketch"] = json!(name);
    if !picks.is_empty() {
        params["picked"] = json!(picks);
    }
    apply(&mut j, kind, &params, None)?;
    build(&j, &HashMap::from([(name.to_string(), sketch.clone())]), "x")
}

/// The picks of every shape for which `inside` (does it lie in another one?) is as given.
fn shapes(s: &Value, inside: bool) -> Vec<Value> {
    let set = |v: &Value| { let mut c: Vec<String> = v.as_array().unwrap().iter().map(|c| c.as_str().unwrap().into()).collect(); c.sort(); c };
    let all = s["profiles"].as_array().unwrap();
    let holes: Vec<_> = all.iter().flat_map(|p| p["holes"].as_array().cloned().unwrap_or_default()).map(|h| set(&h)).collect();
    (0..all.len()).filter(|i| holes.contains(&set(&all[*i]["curves"])) == inside).map(|i| pick(s, i).unwrap()).collect()
}

#[test]
fn every_operation_cuts_picked_shapes_as_it_cuts_that_kind() {
    let plate = read(include_str!("plate-sketch.json"));
    let round = |k: &Value| k["curves"].as_array().unwrap().len() == 1;
    let inside = shapes(&plate, true);
    let (holes, inner): (Vec<Value>, Vec<Value>) = inside.into_iter().partition(round);
    let outline = shapes(&plate, false);
    assert!(!holes.is_empty() && !inner.is_empty() && !outline.is_empty());
    // the kind of shape, and the same shapes picked; an auto side is outside an outline and inside a hole
    for (kind, shapes, picks, params) in [
        ("profile", "outlines", &outline, json!({"tool": 1, "tabs": 2})),
        ("profile", "round holes", &holes, json!({"tool": 2, "tabs": 0})),
        ("profile", "inner shapes", &inner, json!({"tool": 1, "tabs": 2})),
        ("pocket", "inner shapes", &inner, json!({"tool": 1, "depth": 4, "rest_tool": 2})),
        ("pocket", "round holes", &holes, json!({"tool": 2, "depth": 4})),
        ("drill", "round holes", &holes, json!({"tool": 2})),
        ("chamfer", "outlines", &outline, json!({"tool": 3})),
        ("chamfer", "round holes", &holes, json!({"tool": 3})),
        ("engrave", "outlines", &outline, json!({"tool": 3})),
        ("engrave", "inner shapes", &inner, json!({"tool": 3})),
        ("inlay", "inner shapes", &inner, json!({"tool": 3, "clear_tool": 2})),
        ("inlay", "inner shapes", &inner, json!({"tool": 3, "clear_tool": 2, "part": "plug"})),
    ] {
        let mut by_kind = params.clone();
        by_kind["shapes"] = json!(shapes);
        let rule = made(kind, &plate, "Plate", by_kind, &[]).unwrap();
        let picked = made(kind, &plate, "Plate", params, picks).unwrap();
        let (a, b) = (rule.simulated.removed_cm3, picked.simulated.removed_cm3);
        assert!(a > 0.0 && (a - b).abs() < 1e-6 * a, "{kind} {shapes}: {b} against {a}");
        assert_eq!(rule.limits.bounds, picked.limits.bounds, "{kind} {shapes}");
    }
}

#[test]
fn a_shape_that_is_not_a_circle_is_not_drilled() {
    let plate = read(include_str!("plate-sketch.json"));
    let e = made("drill", &plate, "Plate", json!({"tool": 1}), &shapes(&plate, false)).err().unwrap();
    assert!(e.contains("is not a circle"), "{e}");
}

#[test]
fn an_engraving_runs_along_the_lines_picked_and_no_others() {
    let s = read(include_str!("lines-sketch.json"));
    let closed: Vec<&str> = s["profiles"].as_array().unwrap().iter().flat_map(|p| p["curves"].as_array().unwrap()).map(|c| c.as_str().unwrap()).collect();
    let open: Vec<&str> = s["curves"].as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).filter(|c| !closed.contains(c)).collect();
    let line = |id: &str| pick_ref(&s, &json!({"type": "external_sketch_curve", "sketch": 1, "id": id})).unwrap();
    let every: Vec<Value> = open.iter().map(|id| line(id)).collect();
    let cut = |params: Value, picks: &[Value]| made("engrave", &s, "Tag", params, picks).unwrap().simulated.removed_cm3;
    let rule = cut(json!({"tool": 3, "depth": 1, "shapes": "open lines"}), &[]);
    let all = cut(json!({"tool": 3, "depth": 1}), &every);
    assert!((all - rule).abs() < 1e-6 * rule, "{all} against {rule}");
    let one = cut(json!({"tool": 3, "depth": 1}), &every[..1]);
    assert!(one > 0.0 && one < 0.95 * rule, "{one} of {rule}");
    // an edge of a closed shape is a line too, and goes with a shape in one operation
    assert!(cut(json!({"tool": 3, "depth": 1}), &[line(closed[0])]) > 0.0);
    // found again by its ends when it is called something else
    let again = renamed(&s);
    assert_eq!(found_ref(&again, &every[0]).unwrap()["id"], json!(format!("new-{}", open[0])));
    assert_eq!(found_ref(&s, &every[0]).unwrap(), json!({"type": "external_sketch_curve", "sketch": s["id"], "id": open[0]}));
    // nothing else cuts a line
    let e = made("pocket", &s, "Tag", json!({"tool": 1}), &every[..1]).err().unwrap();
    assert!(e.contains("only an engraving"), "{e}");
}

#[test]
fn every_operation_goes_through_its_form_unchanged() {
    let mut j = job();
    apply(&mut j, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    apply(&mut j, "tool", &json!({"number": 4, "kind": "ball nose", "diameter": 6}), None).unwrap();
    for (kind, params) in [
        ("profile", json!({"tool": 2, "shapes": "round holes", "diameter": 8, "side": "inside", "tabs": 0, "corners": "dogbone"})),
        ("pocket", json!({"tool": 1, "rest_tool": 2, "depth": 3})),
        ("pocket", json!({"tool": 2, "depth": 3})),
        ("drill", json!({"tool": 2, "through": false, "depth": 5, "face": "bottom"})),
        ("chamfer", json!({"tool": 3, "width": 2, "tip_offset": 0.2})),
        ("engrave", json!({"tool": 4, "depth": 1})),
        ("inlay", json!({"tool": 3, "clear_tool": 1, "rest_tool": 2, "part": "plug"})),
        ("inlay", json!({"tool": 3})),
        ("facing", json!({"tool": 1, "direction": "along Y", "outline": false})),
        ("relief", json!({"tool": 4, "rough_tool": 1, "body": "Dome", "boundary": "Edge"})),
        ("relief", json!({"tool": 4, "body": "Dome"})),
    ] {
        apply(&mut j, kind, &params, Some("Plate")).unwrap();
        let before = j.clone();
        let fields = form_fields(j["ops"].as_array().unwrap().last().unwrap());
        assert!(fields["tool"].is_null() && fields["bit"].is_string(), "{fields}");
        let back = form_op(kind, &fields, &j).unwrap();
        apply(&mut j, kind, &back, None).unwrap();
        assert_eq!(j["ops"], before["ops"], "{kind}");
    }
}

/// What the app gives an entry: the form's defaults, then the hook's, then what the script says.
fn filled(kind: &str, job: &Value, given: &Value) -> Value {
    let manifest = read(include_str!("../../router-cam/plugin.json"));
    let schema = manifest["runtime"]["entries"].as_array().unwrap().iter().find(|e| e["name"] == kind).unwrap()["input_schema"]["properties"].clone();
    let mut all = json!({});
    for (k, v) in schema.as_object().unwrap() {
        if !v["default"].is_null() {
            all[k] = v["default"].clone();
        }
    }
    let over = |all: &mut Value| given.as_object().unwrap().iter().for_each(|(k, v)| all[k] = v.clone());
    over(&mut all);
    let keys: Vec<String> = schema.as_object().unwrap().keys().cloned().collect();
    let hook = form_hook(kind, job, &all, &[], &keys);
    for (k, v) in hook.as_object().unwrap() {
        assert!(keys.contains(k), "{kind} has no field {k}");
        // the app discards a reply whose choices are not the form's own, in the form's order
        if let (Some(choices), Some(options)) = (v["choices"].as_array(), schema[k]["oneOf"].as_array()) {
            let at: Vec<_> = choices.iter().map(|c| options.iter().position(|o| o["const"] == *c).unwrap_or_else(|| panic!("{kind} {k}: {c}"))).collect();
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{kind} {k}: choices out of order");
        }
        if !v["default"].is_null() {
            all[k] = v["default"].clone();
        }
    }
    over(&mut all);
    all
}

#[test]
fn a_script_that_changes_one_thing_changes_nothing_else() {
    let s = sign();
    let mut j = job();
    apply(&mut j, "tool", &json!({"number": 2, "diameter": 3.175}), None).unwrap();
    apply(&mut j, "tool", &json!({"number": 4, "kind": "ball nose", "diameter": 6}), None).unwrap();
    apply(&mut j, "tool", &json!({"number": 5, "kind": "v-bit", "angle": 90, "diameter": 12.7}), None).unwrap();
    let k = json!([pick(&s, letters(&s)[0]).unwrap()]);
    for (kind, params) in [
        ("profile", json!({"tool": 2, "shapes": "round holes", "diameter": 8, "through": false, "depth": 3, "side": "inside", "tabs": 1, "tab_width": 4, "corners": "dogbone"})),
        ("profile", json!({"tool": 2, "picked": k})),
        ("pocket", json!({"tool": 2, "shapes": "round holes", "depth": 3, "face": "bottom"})),
        ("pocket", json!({"tool": 1, "rest_tool": 2, "depth": 3, "picked": k})),
        ("drill", json!({"tool": 2, "through": false, "depth": 5, "diameter": 3})),
        ("drill", json!({"tool": 2, "picked": k})),
        ("vcarve", json!({"tool": 5, "clear_tool": 1, "rest_tool": 2, "depth": 3, "start": 1, "picked": k})),
        ("chamfer", json!({"tool": 5, "shapes": "round holes", "width": 2, "tip_offset": 0.2})),
        ("engrave", json!({"tool": 4, "depth": 1, "shapes": "outlines"})),
        ("inlay", json!({"tool": 5, "clear_tool": 1, "rest_tool": 2, "part": "plug", "shapes": "outlines", "depth": 5, "plug_start": 3, "plug_flat": 3})),
        ("facing", json!({"tool": 2, "depth": 0.4, "direction": "along Y", "outline": false, "stepover": 0.3})),
        ("relief", json!({"tool": 4, "rough_tool": 1, "body": "Dome", "boundary": "Edge", "boundary_edge": "on the line", "stepover": 0.05})),
    ] {
        apply(&mut j, kind, &params, Some("Sign")).unwrap();
        let before = j["ops"].as_array().unwrap().last().unwrap().clone();
        let id = before["id"].clone();
        let mut edit = |given: Value| {
            let all = form_op(kind, &filled(kind, &j, &given), &j).unwrap();
            apply(&mut j, kind, &all, None).unwrap();
            j["ops"].as_array().unwrap().last().unwrap().clone()
        };
        assert_eq!(edit(json!({"id": id})), before, "{kind}");
        let mut named = before.clone();
        named["name"] = json!("renamed");
        assert_eq!(edit(json!({"id": id, "name": "renamed"})), named, "{kind}");
    }
}

#[test]
fn a_new_operation_starts_with_what_suits_the_job() {
    let mut j = job();
    j["stock"]["thickness"] = json!(9.0);
    assert_eq!(filled("pocket", &j, &json!({}))["depth"], 3.0);
    assert_eq!(filled("profile", &j, &json!({}))["tabs"], 4);
    assert_eq!(filled("profile", &j, &json!({"shapes": "round holes"}))["tabs"], 0);
    assert_eq!(filled("profile", &j, &json!({"shapes": "round holes", "tabs": 2}))["tabs"], 2);
    assert_eq!(filled("inlay", &j, &json!({"depth": 4}))["plug_start"], 2.0);
    for kind in ["profile", "pocket", "drill", "vcarve", "chamfer", "engrave", "inlay", "facing", "relief"] {
        assert!(filled(kind, &j, &json!({}))["bit"].is_string(), "{kind}");
    }
    assert_eq!(filled("inlay", &j, &json!({}))["clear_bit"], "1");
    assert_eq!(filled("inlay", &j, &json!({"clear_bit": ""}))["clear_bit"], "");
}

#[test]
fn a_form_left_with_no_picks_goes_back_to_a_kind_of_shape() {
    let s = sign();
    let mut j = job();
    apply(&mut j, "drill", &json!({"sketch": "Sign", "tool": 1, "picked": [pick(&s, 0).unwrap()]}), None).unwrap();
    let mut form = form_fields(&j["ops"][0]);
    form.as_object_mut().unwrap().remove("shapes"); // the drilling's form does not show it
    let back = form_op("drill", &form, &j).unwrap();
    apply(&mut j, "drill", &back, None).unwrap();
    assert_eq!(j["ops"][0]["shapes"], "round holes");
}

#[test]
fn the_forms_say_what_the_figures_come_to() {
    let mut j = job();
    apply(&mut j, "tool", &json!({"number": 5, "kind": "roundover bit", "diameter": 12.7, "round_radius": 3.175}), None).unwrap();
    let h = |kind: &str, v: Value| form_hook(kind, &j, &v, &["Edge".to_string()], &[]);
    let says = |h: &Value, key: &str, what: &str| assert!(h[key]["hint"].as_str().is_some_and(|t| t.contains(what)), "{key}: {h}");
    let step = j["tools"][0]["stepdown"].as_f64().unwrap();
    says(&h("pocket", json!({"depth": 2.0 * step})), "depth", "in 2 passes");
    says(&h("pocket", json!({"depth": step})), "depth", "in one pass");
    says(&h("profile", json!({"through": true})), "through", "passes");
    says(&h("engrave", json!({"bit": "3", "depth": 1})), "depth", "1.15 mm wide");
    says(&h("inlay", json!({"depth": 5, "plug_start": 3.5})), "plug_start", "1.5 mm under the plug");
    says(&h("chamfer", json!({"bit": "3", "width": 1})), "width", "deep");
    let round = h("chamfer", json!({"bit": "5", "width": 1}));
    says(&round, "bit", "R3.175");
    assert_eq!(round["width"]["visible"], false);
    let r = h("relief", json!({"within": "none"}));
    assert_eq!(r["within"]["choices"][1]["const"], "Edge");
    assert_eq!(r["boundary_edge"]["visible"], false);
    assert!(h("relief", json!({"within": "Edge"}))["boundary_edge"].is_null());
}

#[test]
fn a_drilling_is_previewed_as_holes_of_the_tools_width_and_a_cut_in_one_pass() {
    let plate = read(include_str!("plate-sketch.json"));
    let mut j = job();
    apply(&mut j, "drill", &json!({"sketch": "Plate", "tool": 1}), None).unwrap();
    apply(&mut j, "profile", &json!({"sketch": "Plate", "tool": 1, "tabs": 0}), None).unwrap();
    let see = |id: &str, hole| {
        let b = build(&only_op(&j, Some(id)), &HashMap::from([("Plate".to_string(), plate.clone())]), "x").unwrap();
        walls(&b.path, 1000, hole, |p| p).0
    };
    let holes = plate["profiles"].as_array().unwrap().iter().filter(|p| p["curves"].as_array().unwrap().len() == 1).count();
    let rings = see("op1", Some(6.0));
    assert_eq!(rings.len(), 2 * holes, "two halves for each");
    let (a, b) = (rings[0].0[0], rings[0].0[8]);
    assert!(((a[0] - b[0]).hypot(a[1] - b[1]) - 6.0).abs() < 1e-6);
    let round = see("op2", None);
    let long: f64 = round.iter().flat_map(|w| w.0.windows(2)).map(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1])).sum();
    let edge = plate["curves"].as_array().unwrap().len();
    assert!(long > 0.0 && round.len() <= 4, "{} walls, {long} mm, {edge} curves", round.len());
}


#[test]
fn no_wall_of_a_preview_touches_itself() {
    let plate = read(include_str!("plate-sketch.json"));
    let mut j = job();
    apply(&mut j, "pocket", &json!({"sketch": "Plate", "tool": 1, "depth": 5}), None).unwrap();
    let b = build(&only_op(&j, None), &HashMap::from([("Plate".to_string(), plate)]), "x").unwrap();
    let (all, left) = walls(&b.path, 1000, None, |p| p);
    assert!(all.len() > 10 && left == 0, "{} walls", all.len());
    for (top, _) in &all {
        for (i, a) in top.iter().enumerate() {
            assert!(top[i + 1..].iter().all(|b| (a[0] - b[0]).hypot(a[1] - b[1]) > 0.005), "{top:?}");
        }
    }
}
