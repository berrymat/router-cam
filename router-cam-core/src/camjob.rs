//! A CAM job kept in a design: stock, tools and an ordered list of operations.
//!
//! The job is plain JSON (it is what the plugin stores in the design):
//!
//! ```json
//! {"stock": {"thickness": 18, "overcut": 0.3, "safe_z": 10, "file": "part.nc"},
//!  "tools": [{"id": "t1", "number": 1, "name": "6 mm end mill", "diameter": 6, "rpm": 18000,
//!             "feed": 2500, "plunge": 1500, "stepdown": 2.5, "stepover": 0.4}],
//!  "ops":   [{"id": "op1", "type": "profile", "name": "cut out", "sketch": "Plate",
//!             "shapes": "outlines", "diameter": 0, "tool": 1, "through": true, "depth": 6,
//!             "side": "auto", "tabs": 4, "tab_width": 8, "tab_height": 3}]}
//! ```
//!
//! `apply` changes a job the way one panel or menu action does; `build` turns
//! a job and its sketches into checked G-code. Neither touches SolidCraft.

use std::collections::HashMap;

use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline};
use serde_json::{json, Map, Value};

use crate::gcode::{emit, measure, split_each, Op, Program, Setup, ToolSpec, DATUM, MAX_FILE};
use crate::relief::{allowed, within, carve_with, cell_for, gouge_with, height_map, height_map_over, Cut, Cutter, HeightMap, Keep, Mesh};
use crate::panel::Panel;
use crate::path::{Kind, drill, facing, floor_step, left_standing, open_line, pocket_inset, rest_inset, pocket_relieved, profile_at, profile_relieved, offset_loops, reliefs, ring_of, Corners, Ring, Segment, Tabs};
use crate::preview;
use crate::sim::Taper;
use crate::sketch::{self, open_paths, parts, Hole, Part};
use crate::vcarve::{vcarve, vcarve_from};
use crate::verify::{verify, verify_spanning, Limits, Span, NOWHERE};

pub const SHAPES: [&str; 3] = ["outlines", "round holes", "inner shapes"];

/// Where the program's X0 Y0 can be: the sketch's own origin, or a place on the stock.
pub const ORIGINS: [&str; 6] = ["sketch origin", "lower left", "lower right", "upper left", "upper right", "centre"];
/// What an engraving can run along: lines that close no shape, or the edges of shapes.
pub const ENGRAVE_SHAPES: [&str; 4] = ["open lines", "outlines", "round holes", "inner shapes"];
/// Which way a facing operation's lines run.
pub const CORNERS: [&str; 3] = ["as cut", "dogbone", "t-bone"];
pub const MATERIALS: [&str; 6] = ["as entered", "softwood", "hardwood", "plywood", "MDF", "acrylic"];
pub const INLAY_PARTS: [&str; 2] = ["pocket", "plug"];
/// A ball nose, tapered or not, is for carving a relief or engraving a groove: its rounded end cuts
/// no flat floor. A bowl bit is for pockets with a rounded floor, and for grooves.
/// A roundover bit rounds edges over, with the chamfer operation.
pub const TOOL_KINDS: [&str; 6] = ["end mill", "v-bit", "ball nose", TAPERED, BOWL, ROUNDOVER];
pub const TAPERED: &str = "tapered ball nose";

/// A tapered ball nose's shape; None for any other tool.
fn taper_of(t: &Value) -> Option<Taper> {
    (t["kind"].as_str() == Some(TAPERED)).then(|| Taper { tip: t["tip_radius"].as_f64().unwrap_or(0.5), side: t["taper"].as_f64().unwrap_or(5.0) })
}

pub const BOWL: &str = "bowl bit";

/// The radius of a bowl bit's rounded corners; 0 for any other tool.
fn corner_of(t: &Value) -> f64 {
    if t["kind"].as_str() == Some(BOWL) { t["corner_radius"].as_f64().unwrap_or(0.0) } else { 0.0 }
}

pub const ROUNDOVER: &str = "roundover bit";

/// The radius a roundover bit leaves on an edge; 0 for any other tool.
pub fn round_of(t: &Value) -> f64 {
    if t["kind"].as_str() == Some(ROUNDOVER) { t["round_radius"].as_f64().unwrap_or(0.0) } else { 0.0 }
}

/// How a tool cuts a chamfer: how wide it is seen from above, how far off the edge the tool's
/// axis runs, and how deep. A roundover bit has only one way: its tip's rim on the edge, its radius deep.
fn chamfer_cut(o: &Value, t: &Value) -> (f64, f64, f64) {
    let round = round_of(t);
    if round > 0.0 {
        return (round, t["diameter"].as_f64().unwrap_or(6.0) / 2.0 - round, round);
    }
    let (width, off) = (o["width"].as_f64().unwrap_or(1.0), o["tip_offset"].as_f64().unwrap_or(0.5));
    (width, off, chamfer_depth(width, off, t["angle"].as_f64().unwrap_or(60.0)))
}

/// How much less than its radius a bowl bit cuts sideways at the wood's face, `depth` above its
/// tip: something only in a cut shallower than its corners are round.
fn narrower(t: &Value, depth: f64) -> f64 {
    let c = corner_of(t);
    if depth < c { c - (2.0 * c * depth - depth * depth).sqrt() } else { 0.0 }
}

/// The stepover for a tool in this pocket: a bowl bit's passes lie close enough together for its
/// flat middle to leave no more than 0.01 mm standing between them.
fn pocket_stepover(t: &Value, outer: &Polyline<f64>, islands: &[Polyline<f64>]) -> f64 {
    let (own, d, c) = (t["stepover"].as_f64().unwrap_or(0.4), t["diameter"].as_f64().unwrap_or(6.0), corner_of(t));
    if c <= 0.0 {
        return own;
    }
    let flat = d / 2.0 - c + (0.02 * c - 0.0001).max(0.0).sqrt();
    own.min(floor_step(outer, islands, flat) / d).max(0.05)
}

/// Why a ball nose, a bowl bit or a roundover bit does not suit the part an operation gives it, if so.
fn misfit(o: &Value, job: &Value) -> Option<String> {
    let tool = |key: &str| {
        let n = o[key].as_i64().unwrap_or(0);
        job["tools"].as_array().and_then(|ts| ts.iter().find(|t| t["number"].as_i64() == Some(n))).map(|t| (n, t))
    };
    let what = |t: &Value| if is_ball(t) { Some("ball nose") } else { [BOWL, ROUNDOVER].into_iter().find(|k| t["kind"].as_str() == Some(*k)) };
    let kind = o["type"].as_str().unwrap_or("");
    let (n, t) = tool("tool")?;
    let needs = match kind {
        "vcarve" | "inlay" => "a V-bit",
        "chamfer" => "a V-bit or a roundover bit",
        "relief" => "a ball nose, or an end mill",
        _ => "an end mill",
    };
    if is_ball(t) && !["relief", "engrave"].contains(&kind) {
        return Some(format!("tool {n} is a ball nose, which is for carving a relief or engraving a groove; a {kind} needs {needs}"));
    }
    if round_of(t) > 0.0 && kind != "chamfer" {
        return Some(format!("tool {n} is a roundover bit, which is for rounding edges over with a chamfer; a {kind} needs {needs}"));
    }
    let corner = corner_of(t);
    if corner > 0.0 {
        if !["pocket", "engrave"].contains(&kind) {
            return Some(format!("tool {n} is a bowl bit, which is for pockets with a rounded floor and for grooves; a {kind} needs {needs}"));
        }
        if o["through"].as_bool().unwrap_or(false) {
            return Some(format!("tool {n} is a bowl bit, whose rounded corners do not cut cleanly through; give the pocket a depth, or use an end mill"));
        }
        if let Some(c) = o["corners"].as_str().filter(|c| *c != CORNERS[0]) {
            return Some(format!("tool {n} is a bowl bit: a {c} is for parts with square edges, which its rounded floor would not let in; use an end mill, or leave the corners as they are"));
        }
    }
    if let Some((c, w)) = tool("clear_tool").and_then(|(c, t)| Some((c, what(t)?))) {
        return Some(format!("tool {c} is a {w}; flat clearing needs an end mill"));
    }
    if let Some((c, r)) = tool("rest_tool") {
        if corner > 0.0 {
            if (corner_of(r) - corner).abs() > 0.05 {
                return Some(format!("after a bowl bit the rest tool must be a thinner bowl bit with the same corner radius, {corner} mm, for the floor to meet the wall alike; tool {c} is not"));
            }
        } else if let Some(w) = what(r) {
            return Some(format!("tool {c} is a {w}; rest cuts need an end mill"));
        }
    }
    let (c, w) = tool("rough_tool").filter(|(_, r)| !is_ball(r)).and_then(|(c, r)| Some((c, what(r)?)))?;
    Some(format!("tool {c} is a {w}; roughing needs an end mill or a ball nose"))
}

/// Whether a tool has a rounded end, tapered or not.
fn is_ball(t: &Value) -> bool {
    t["kind"].as_str() == Some("ball nose") || taper_of(t).is_some()
}
pub const FACING_WAYS: [&str; 2] = ["along X", "along Y"];
/// Where a relief's finishing tool stops at a boundary: its edge at the line, or its centre.
pub const BOUNDARY_EDGES: [&str; 2] = ["inside the line", "on the line"];
/// What takes a relief's boundary away again (an empty form field keeps the old one).
const BOUNDARY_NONE: [&str; 2] = ["none", "-"];
/// Where a stock of a given size lies in the sketch.
pub const PLACES: [&str; 2] = ["centred on the drawing", "corner at the sketch origin"];
/// Where the program's Z0 can be.
pub const Z_ZEROS: [&str; 2] = ["top of the stock", "machine bed"];
/// Which face of the board an operation cuts: the top, or the bottom after turning the board over.
pub const FACES: [&str; 2] = ["top", "bottom"];
/// How the board is turned over for its bottom: its left edge goes to the right (about a line
/// along Y), or its front edge to the back (about a line along X).
pub const FLIPS: [&str; 2] = ["left to right", "front to back"];
/// The sketch name the alignment pins' holes are cut from.
const PINS: &str = "\u{0}alignment pins";

/// Whether some operation cuts the bottom of the board.
pub fn two_sided(job: &Value) -> bool {
    job["ops"].as_array().is_some_and(|ops| ops.iter().any(|o| o["face"].as_str() == Some(FACES[1])))
}

/// The job as one job for each side of the board it cuts: the top's, then the bottom's, each
/// writing its files with -top or -bottom before the ending. A job cut from the top only is
/// given back as it is. Each carries the whole job, so the stock lies where it does for both.
pub fn side_jobs(job: &Value) -> Vec<Value> {
    if !two_sided(job) {
        return vec![job.clone()];
    }
    let file = job["stock"]["file"].as_str().unwrap_or("part.nc").to_string();
    let (name, ending) = stem(&file);
    let pins = job["stock"]["pin_tool"].as_i64().unwrap_or(0) > 0;
    FACES
        .iter()
        .filter(|f| (pins && **f == FACES[0]) || job["ops"].as_array().is_some_and(|ops| ops.iter().any(|o| o["face"].as_str().unwrap_or(FACES[0]) == **f)))
        .map(|f| {
            let mut one = job.clone();
            one["stock"]["cut_side"] = json!(f);
            one["stock"]["file"] = json!(format!("{name}-{f}{ending}"));
            one
        })
        .collect()
}

/// Where the bottom side's cuts are in the design: its program is drawn mirrored, with Z0 on
/// the board's bottom face.
#[derive(Debug, Clone, Copy)]
pub struct Underside {
    /// Turned over about a line along Y (true), at x = `centre`, or along X, at y = `centre`.
    pub along_y: bool,
    pub centre: f64,
    /// The design's Z of the board's bottom face.
    pub bottom_z: f64,
}

impl Underside {
    pub fn mirror(&self, p: [f64; 2]) -> [f64; 2] {
        if self.along_y { [2.0 * self.centre - p[0], p[1]] } else { [p[0], 2.0 * self.centre - p[1]] }
    }
}

/// A loop seen in a mirror, going round the same way as before.
fn mirrored(pl: &Polyline<f64>, m: &dyn Fn([f64; 2]) -> [f64; 2]) -> Polyline<f64> {
    let mut out = Polyline::new();
    for v in pl.iter_vertexes() {
        let p = m([v.x, v.y]);
        out.add(p[0], p[1], -v.bulge);
    }
    out.set_is_closed(pl.is_closed());
    if pl.is_closed() {
        out.invert_direction_mut();
    }
    out
}

fn mirrored_part(p: &Part, m: &dyn Fn([f64; 2]) -> [f64; 2]) -> Part {
    Part {
        outer: mirrored(&p.outer, m),
        holes: p
            .holes
            .iter()
            .map(|h| Hole { pline: mirrored(&h.pline, m), circle: h.circle.map(|(c, d)| (m(c), d)), islands: h.islands.iter().map(|i| mirrored(i, m)).collect(), label: h.label.clone(), grow: h.grow })
            .collect(),
    }
}

/// A closed circle as a loop.
fn circle_loop(c: [f64; 2], d: f64) -> Polyline<f64> {
    let mut pl = Polyline::new_closed();
    pl.add(c[0] - d / 2.0, c[1], 1.0);
    pl.add(c[0] + d / 2.0, c[1], 1.0);
    pl
}

/// Travel in X, Y and Z (mm) of the Onefinity Gen 2 Elite sizes. X and Y are the
/// cutting areas Easel's machine page lists for the series (Woodworker 33 x 33 in,
/// Journeyman 49 x 33 in, Foreman 49 x 49.125 in; easel.com/partners/machines/
/// onefinity-elite-series-gen2, read 2026-12-12), rounded down to a millimetre.
/// Onefinity's launch post gives the Foreman 49 in by 49-3/8 in and the Z-20
/// slider "160mm of total travel distance" (forum.onefinitycnc.com/t/36549); the
/// smaller Foreman figure is used. Not measured on a machine.
pub const MACHINES: [(&str, [f64; 3]); 3] = [
    ("Onefinity Woodworker", [838.0, 838.0, 160.0]),
    ("Onefinity Journeyman", [1244.0, 838.0, 160.0]),
    ("Onefinity Foreman", [1244.0, 1247.0, 160.0]),
];

pub fn default_job() -> Value {
    json!({
        "stock": {"thickness": 18.0, "overcut": 0.3, "safe_z": 10.0, "file": "part.nc", "split_tools": true, "atc": false, "arcs": true,
                  "fit_clearance": 0.1,
                  "length": 0.0, "width": 0.0, "place": PLACES[0], "origin": ORIGINS[0], "z_zero": Z_ZEROS[0],
                  "machine": "none", "travel_x": 0.0, "travel_y": 0.0, "travel_z": 0.0,
                  "flip": FLIPS[0], "pin_tool": 0, "pin_depth": 10.0},
        "tools": [{"id": "t1", "number": 1, "name": "6 mm end mill", "diameter": 6.0, "rpm": 18000,
                   "feed": 2500.0, "plunge": 1500.0, "stepdown": 2.5, "stepover": 0.4}],
        "ops": []
    })
}

/// The tool library with `job`'s tools put in: a tool takes the place of the one
/// with its number, the others stay. In tool number order, without the job's ids.
pub fn library_with(library: &Value, job: &Value) -> Value {
    let mut tools: Vec<Value> = library.as_array().cloned().unwrap_or_default();
    for t in job["tools"].as_array().into_iter().flatten() {
        let mut t = t.clone();
        if let Some(o) = t.as_object_mut() {
            o.remove("id");
        }
        tools.retain(|l| l["number"].as_i64() != t["number"].as_i64());
        tools.push(t);
    }
    tools.sort_by_key(|t| t["number"].as_i64().unwrap_or(0));
    Value::Array(tools)
}

/// The library without tool `number`, and whether it was there.
pub fn library_without(library: &Value, number: i64) -> (Value, bool) {
    let tools: Vec<Value> = library.as_array().cloned().unwrap_or_default();
    let kept: Vec<Value> = tools.iter().filter(|t| t["number"].as_i64() != Some(number)).cloned().collect();
    let was = kept.len() != tools.len();
    (Value::Array(kept), was)
}

/// Where a job's tool stands with the library, for the Tools table: "saved" when
/// the library holds it as it is here, "differs" when the library's tool of that
/// number has other settings, "no" when the library has no tool of that number.
pub fn library_state(library: &Value, tool: &Value) -> &'static str {
    let mut mine = tool.clone();
    if let Some(o) = mine.as_object_mut() {
        o.remove("id");
    }
    match library.as_array().into_iter().flatten().find(|l| l["number"].as_i64() == tool["number"].as_i64()) {
        Some(l) if *l == mine => "saved",
        Some(_) => "differs",
        None => "no",
    }
}

/// The library's tool numbers as text, "1, 2, 7", or "none".
pub fn library_numbers(library: &Value) -> String {
    let n: Vec<String> = library.as_array().into_iter().flatten().filter_map(|t| t["number"].as_i64()).map(|n| n.to_string()).collect();
    if n.is_empty() { "none".into() } else { n.join(", ") }
}

/// What importing a CarveCo tool database did to the tool library.
#[derive(Debug, PartialEq)]
pub struct CarvecoImport {
    /// The library with the new tools in, in tool number order.
    pub library: Value,
    /// The numbers the new tools were given.
    pub added: Vec<i64>,
    /// How many of the file's tools the words picked.
    pub matched: usize,
    /// The picked tools that did not come in: the reason, then the tool's name.
    pub left_out: Vec<(String, String)>,
}

/// The tool library with a CarveCo tool database's tools put in. `only` picks the tools:
/// every word of it must be in a tool's name or in the names of its groups (in any case);
/// no words pick them all. A tool comes in under the lowest number that neither the library
/// nor `taken` (the numbers of the design's own tools) uses, in millimetres and mm/min. Left out: a tool the library already has by name, a type
/// that is not an end mill, a ball nose (tapered or not), a bowl bit, a roundover bit or a V-bit, and a tool in units not met yet.
/// `Err`, with nothing brought in, when more tools would come in than there are numbers
/// free: a maker's whole catalogue is not a tool library.
pub fn library_with_carveco(library: &Value, db: &crate::tdb::Database, only: &str, taken: &[i64]) -> Result<CarvecoImport, String> {
    library_with_carveco_picked(library, db, only, None, taken)
}

/// What a CarveCo tool is here, or why there is no such tool type.
fn carveco_kind(t: &crate::tdb::Tool) -> Result<&'static str, &'static str> {
    match t.class.as_str() {
        "SlotDrillTool" => Ok("end mill"),
        "BallnoseTool" => Ok("ball nose"),
        "VBitTool" => Ok("v-bit"),
        // a cone with no flat on its tip is a V-bit under another name
        "FlatConicalTool" if t.flat_radius.unwrap_or(0.0).abs() < 1e-6 => Ok("v-bit"),
        "FlatConicalTool" => Err("a flat-tipped engraving bit: no such tool type here"),
        "RadiusedConicalTool" if t.angle.is_some() && t.tip_radius.is_some() => Ok(TAPERED),
        "RadiusedConicalTool" => Err("a tapered ball nose without its sizes"),
        // a bowl bit, or an end mill with rounded corners: the same shape
        "RadiusedSlotDrillTool" | "RaisedPanelCoveTool" if t.tip_radius.is_some_and(|r| r > 1e-6) => {
            let r = t.tip_radius.unwrap_or(0.0);
            // (rounded all the way in, a "core box" bit: a ball nose)
            if r < t.diameter / 2.0 - 1e-6 { Ok(BOWL) } else if r < t.diameter / 2.0 + 1e-6 { Ok("ball nose") } else { Err("a bowl bit whose corners are rounder than it is wide") }
        }
        "RadiusedSlotDrillTool" => Err("a radiused end mill without its radius"),
        "RoundoverTool" => match t.tip_radius {
            Some(r) if r > 1e-6 && r <= t.diameter / 2.0 + 1e-6 => Ok(ROUNDOVER),
            _ => Err("a roundover bit without sizes that fit together"),
        },
        _ => Err("a shaped cutter: no such tool type here"),
    }
}

/// One of a CarveCo tool database's tools, as the list to pick from shows it.
#[derive(Debug, PartialEq)]
pub struct CarvecoListed {
    /// Where the tool is in the file, counted from 0: what `pick` names it by.
    pub index: usize,
    pub name: String,
    /// Its size and type, "6.35 mm end mill"; empty for a type that cannot come in.
    pub what: String,
    /// The groups it is in, outermost first: often the maker and the material.
    pub group: String,
    /// Empty when the tool can come in, else why not.
    pub note: String,
}

/// The tools of a CarveCo tool database to pick from, in the file's order. `only` narrows
/// them as in [`library_with_carveco`]: no words list them all.
pub fn carveco_list(library: &Value, db: &crate::tdb::Database, only: &str) -> Vec<CarvecoListed> {
    let words: Vec<String> = only.split_whitespace().map(str::to_lowercase).collect();
    let mut list = Vec::new();
    for (index, t) in db.tools.iter().enumerate() {
        let hay = format!("{} {}", t.name, t.groups.join(" ")).to_lowercase();
        if !words.iter().all(|w| hay.contains(w.as_str())) {
            continue;
        }
        let size = t.length_mm().map(|mm| (t.diameter * mm * 1000.0).round() / 1000.0);
        let (what, note) = match (carveco_kind(t), size) {
            (Err(why), _) => (String::new(), why.to_string()),
            (Ok(_), None) => (String::new(), "in units this import does not read yet".to_string()),
            (Ok(kind), Some(d)) => {
                let what = match kind {
                    "v-bit" => format!("{d} mm, {}\u{b0} V-bit", t.angle.unwrap_or(60.0)),
                    TAPERED => format!("{d} mm, R{} {TAPERED}", (t.tip_radius.unwrap_or(0.0) * t.length_mm().unwrap_or(1.0) * 1000.0).round() / 1000.0),
                    BOWL | ROUNDOVER => format!("{d} mm, R{} {kind}", (t.tip_radius.unwrap_or(0.0) * t.length_mm().unwrap_or(1.0) * 1000.0).round() / 1000.0),
                    kind => format!("{d} mm {kind}"),
                };
                let have = library.as_array().into_iter().flatten().any(|l| l["name"].as_str() == Some(t.name.as_str()));
                (what, if have { "already in the library by name".to_string() } else { String::new() })
            }
        };
        list.push(CarvecoListed { index, name: t.name.clone(), what, group: t.groups.join(" / "), note });
    }
    list
}

/// [`library_with_carveco`] for the tools picked from the list: with `pick`, only the tools
/// at those places in the file (counted from 0, as [`carveco_list`] gives them) come in.
pub fn library_with_carveco_picked(library: &Value, db: &crate::tdb::Database, only: &str, pick: Option<&[usize]>, taken: &[i64]) -> Result<CarvecoImport, String> {
    let mut tools: Vec<Value> = library.as_array().cloned().unwrap_or_default();
    let (mut added, mut left_out, mut matched) = (Vec::new(), Vec::new(), 0);
    let words: Vec<String> = only.split_whitespace().map(str::to_lowercase).collect();
    let is_free = |tools: &[Value], n: i64| !taken.contains(&n) && !tools.iter().any(|l| l["number"].as_i64() == Some(n));
    let free = (1..=99).filter(|n| is_free(&tools, *n)).count();
    for (index, t) in db.tools.iter().enumerate() {
        let hay = format!("{} {}", t.name, t.groups.join(" ")).to_lowercase();
        if !words.iter().all(|w| hay.contains(w.as_str())) || pick.is_some_and(|p| !p.contains(&index)) {
            continue;
        }
        matched += 1;
        let mut skip = |why: &str| left_out.push((why.to_string(), t.name.clone()));
        let kind = match carveco_kind(t) {
            Ok(kind) => kind,
            Err(why) => {
                skip(why);
                continue;
            }
        };
        let (Some(mm), Some(mm_min)) = (t.length_mm(), t.rate_mm_min()) else {
            skip("in units this import does not read yet");
            continue;
        };
        if tools.iter().any(|l| l["name"].as_str() == Some(t.name.as_str())) {
            skip("already in the library by name");
            continue;
        }
        let Some(number) = (1..=99).find(|n| is_free(&tools, *n)) else {
            // counted below, where the whole import is refused
            added.push(100);
            continue;
        };
        let length = |v: f64| (v * mm * 1000.0).round() / 1000.0;
        // what a stepover is a share of: a tapered tool's ball
        let across = t.tip_radius.filter(|_| kind == TAPERED).map_or(t.diameter, |r| 2.0 * r);
        let mut params = json!({
            "name": t.name,
            "kind": kind,
            "number": number,
            "diameter": length(t.diameter),
            "stepdown": length(t.stepdown),
            // theirs is a distance; ours a share of the diameter, between 0.05 and 0.5
            "stepover": if across > 0.0 { ((t.stepover / across * 100.0).round() / 100.0).clamp(0.05, 0.5) } else { 0.4 },
            "rpm": t.rpm.round(),
            "feed": (t.feed * mm_min).round(),
            "plunge": (t.plunge * mm_min).round(),
        });
        if kind == TAPERED {
            params["tip_radius"] = json!(length(t.tip_radius.unwrap_or(0.0)));
            params["taper"] = json!(t.angle.unwrap_or(0.0));
        } else if kind == ROUNDOVER {
            params["round_radius"] = json!(length(t.tip_radius.unwrap_or(0.0)));
        } else if kind == BOWL {
            params["corner_radius"] = json!(length(t.tip_radius.unwrap_or(0.0)));
        } else {
            params["angle"] = json!(t.angle.unwrap_or(60.0));
        }
        match tool_from(&params, None) {
            Ok(tool) => {
                tools.push(tool);
                added.push(number);
            }
            Err(e) => skip(&e),
        }
    }
    if added.len() > free {
        let mut groups: Vec<&str> = Vec::new();
        for g in db.tools.iter().flat_map(|t| t.groups.iter()) {
            if !groups.contains(&g.as_str()) && groups.len() < 12 {
                groups.push(g);
            }
        }
        return Err(format!(
            "{} tools would come in and there is room for {free}: choose them from the list, or pick fewer with words from the tools' names or groups ({})",
            added.len(),
            groups.join(", ")
        ));
    }
    if let Some(why) = &db.stopped {
        left_out.push((format!("not read: {why}"), "the rest of the file".into()));
    }
    tools.sort_by_key(|t| t["number"].as_i64().unwrap_or(0));
    Ok(CarvecoImport { library: Value::Array(tools), added, matched, left_out })
}

/// The left-out tools as one line: each reason once, with its tools' names when they are
/// few and their count when they are many.
pub fn left_out_text(left_out: &[(String, String)]) -> String {
    let mut reasons: Vec<&str> = Vec::new();
    for (why, _) in left_out {
        if !reasons.contains(&why.as_str()) {
            reasons.push(why);
        }
    }
    let part = |why: &&str| {
        let names: Vec<&str> = left_out.iter().filter(|(w, _)| w == why).map(|(_, n)| n.as_str()).collect();
        if names.len() <= 3 {
            format!("{} ({why})", names.join(", "))
        } else {
            format!("{} tools ({why})", names.len())
        }
    };
    reasons.iter().map(part).collect::<Vec<_>>().join("; ")
}

/// Adds the library's tools whose numbers the job does not have yet; the job's
/// own tools are left as they are. Returns how many were added.
pub fn add_from_library(job: &mut Value, library: &Value) -> usize {
    let mut added = 0;
    for t in library.as_array().into_iter().flatten() {
        let has = job["tools"].as_array().map_or(false, |ts| ts.iter().any(|j| j["number"].as_i64() == t["number"].as_i64()));
        if !has && apply(job, "tool", t, None).is_ok() {
            added += 1;
        }
    }
    added
}

/// What the Stock form says about the machine and how it is used, not about the piece of wood:
/// a new design starts with these as they were last applied.
pub const MACHINE_KEYS: [&str; 12] = ["machine", "travel_x", "travel_y", "travel_z", "origin", "z_zero", "safe_z", "overcut", "split_tools", "atc", "arcs", "show_stock"];

/// The machine's settings out of a job, to keep for the next design.
pub fn machine_of(job: &Value) -> Value {
    Value::Object(MACHINE_KEYS.iter().map(|k| (k.to_string(), job["stock"][*k].clone())).collect())
}

/// A new job that starts with the library's tools, or the usual one when there are none, and
/// the machine's settings as last kept. Kept settings that are no longer valid are left out.
pub fn new_job(library: &Value, machine: &Value) -> Value {
    let mut job = default_job();
    let kept: Map<String, Value> = MACHINE_KEYS.iter().filter(|k| !machine[**k].is_null()).map(|k| (k.to_string(), machine[*k].clone())).collect();
    let mut with = job.clone();
    if apply(&mut with, "setup", &Value::Object(kept), None).is_ok() {
        job = with;
        // the design shows its stock once a Stock form, here or in the last design, has said so
        if machine["show_stock"].is_null() {
            job["stock"].as_object_mut().map(|s| s.remove("show_stock"));
        }
    }
    let usual = job["tools"].take();
    job["tools"] = json!([]);
    if add_from_library(&mut job, library) == 0 {
        job["tools"] = usual;
    }
    job
}

/// Can `params.job` become the job of a design that now holds `now`? It must look like a stored
/// job, and a design that already has operations keeps them unless `params.replace` is true.
pub fn importable(now: &Value, params: &Value) -> Result<(), String> {
    let job = &params["job"];
    if !job["stock"].is_object() || !job["tools"].is_array() || !job["ops"].is_array() {
        return Err("give the stored job as storage.get returns it in `document`: an object with stock, tools and ops".into());
    }
    let have = now["ops"].as_array().map_or(0, Vec::len);
    if have > 0 && params["replace"] != true {
        return Err(format!("this design already has a job with {have} operations; set replace to true to lose it"));
    }
    Ok(())
}

/// A stored job with anything missing filled in; `null` or `{}` is a new job.
pub fn normalise(doc: &Value) -> Value {
    let mut job = default_job();
    if let Some(stock) = doc.get("stock").and_then(Value::as_object) {
        for (k, v) in stock {
            job["stock"][k] = v.clone();
        }
    }
    if let Some(tools) = doc.get("tools").and_then(Value::as_array) {
        job["tools"] = Value::Array(tools.clone());
    }
    if let Some(ops) = doc.get("ops").and_then(Value::as_array) {
        job["ops"] = Value::Array(ops.clone());
    }
    if let Some(parts) = doc.get("parts").and_then(Value::as_array) {
        job["parts"] = Value::Array(parts.clone());
    }
    if let Some(last) = doc.get("last_id").filter(|v| v.is_object()) {
        job["last_id"] = last.clone();
    }
    // the steps of the design that show the stock and X0 Y0, by what they show
    if let Some(drawn) = doc.get("drawn").filter(|v| v.is_object()) {
        job["drawn"] = drawn.clone();
    }
    job
}

fn num(params: &Value, key: &str, default: f64, min: f64, max: f64) -> Result<f64, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => match v.as_f64() {
            Some(n) if n >= min && n <= max => Ok(n),
            _ => Err(format!("{key} must be a number from {min} to {max}")),
        },
    }
}

fn text<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// A new id, one past the highest ever used, so a removed item's id is not
/// reused (a form still open for the old item must not land on a new one).
fn next_id(job: &mut Value, items: &[Value], prefix: &str) -> String {
    let in_use = items
        .iter()
        .filter_map(|i| i["id"].as_str()?.strip_prefix(prefix)?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let n = in_use.max(job["last_id"][prefix].as_u64().unwrap_or(0)) + 1;
    if !job["last_id"].is_object() {
        job["last_id"] = json!({});
    }
    job["last_id"][prefix] = json!(n);
    format!("{prefix}{n}")
}

fn position(items: &[Value], id: &str) -> Option<usize> {
    items.iter().position(|i| i["id"].as_str() == Some(id))
}

/// The row a panel button acts on: the table row picked last.
fn row<'a>(params: &'a Value, prefix: &str, what: &str) -> Result<&'a str, String> {
    match params.get("row").and_then(Value::as_str) {
        Some(r) if r.starts_with(prefix) && !r.contains(',') => Ok(r),
        _ => Err(format!("select {what} in its table first")),
    }
}

/// Feed and plunge feed (mm/min) for an end mill of this diameter: 2500 and 1500
/// from 6 mm up, less in proportion below, to the nearest 50.
fn default_feeds(diameter: f64) -> (f64, f64) {
    let feed = ((2500.0 * (diameter / 6.0).min(1.0)) / 50.0).round().max(6.0) * 50.0;
    (feed, ((feed * 0.6) / 50.0).round() * 50.0)
}

/// The base depth per pass: about 0.4 of the diameter and at most 2.5 mm
/// (Onefinity's own files take 2.54 mm with a 1/4 in end mill).
fn default_stepdown(diameter: f64) -> f64 {
    ((diameter * 4.2).round() / 10.0).clamp(0.1, 2.5)
}

/// Starting feed, plunge feed (mm/min), depth per pass (mm) and spindle speed
/// (rpm) for a tool in a material. These are rules of thumb, not a cutter
/// maker's chart: the plugin's own defaults (from Onefinity's example files,
/// taken as softwood) scaled per material as (feed, plunge, depth per pass),
/// with a slower spindle in acrylic so the chips do not melt.
pub fn material_preset(material: &str, kind: &str, diameter: f64) -> Option<(f64, f64, f64, i64)> {
    let (kf, kp, kd, rpm) = match material {
        "softwood" => (1.0, 1.0, 1.0, 18000),
        "hardwood" => (0.7, 0.5, 0.7, 18000),
        "plywood" => (0.9, 0.7, 0.9, 18000),
        "MDF" => (1.0, 0.8, 1.0, 18000),
        "acrylic" => (0.6, 0.3, 0.5, 12000),
        _ => return None,
    };
    let (feed, plunge) = if kind == "v-bit" { (2100.0, 1000.0) } else { default_feeds(diameter) };
    let to50 = |v: f64| (v / 50.0).round().max(1.0) * 50.0;
    Some((to50(feed * kf), to50(plunge * kp), ((default_stepdown(diameter) * kd * 10.0).round() / 10.0).max(0.1), rpm))
}

fn tool_from(params: &Value, old: Option<&Value>) -> Result<Value, String> {
    let d = |key: &str, default: f64| old.and_then(|o| o[key].as_f64()).unwrap_or(default);
    let diameter = num(params, "diameter", d("diameter", 6.0), 0.1, 100.0)?;
    let kind = text(params, "kind").or_else(|| old.and_then(|o| o["kind"].as_str())).unwrap_or("end mill").to_string();
    if !TOOL_KINDS.contains(&kind.as_str()) {
        return Err("a tool is an end mill, a v-bit, a ball nose, a tapered ball nose, a bowl bit or a roundover bit".into());
    }
    let taper = if kind == TAPERED {
        let t = Taper { tip: num(params, "tip_radius", d("tip_radius", 0.5), 0.05, 50.0)?, side: num(params, "taper", d("taper", 5.0), 0.5, 45.0)? };
        if t.join().0 >= diameter / 2.0 {
            return Err(format!("a tapered ball nose is wider above its tip: a {} mm tip radius needs a diameter over {} mm (the diameter is the widest, usually the shank's)", t.tip, 2.0 * t.tip));
        }
        Some(t)
    } else {
        None
    };
    let corner = if kind == BOWL {
        let c = num(params, "corner_radius", d("corner_radius", diameter / 4.0), 0.05, 50.0)?;
        if c >= diameter / 2.0 {
            return Err(format!("a bowl bit is flat in the middle: a {} mm corner radius needs a diameter over {} mm. One that is round all the way (a core box bit) is a ball nose", plain(c), plain(2.0 * c)));
        }
        c
    } else {
        0.0
    };
    let round = if kind == ROUNDOVER {
        let r = num(params, "round_radius", d("round_radius", diameter / 2.0), 0.1, 50.0)?;
        if r > diameter / 2.0 + 1e-6 {
            return Err(format!("a roundover bit is at least twice as wide as the radius it leaves: R{r} needs a diameter of {} mm or more (the widest part that cuts)", plain(2.0 * r)));
        }
        r
    } else {
        0.0
    };
    // the width of what cuts sets the starting numbers: for a tapered tool its ball
    let across = taper.map_or(diameter, |t| 2.0 * t.tip);
    // about 0.4 of the diameter and at most 2.5 mm: Onefinity's own files take 2.54 mm with a 1/4 in end mill
    let stepdown = num(params, "stepdown", d("stepdown", default_stepdown(across)), 0.01, 100.0)?;
    let unit = match kind.as_str() {
        "v-bit" => "V-bit",
        "ball nose" => "ball nose",
        BOWL => BOWL,
        ROUNDOVER => ROUNDOVER,
        _ => "end mill",
    };
    // Feeds when none is given, from Onefinity's own Redline files (Filefinity, 2026): a 1/4 in end
    // mill at 2540 mm/min, plunging at 1524; a 60 degree V-bit at 2159, plunging at 1016. A thinner
    // end mill gets less, in proportion.
    let (feed, plunge) = if kind == "v-bit" { (2100.0, 1000.0) } else { default_feeds(across) };
    let old_material = old.and_then(|o| o["material"].as_str()).unwrap_or(MATERIALS[0]);
    let material = text(params, "material").unwrap_or(old_material).to_string();
    if !MATERIALS.contains(&material.as_str()) {
        return Err(format!("material must be one of {}", MATERIALS.join(", ")));
    }
    let mut tool = json!({
        "kind": kind,
        "angle": num(params, "angle", d("angle", 60.0), 10.0, 170.0)?,
        // 0: the lowest number that is free (a tool being changed keeps its own)
        "number": num(params, "number", d("number", 0.0), 0.0, 99.0)? as i64,
        "name": text(params, "name").map(String::from)
            .or_else(|| old.and_then(|o| o["name"].as_str()).map(String::from))
            .unwrap_or_else(|| match taper {
                Some(t) => format!("R{} {TAPERED}", t.tip),
                None => format!("{diameter} mm {unit}"),
            }),
        "diameter": diameter,
        "rpm": num(params, "rpm", d("rpm", 18000.0), 0.0, 100000.0)? as i64,
        "feed": num(params, "feed", d("feed", feed), 1.0, 50000.0)?,
        "plunge": num(params, "plunge", d("plunge", plunge), 1.0, 50000.0)?,
        "stepdown": stepdown,
        "stepover": num(params, "stepover", d("stepover", 0.4), 0.05, 0.5)?,
    });
    if let Some(t) = taper {
        tool["tip_radius"] = json!(t.tip);
        tool["taper"] = json!(t.side);
    }
    if corner > 0.0 {
        tool["corner_radius"] = json!(corner);
    }
    if round > 0.0 {
        tool["round_radius"] = json!(round);
    }
    // A material fills in its starting numbers when it is chosen, and again when the tool's
    // size or type changes under it; otherwise the numbers are the user's to adjust.
    if material != MATERIALS[0] {
        tool["material"] = json!(material);
        let same = old.map_or(false, |o| old_material == material && o["diameter"].as_f64() == Some(diameter) && o["kind"].as_str().unwrap_or("end mill") == kind && taper_of(o) == taper);
        if !same {
            let (feed, plunge, stepdown, rpm) = material_preset(&material, &kind, across).unwrap_or((feed, plunge, stepdown, 18000));
            tool["feed"] = json!(feed);
            tool["plunge"] = json!(plunge);
            tool["stepdown"] = json!(stepdown);
            tool["rpm"] = json!(rpm);
            tool["preset_applied"] = json!(true);
        }
    }
    Ok(tool)
}

fn op_from(kind: &str, params: &Value, old: Option<&Value>, job: &Value, first_sketch: Option<&str>) -> Result<Value, String> {
    let thickness = job["stock"]["thickness"].as_f64().unwrap_or(18.0);
    let d = |key: &str, default: f64| old.and_then(|o| o[key].as_f64()).unwrap_or(default);
    let s = |key: &str, default: &str| -> String {
        text(params, key).map(String::from).or_else(|| old.and_then(|o| o[key].as_str()).map(String::from)).unwrap_or_else(|| default.into())
    };
    let b = |key: &str, default: bool| params.get(key).and_then(Value::as_bool).or_else(|| old.and_then(|o| o[key].as_bool())).unwrap_or(default);

    let allowed: &[&str] = match kind {
        "profile" => &SHAPES,
        "pocket" => &["inner shapes", "round holes"],
        "drill" => &["round holes"],
        "vcarve" | "inlay" => &["inner shapes", "round holes", "outlines"],
        "facing" => &["stock"],
        "relief" => &["model"],
        "chamfer" => &SHAPES,
        "engrave" => &ENGRAVE_SHAPES,
        _ => return Err(format!("no operation type `{kind}`")),
    };
    // shapes clicked in the model win over a kind of shape; either one given replaces the other
    let picks = params["picked"].as_array().filter(|a| !NO_SKETCH.contains(&kind) && !a.is_empty());
    let shapes = if picks.is_some() { PICKED.to_string() } else { s("shapes", allowed[0]) };
    if !allowed.contains(&shapes.as_str()) && (shapes != PICKED || NO_SKETCH.contains(&kind)) {
        return Err(format!("a {kind} cuts {}, not {shapes}", allowed.join(" or ")));
    }
    let sketch = if NO_SKETCH.contains(&kind) {
        String::new() // the stock itself, not a drawing
    } else {
        text(params, "sketch")
            .map(String::from)
            .or_else(|| old.and_then(|o| o["sketch"].as_str()).map(String::from))
            .or_else(|| first_sketch.map(String::from))
            .ok_or("the design has no sketch to cut; name one in Sketch")?
    };
    let tool = num(params, "tool", d("tool", 1.0), 1.0, 99.0)? as i64;
    let found = job["tools"].as_array().and_then(|t| t.iter().find(|t| t["number"].as_i64() == Some(tool)));
    let found = found.ok_or_else(|| format!("there is no tool {tool}; add it first with Add or edit tool"))?;
    if let Some(why) = misfit(&json!({"type": kind, "tool": tool}), job) {
        return Err(why);
    }
    let is_v = found["kind"].as_str() == Some("v-bit");
    if kind == "vcarve" && !is_v {
        return Err(format!("tool {tool} is an end mill; V-carving needs a V-bit (Add tool, type v-bit)"));
    }
    let round = round_of(found);
    if kind == "chamfer" && !is_v && round == 0.0 {
        return Err(format!("tool {tool} is an end mill; a chamfer needs a V-bit (Add tool, type v-bit), or a roundover bit for a round edge"));
    }
    if kind == "inlay" && !is_v {
        return Err(format!("tool {tool} is an end mill; an inlay is carved with a V-bit (Add tool, type v-bit)"));
    }
    if kind == "relief" && is_v {
        return Err(format!("tool {tool} is a V-bit; a relief is carved with a ball nose, or an end mill"));
    }
    // an engraving takes any: a V-bit for a fine line, the others for a groove
    if !["vcarve", "chamfer", "engrave", "inlay"].contains(&kind) && is_v {
        return Err(format!("tool {tool} is a V-bit; a {kind} needs an end mill"));
    }
    let through = !["vcarve", "facing", "chamfer", "engrave", "inlay", "relief"].contains(&kind) && b("through", kind != "pocket");
    let clear_tool = if kind == "vcarve" || kind == "inlay" { num(params, "clear_tool", d("clear_tool", 0.0), 0.0, 99.0)? as i64 } else { 0 };
    if clear_tool > 0 {
        let c = job["tools"].as_array().and_then(|t| t.iter().find(|t| t["number"].as_i64() == Some(clear_tool)));
        let c = c.ok_or_else(|| format!("there is no tool {clear_tool} to clear with; add it first with Add tool"))?;
        if c["kind"].as_str() == Some("v-bit") {
            return Err(format!("tool {clear_tool} is a V-bit; flat clearing needs an end mill"));
        }
    }
    // a chamfer's depth follows from its width and the bit's angle
    let (width, tip_offset) = if kind == "chamfer" {
        (num(params, "width", d("width", 1.0), 0.05, 50.0)?, num(params, "tip_offset", d("tip_offset", 0.5), 0.0, 10.0)?)
    } else {
        (0.0, 0.0)
    };
    let depth = match kind {
        "chamfer" if round > 0.0 => round,
        "chamfer" => {
            let dia = found["diameter"].as_f64().unwrap_or(6.0);
            if width + tip_offset > dia / 2.0 + 1e-9 {
                return Err(format!(
                    "a {width} mm chamfer with the tip {tip_offset} mm off the edge needs a bit at least {} mm wide; tool {tool} is {dia} mm",
                    plain(2.0 * (width + tip_offset))
                ));
            }
            chamfer_depth(width, tip_offset, found["angle"].as_f64().unwrap_or(60.0))
        }
        "facing" => num(params, "depth", d("depth", 1.0), 0.01, 1000.0)?,
        // 0: down to the model's lowest surface
        "relief" => num(params, "depth", d("depth", 0.0), 0.0, 1000.0)?,
        "engrave" => num(params, "depth", d("depth", 0.5), 0.01, 1000.0)?,
        "inlay" => num(params, "depth", d("depth", 5.0), 0.01, 1000.0)?,
        _ => num(params, "depth", d("depth", first_depth(job)), 0.01, 1000.0)?,
    };
    if kind == "chamfer" && round > 0.0 && depth > thickness {
        return Err(format!("rounding over goes {} mm deep, the bit's radius, more than the {thickness} mm stock", plain(depth)));
    }
    if kind == "chamfer" && depth > thickness {
        return Err(format!("this chamfer goes {} mm deep, more than the {thickness} mm stock; make it narrower or bring the tip nearer the edge", plain(depth)));
    }
    if !through && depth > thickness {
        return Err(format!("depth {depth} mm is more than the {thickness} mm stock; tick Cut through instead"));
    }
    let mut op = json!({
        "type": kind,
        "name": s("name", &format!("{} {shapes}", if round > 0.0 { "round over" } else { kind })),
        "sketch": sketch,
        "shapes": shapes,
        "diameter": num(params, "diameter", d("diameter", 0.0), 0.0, 10000.0)?,
        "tool": tool,
        "through": through,
        "depth": depth,
    });
    if shapes == PICKED {
        let picks = picks.or_else(|| old.and_then(|o| o["picked"].as_array())).ok_or("click the shapes to cut in the model, or choose a kind of shape")?;
        if kind != "engrave" && picks.iter().any(|p| p["line"].is_string()) {
            return Err(format!("a {kind} cuts closed shapes; only an engraving runs along a single line"));
        }
        op["picked"] = json!(picks);
    }
    let face = s("face", FACES[0]);
    if !FACES.contains(&face.as_str()) {
        return Err(format!("cut from must be {} or {}", FACES[0], FACES[1]));
    }
    if face == FACES[1] && kind == "inlay" {
        return Err("an inlay is cut from the top of its board".into());
    }
    op["face"] = json!(face);
    if kind == "chamfer" {
        let side = s("side", "auto");
        if !["auto", "outside", "inside"].contains(&side.as_str()) {
            return Err("side must be auto, outside or inside".into());
        }
        op["side"] = json!(side);
        op["width"] = json!(width);
        op["tip_offset"] = json!(tip_offset);
    }
    if kind == "relief" {
        // the model's upper surface, roughed in levels and finished in one pass
        op["name"] = json!(s("name", "relief"));
        op["body"] = json!(s("body", ""));
        op["stepover"] = json!(num(params, "stepover", d("stepover", 0.1), 0.02, 0.5)?);
        let along = s("direction", FACING_WAYS[0]);
        if !FACING_WAYS.contains(&along.as_str()) {
            return Err(format!("direction must be {} or {}", FACING_WAYS[0], FACING_WAYS[1]));
        }
        op["direction"] = json!(along);
        op["allowance"] = json!(num(params, "allowance", d("allowance", 0.5), 0.0, 5.0)?);
        let rough_tool = num(params, "rough_tool", d("rough_tool", 0.0), 0.0, 99.0)? as i64;
        if rough_tool > 0 {
            let c = job["tools"].as_array().and_then(|t| t.iter().find(|t| t["number"].as_i64() == Some(rough_tool)));
            let c = c.ok_or_else(|| format!("there is no tool {rough_tool} to rough with; add it first with Add tool"))?;
            if c["kind"].as_str() == Some("v-bit") {
                return Err(format!("tool {rough_tool} is a V-bit; roughing needs an end mill or a ball nose"));
            }
        }
        op["rough_tool"] = json!(rough_tool);
        op["big_mesh"] = json!(b("big_mesh", false));
        // a sketch whose closed shapes the carving keeps to; empty: the whole model
        let boundary = text(params, "boundary").map(String::from).unwrap_or_else(|| old.and_then(|o| o["boundary"].as_str()).unwrap_or("").to_string());
        let boundary = if BOUNDARY_NONE.contains(&boundary.trim().to_lowercase().as_str()) { String::new() } else { boundary.trim().to_string() };
        let edge = s("boundary_edge", BOUNDARY_EDGES[0]);
        if !BOUNDARY_EDGES.contains(&edge.as_str()) {
            return Err(format!("the tool's edge must be {} or {}", BOUNDARY_EDGES[0], BOUNDARY_EDGES[1]));
        }
        op["boundary"] = json!(boundary);
        op["boundary_edge"] = json!(edge);
    }
    if kind == "facing" {
        op["name"] = json!(s("name", "face the stock"));
        op["stepover"] = json!(num(params, "stepover", d("stepover", 0.5), 0.1, 0.9)?);
        let along = s("direction", FACING_WAYS[0]);
        if !FACING_WAYS.contains(&along.as_str()) {
            return Err(format!("direction must be {} or {}", FACING_WAYS[0], FACING_WAYS[1]));
        }
        op["direction"] = json!(along);
        op["outline"] = json!(b("outline", true));
    }
    if kind == "inlay" {
        // The pocket is V-carved `depth` deep. The plug is carved round the same shapes so
        // that it goes `plug_start` into the pocket (the rest of the pocket's depth is the
        // glue gap under it) and stands `plug_flat` clear of the board's face, to be sawn off.
        let part = s("part", INLAY_PARTS[0]);
        if !INLAY_PARTS.contains(&part.as_str()) {
            return Err("part must be pocket or plug".into());
        }
        let start = num(params, "plug_start", d("plug_start", depth / 2.0), 0.01, 1000.0)?;
        let flat = num(params, "plug_flat", d("plug_flat", 2.5), 0.1, 1000.0)?;
        if start >= depth {
            return Err(format!(
                "the plug goes {} mm into a pocket {} mm deep: it must go in less than the pocket's depth, to leave a gap for glue under it",
                plain(start), plain(depth)
            ));
        }
        if start + flat > thickness {
            return Err(format!("the plug is cut {} mm deep ({} + {}), more than the {thickness} mm stock", plain(start + flat), plain(start), plain(flat)));
        }
        let angle = found["angle"].as_f64().unwrap_or(60.0);
        let dia = found["diameter"].as_f64().unwrap_or(12.7);
        let reach = if part == "plug" { start + flat } else { depth };
        let need = 2.0 * reach * (angle.to_radians() / 2.0).tan();
        if need > dia + 1e-9 {
            return Err(format!(
                "a {angle} degree bit cutting {} mm deep is {:.1} mm wide at the top; tool {tool} is {dia} mm. Use a wider or sharper bit, or less depth",
                plain(reach), need
            ));
        }
        op["name"] = json!(s("name", &format!("inlay {part}")));
        op["part"] = json!(part);
        op["plug_start"] = json!(start);
        op["plug_flat"] = json!(flat);
        op["margin"] = json!(num(params, "margin", d("margin", 10.0), 1.0, 1000.0)?);
        op["clear_tool"] = json!(clear_tool);
    }
    if kind == "vcarve" {
        op["clear_tool"] = json!(clear_tool);
        // carving into the floor of a pocket cut earlier: every cut is this much lower
        let start = num(params, "start", d("start", 0.0), 0.0, 1000.0)?;
        if start + depth > thickness {
            return Err(format!("starting {start} mm down and carving {depth} mm deep is more than the {thickness} mm stock"));
        }
        op["start"] = json!(start);
    }
    if kind == "profile" || kind == "pocket" {
        let corners = s("corners", CORNERS[0]);
        if !CORNERS.contains(&corners.as_str()) {
            return Err(format!("corners must be one of {}", CORNERS.join(", ")));
        }
        op["corners"] = json!(corners);
    }
    if kind == "pocket" || kind == "vcarve" || kind == "inlay" {
        // a thinner end mill that cuts only what the pocket's tool, or a carving's flat clearing
        // tool, cannot reach: corners and narrow places
        let rest_tool = num(params, "rest_tool", d("rest_tool", 0.0), 0.0, 99.0)? as i64;
        let carving = kind != "pocket";
        if rest_tool > 0 && carving && clear_tool == 0 {
            return Err(format!("a rest tool finishes what the flat clearing tool leaves; name a flat clearing tool as well as tool {rest_tool}"));
        }
        let (tool, found) = if carving && rest_tool > 0 {
            (clear_tool, job["tools"].as_array().and_then(|t| t.iter().find(|t| t["number"].as_i64() == Some(clear_tool))).unwrap_or(found))
        } else {
            (tool, found)
        };
        if rest_tool > 0 {
            let c = job["tools"].as_array().and_then(|t| t.iter().find(|t| t["number"].as_i64() == Some(rest_tool)));
            let c = c.ok_or_else(|| format!("there is no tool {rest_tool} for the rest cuts; add it first with Add tool"))?;
            if c["kind"].as_str() == Some("v-bit") {
                return Err(format!("tool {rest_tool} is a V-bit; rest cuts need an end mill"));
            }
            let (big, thin) = (found["diameter"].as_f64().unwrap_or(6.0), c["diameter"].as_f64().unwrap_or(6.0));
            if thin > big - 0.1 {
                return Err(format!(
                    "the rest tool must be thinner than the {}: tool {rest_tool} is {thin} mm, tool {tool} is {big} mm",
                    if carving { "flat clearing tool" } else { "pocket's tool" }
                ));
            }
        }
        op["rest_tool"] = json!(rest_tool);
    }
    if kind == "profile" {
        let side = s("side", "auto");
        if !["auto", "outside", "inside"].contains(&side.as_str()) {
            return Err("side must be auto, outside or inside".into());
        }
        let tab_height = num(params, "tab_height", d("tab_height", 3.0), 0.1, 1000.0)?;
        if tab_height >= thickness {
            return Err("tab_height must be less than the stock thickness".into());
        }
        op["side"] = json!(side);
        op["tabs"] = json!(num(params, "tabs", d("tabs", first_tabs(&shapes) as f64), 0.0, 1000.0)? as i64);
        op["tab_width"] = json!(num(params, "tab_width", d("tab_width", 8.0), 0.5, 1000.0)?);
        op["tab_height"] = json!(tab_height);
    }
    match misfit(&op, job) {
        Some(why) => Err(why),
        None => Ok(op),
    }
}

/// A form's field for a tool chosen by name, and the operation's field that keeps its number.
struct ToolField {
    key: &'static str,
    number: &'static str,
    /// The types of tool that suit, the one to suggest first.
    kinds: &'static [&'static str],
    /// What the list calls doing without; None when the operation needs one.
    none: Option<&'static str>,
}

const MILL: &[&str] = &["end mill"];
const V_BIT: &[&str] = &["v-bit"];
const REST: ToolField = ToolField { key: "rest_bit", number: "rest_tool", kinds: MILL, none: Some("None") };

const fn main_tool(kinds: &'static [&'static str]) -> ToolField {
    ToolField { key: "bit", number: "tool", kinds, none: None }
}

/// The tools each form asks for. A script may give the numbers instead.
fn tool_fields(kind: &str) -> Vec<ToolField> {
    match kind {
        "profile" | "drill" | "facing" | "parts" => vec![main_tool(MILL)],
        "pocket" => vec![main_tool(&["end mill", BOWL]), ToolField { kinds: &["end mill", BOWL], ..REST }],
        "chamfer" => vec![main_tool(&["v-bit", ROUNDOVER])],
        "engrave" => vec![main_tool(&["v-bit", "end mill", "ball nose", TAPERED, BOWL])],
        "vcarve" => vec![main_tool(V_BIT), ToolField { key: "clear_bit", number: "clear_tool", kinds: MILL, none: None }, REST],
        "inlay" => vec![main_tool(V_BIT), ToolField { key: "clear_bit", number: "clear_tool", kinds: MILL, none: Some("None") }, REST],
        "relief" => vec![
            main_tool(&["ball nose", TAPERED, "end mill"]),
            ToolField { key: "rough_bit", number: "rough_tool", kinds: &["end mill", "ball nose", TAPERED], none: Some("The same tool") },
        ],
        _ => vec![],
    }
}

/// The first of the job's tools of these types, trying each type in turn.
fn first_tool(job: &Value, kinds: &[&str]) -> Option<i64> {
    let tools = job["tools"].as_array()?;
    kinds.iter().find_map(|k| tools.iter().find(|t| t["kind"].as_str().unwrap_or("end mill") == *k)).and_then(|t| t["number"].as_i64())
}

/// A form's own fields as the operation's: tools chosen by name become numbers, a V-carve's
/// `wide` its clearing tool or none, a relief's picked body and listed boundary their names.
/// A number given for a tool, as scripts do, stands; a new operation given none gets the first
/// that suits.
pub fn form_op(kind: &str, params: &Value, job: &Value) -> Result<Value, String> {
    let mut p = params.clone();
    if !p.is_object() {
        return Ok(p);
    }
    let named = |key: &str| text(params, key).and_then(|t| t.trim_start_matches('T').parse::<i64>().ok());
    // a V-carve's clearing tools count only where its wide places get a flat bottom
    let flat = text(params, "wide").map(|w| w == WIDE[1]);
    for t in tool_fields(kind).into_iter().filter(|t| params[t.number].is_null()) {
        let extra = kind == "vcarve" && t.number != "tool";
        let n = match named(t.key) {
            _ if extra && flat.is_none() => None,
            _ if extra && flat == Some(false) => Some(0),
            Some(n) => Some(n),
            None if extra && t.none.is_none() => return Err("a flat bottom needs an end mill to clear it; add one with Add tool".into()),
            None if t.none.is_some() => (extra || params[t.key].is_string()).then_some(0),
            None if params["id"].is_null() => {
                let add = if t.kinds.contains(&"end mill") { "add an end mill first: Add tool" } else { "add a V-bit first: Add tool, type v-bit" };
                Some(first_tool(job, t.kinds).ok_or(add)?)
            }
            None => None,
        };
        if let Some(n) = n {
            p[t.number] = json!(n);
        }
    }
    // a form opened on picked shapes that has none left: every shape of its kind
    let no_picks = params["picks"].as_array().map_or(true, Vec::is_empty);
    if params["type"].is_string() && no_picks && params["shapes"].is_null() && !NO_SKETCH.contains(&kind) {
        p["shapes"] = json!(first_shapes(kind));
    }
    if kind == "relief" {
        if let Some(body) = params["pick_body"][0]["name"].as_str().filter(|_| text(params, "body").is_none()) {
            p["body"] = json!(body);
        }
        if let Some(sketch) = text(params, "within").filter(|_| params["boundary"].is_null()) {
            p["boundary"] = json!(sketch);
        }
    }
    Ok(p)
}

/// The kind of shape an operation's form starts with.
fn first_shapes(kind: &str) -> &'static str {
    match kind {
        "profile" | "chamfer" => SHAPES[0],
        "engrave" => ENGRAVE_SHAPES[0],
        "drill" => "round holes",
        _ => "inner shapes",
    }
}

/// A stored operation as its form's fields, all but the picked shapes, which only the sketch can tell.
pub fn form_fields(op: &Value) -> Value {
    let mut f = op.clone();
    let kind = op["type"].as_str().unwrap_or("");
    let cleared = op["clear_tool"].as_i64().unwrap_or(0) > 0;
    for t in tool_fields(kind) {
        let n = op[t.number].as_i64().unwrap_or(0);
        // without a flat bottom a V-carve's form has no clearing tools to show
        if kind != "vcarve" || t.number == "tool" || cleared {
            f[t.key] = json!(if n > 0 { n.to_string() } else { String::new() });
        }
    }
    if kind == "vcarve" {
        f["wide"] = json!(WIDE[usize::from(cleared)]);
    }
    if kind == "relief" {
        if let Some(body) = text(op, "body") {
            f["pick_body"] = json!([{"type": "body", "name": body}]);
        }
        f["within"] = json!(text(op, "boundary").unwrap_or(BOUNDARY_NONE[0]));
    }
    if op["shapes"].as_str() == Some(PICKED) {
        // what the form falls back to when the picks are cleared
        f["shapes"] = json!(first_shapes(kind));
    }
    if let Some(o) = f.as_object_mut() {
        o.remove("picked");
        for t in tool_fields(kind) {
            o.remove(t.number);
        }
        if kind == "relief" {
            o.remove("body");
            o.remove("boundary");
        }
    }
    f
}

/// The job's tools of these types as a form's list: the number is sent, the name is shown.
pub fn tool_choices(job: &Value, kinds: &[&str]) -> Vec<Value> {
    let tools = job["tools"].as_array().map(Vec::as_slice).unwrap_or_default();
    let of = |t: &&Value| kinds.contains(&t["kind"].as_str().unwrap_or("end mill"));
    tools.iter().filter(of).map(|t| {
        let n = t["number"].as_i64().unwrap_or(0);
        let kind = t["kind"].as_str().unwrap_or("end mill");
        let what = if kind == "v-bit" { format!("{}\u{b0} V-bit", plain(t["angle"].as_f64().unwrap_or(60.0))) } else { kind.to_string() };
        json!({"const": n.to_string(), "title": format!("T{n}: {what}, {} mm", plain(t["diameter"].as_f64().unwrap_or(6.0)))})
    }).collect()
}

/// How deep a new cut goes that is not told: a third of the stock, at most 6 mm.
fn first_depth(job: &Value) -> f64 {
    (job["stock"]["thickness"].as_f64().unwrap_or(18.0) / 3.0).min(6.0)
}

/// How many tabs a new profile gets that is not told: none on a hole, where they seldom fit.
fn first_tabs(shapes: &str) -> i64 {
    if shapes == SHAPES[0] || shapes == PICKED { 4 } else { 0 }
}

/// The operation a script changes. A form opened on a stored operation carries its type; a
/// script gives the id and only what is to change.
fn script_edit<'a>(job: &'a Value, values: &Value) -> Option<&'a Value> {
    let id = values["id"].as_str().filter(|_| values["type"].is_null())?;
    job["ops"].as_array()?.iter().find(|o| o["id"].as_str() == Some(id))
}

/// For a script that changes an operation, the operation's own values as the defaults: the app
/// fills whatever the script leaves out from the form's, which are those of a new operation.
fn stored_defaults(kind: &str, op: &Value, job: &Value, keys: &[String]) -> Value {
    let mut patch = json!({});
    let mut fields = form_fields(op);
    if op["shapes"].as_str() == Some(PICKED) {
        fields["shapes"] = json!(PICKED); // the shapes picked stay
    }
    for t in tool_fields(kind) {
        let mut choices = tool_choices(job, t.kinds);
        if let Some(none) = t.none {
            choices.insert(0, json!({"const": "", "title": none}));
        }
        // a tool that is not in the list is left to the operation, which has it
        if !choices.iter().any(|c| c["const"] == fields[t.key]) {
            fields[t.key] = Value::Null;
        }
        patch[t.key] = json!({"choices": choices});
    }
    for key in keys.iter().filter(|k| *k != "pick_body" && !fields[k.as_str()].is_null()) {
        patch[key]["default"] = fields[key].clone();
    }
    patch
}

/// What an operation's form shows for what is filled in: the job's tools by name, the kind of
/// shape only while nothing is picked, and what the figures come to. `sketches` are the design's,
/// for a relief's boundary; `keys` the form's fields.
pub fn form_hook(kind: &str, job: &Value, values: &Value, sketches: &[String], keys: &[String]) -> Value {
    if let Some(op) = script_edit(job, values) {
        return stored_defaults(kind, op, job, keys);
    }
    let mut patch = json!({});
    // what a new operation starts with, where that depends on the job
    let picked = values["picks"].as_array().is_some_and(|p| !p.is_empty());
    let first = match kind {
        "profile" => vec![("depth", json!(first_depth(job))), ("tabs", json!(first_tabs(if picked { PICKED } else { values["shapes"].as_str().unwrap_or(SHAPES[0]) })))],
        "pocket" | "drill" | "vcarve" => vec![("depth", json!(first_depth(job)))],
        "inlay" => vec![("plug_start", json!(values["depth"].as_f64().unwrap_or(5.0) / 2.0))],
        _ => Vec::new(),
    };
    let mut values = values.clone();
    for (key, v) in if values["id"].is_null() { first } else { Vec::new() } {
        patch[key]["default"] = v.clone();
        if values[key].is_null() {
            values[key] = v;
        }
    }
    let values = &values;
    let mut hint = |key: &str, text: String| patch[key]["hint"] = json!(text);
    let mut main = None;
    let mut lists = Vec::new();
    for t in tool_fields(kind) {
        let mut choices = tool_choices(job, t.kinds);
        let listed = |v: &str| choices.iter().any(|c| c["const"] == v);
        let chosen = text(values, t.key).filter(|v| listed(v)).map(String::from);
        // an operation being changed keeps what it has: a script that names no tool gets none suggested
        // (an inlay's pocket nearly always has a floor to clear; None can still be chosen)
        let floor = kind == "inlay" && t.key == "clear_bit" && values[t.key].is_null();
        let suggested = first_tool(job, t.kinds).filter(|_| (t.none.is_none() || floor) && values["id"].is_null()).map(|n| n.to_string());
        let default = chosen.or(suggested);
        if t.none.is_none() && choices.is_empty() {
            hint(t.key, if t.kinds.contains(&"end mill") { "This design has no end mill yet: add one with Add tool.".into() } else { "This design has no V-bit yet: add one with Add tool, type v-bit.".into() });
        }
        if t.number == "tool" {
            main = values["tool"].as_i64().or_else(|| default.as_ref()?.parse().ok());
        }
        if let Some(none) = t.none {
            choices.insert(0, json!({"const": "", "title": none}));
        }
        lists.push((t, choices, default));
    }
    let tool = main.and_then(|n| job["tools"].as_array()?.iter().find(|t| t["number"].as_i64() == Some(n)));
    let num = |key: &str| values[key].as_f64().filter(|d| *d > 0.0);
    if let Some(t) = tool {
        let size = |key: &str, d: f64| t[key].as_f64().unwrap_or(d);
        let dia = size("diameter", 6.0);
        let is = |k: &str| t["kind"].as_str().unwrap_or("end mill") == k;
        match (kind, num("depth")) {
            ("vcarve", Some(depth)) => hint("depth", format!("This bit carves shapes up to {} mm wide at this depth.", plain(v_width(t, depth)))),
            ("engrave", Some(depth)) if is("v-bit") => hint("depth", format!("The line comes out {} mm wide.", plain(v_width(t, depth)))),
            ("engrave", Some(_)) if is("end mill") => hint("depth", format!("The groove comes out {} mm wide.", plain(dia))),
            ("drill", _) => hint("bit", format!("Every hole comes out {} mm wide, whatever size it is drawn.", plain(dia))),
            ("profile" | "pocket" | "facing", depth) => {
                let through = kind != "facing" && values["through"].as_bool().unwrap_or(false);
                let stock = |key: &str, d: f64| job["stock"][key].as_f64().unwrap_or(d);
                let down = if through { Some(stock("thickness", 18.0) + stock("overcut", 0.3)) } else { depth };
                let step = size("stepdown", 3.0);
                if let (Some(down), true) = (down, step > 0.0) {
                    let n = (down / step - 1e-9).ceil().max(1.0);
                    hint(if through { "through" } else { "depth" }, if n > 1.0 { format!("Cut in {n} passes, at most {} mm each.", plain(step)) } else { "Cut in one pass.".into() });
                }
            }
            ("chamfer", _) if round_of(t) > 0.0 => hint("bit", format!("Rounds the edge over, R{}.", round_of(t))),
            ("chamfer", _) => {
                if let Some(width) = num("width") {
                    let deep = chamfer_depth(width, values["tip_offset"].as_f64().unwrap_or(0.5), size("angle", 60.0));
                    hint("width", format!("The bit's tip goes {} mm deep.", plain((deep * 100.0).round() / 100.0)));
                }
            }
            ("relief", _) => {
                if let Some(by) = num("stepover") {
                    let across = if is(TAPERED) { 2.0 * size("tip_radius", dia / 2.0) } else { dia };
                    hint("stepover", format!("The lines run {} mm apart.", plain((by * across * 100.0).round() / 100.0)));
                }
            }
            _ => {}
        }
    }
    if let ("inlay", Some(depth), Some(start)) = (kind, num("depth"), num("plug_start")) {
        hint("plug_start", if start < depth { format!("Leaves {} mm under the plug for glue.", plain(((depth - start) * 100.0).round() / 100.0)) } else { "Must be less than the pocket's depth.".into() });
    }
    for (t, choices, default) in lists {
        patch[t.number] = json!({"visible": false});
        patch[t.key]["choices"] = json!(choices);
        if let Some(d) = default {
            patch[t.key]["default"] = json!(d);
        }
    }
    if !picked && !["drill", "parts"].contains(&kind) && !NO_SKETCH.contains(&kind) {
        // (that shapes were picked is for scripts to say)
        let kinds: &[&str] = match kind {
            "profile" | "chamfer" => &SHAPES,
            "engrave" => &ENGRAVE_SHAPES,
            "pocket" => &["inner shapes", "round holes"],
            _ => &["inner shapes", "round holes", "outlines"],
        };
        patch["shapes"] = json!({"choices": kinds});
    }
    let mut hide = |keys: &[&str]| keys.iter().for_each(|k| patch[*k] = json!({"visible": false}));
    if picked {
        hide(&["shapes", "diameter", "sketch"]);
    }
    match kind {
        "drill" => hide(&["shapes"]), // round holes are all it cuts
        "chamfer" if tool.is_some_and(|t| round_of(t) > 0.0) => hide(&["width", "tip_offset"]),
        "relief" => {
            hide(&["body", "boundary"]);
            if text(values, "within").map_or(true, |w| BOUNDARY_NONE.contains(&w)) {
                hide(&["boundary_edge"]);
            }
            // a boundary whose sketch is gone stays listed: Check says it is missing
            let gone = text(values, "within").filter(|w| *w != BOUNDARY_NONE[0] && !sketches.iter().any(|s| s == w));
            let mut list = vec![json!({"const": BOUNDARY_NONE[0], "title": "Nothing: carve the whole model"})];
            list.extend(sketches.iter().map(|s| json!({"const": s, "title": format!("Sketch {s}")})));
            list.extend(gone.map(|g| json!({"const": g, "title": format!("Sketch {g} (not in the design)")})));
            patch["within"] = json!({"choices": list});
        }
        _ => {}
    }
    patch
}

/// How wide a V-bit cuts at a depth, mm: what is wider gets a flat floor, or its middle is left.
pub fn v_width(tool: &Value, depth: f64) -> f64 {
    let half = (tool["angle"].as_f64().unwrap_or(60.0).to_radians() / 2.0).tan();
    (2.0 * depth * half).min(tool["diameter"].as_f64().unwrap_or(6.0))
}

/// How far a preview's walls stand above the board's face, mm: the app fills a picked shape
/// with solid colour at the face, which hides whatever is under it.
const WALL_TOP: f64 = 0.8;

/// A cut as a wall from just above the board's face down to the tool's tip: its upper and lower
/// edge, point for point. A form's preview shows only bodies, so its toolpath is made of these.
pub type Wall = (Vec<[f64; 3]>, Vec<[f64; 3]>);

/// The walls of the cutting stretches of a path (`Built::path`), the longest `most` of them,
/// and how many cuts that leaves out. Z0 is the top of the stock; `lift` puts a point in the design.
/// `hole` is the tool's diameter when it only plunges: each hole is then drawn that wide.
pub fn walls(path: &[(bool, Vec<[f64; 3]>)], most: usize, hole: Option<f64>, lift: impl Fn([f64; 3]) -> [f64; 3]) -> (Vec<Wall>, usize) {
    const STEP: f64 = 0.02; // moves shorter than this seen from above are the tool going down
    let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut holes: Vec<[f64; 3]> = Vec::new();
    for (_, pts) in path.iter().filter(|(rapid, _)| !rapid) {
        let mut run: Vec<[f64; 3]> = Vec::new();
        for p in pts {
            match run.last_mut() {
                Some(q) if dist2(*q, *p) < STEP => {
                    // straight down or up: the wall is as deep as the tool went there
                    if p[2] < q[2] {
                        q[2] = p[2];
                    }
                }
                _ => run.push(*p),
            }
        }
        if let (Some(_), [p]) = (hole, run.as_slice()) {
            // a hole drilled in several goes is one hole, as deep as the last
            match holes.iter_mut().find(|h| dist2(**h, *p) < STEP) {
                Some(h) => h[2] = h[2].min(p[2]),
                None => holes.push(*p),
            }
        }
        if run.len() < 2 || run.iter().all(|p| p[2] >= 0.0) {
            continue;
        }
        for mut run in untangled(run) {
            // a wall that closes on itself is made in two halves: a surface takes open edges only
            if run.len() > 2 && dist2(run[0], run[run.len() - 1]) < STEP {
                let half = run.split_off(run.len() / 2);
                run.push(half[0]);
                runs.push(half);
            }
            runs.push(run);
        }
    }
    for h in holes.iter().filter(|h| h[2] < 0.0) {
        let r = hole.unwrap_or(0.0) / 2.0;
        let at = |k: usize| { let a = k as f64 * std::f64::consts::PI / 8.0; [h[0] + r * a.cos(), h[1] + r * a.sin(), h[2]] };
        runs.push((0..=8).map(at).collect());
        runs.push((8..=16).map(at).collect());
    }
    runs.retain(|r| r.len() > 1);
    let length = |r: &Vec<[f64; 3]>| r.windows(2).map(|w| dist2(w[0], w[1])).sum::<f64>();
    runs.sort_by(|a, b| length(b).total_cmp(&length(a)));
    let left = runs.len().saturating_sub(most);
    runs.truncate(most);
    // a wall has some height everywhere: its edges must not meet
    let edge = |r: &[[f64; 3]], z: &dyn Fn(f64) -> f64| r.iter().map(|p| lift([p[0], p[1], z(p[2])])).collect::<Vec<_>>();
    (runs.iter().map(|r| (edge(r, &|_| WALL_TOP), edge(r, &|z| z.min(-0.05)))).collect(), left)
}

/// A path cut up wherever it comes back to a point it has been at, as from one ring of a pocket to
/// the next: a surface may not touch itself. Loops come out as pieces that end where they start.
fn untangled(run: Vec<[f64; 3]>) -> Vec<Vec<[f64; 3]>> {
    let (mut out, mut piece): (Vec<Vec<[f64; 3]>>, Vec<[f64; 3]>) = (Vec::new(), Vec::new());
    // where each place of the piece is in it, by hundredths of a mm
    let mut been: HashMap<(i64, i64), usize> = HashMap::new();
    let place = |p: &[f64; 3]| ((p[0] * 100.0).round() as i64, (p[1] * 100.0).round() as i64);
    for p in run {
        if let Some(at) = been.get(&place(&p)).copied() {
            let mut ring = piece.split_off(at);
            piece.push(ring[0]);
            ring.push(p);
            out.extend([std::mem::take(&mut piece), ring]);
            been.clear();
        }
        been.insert(place(&p), piece.len());
        piece.push(p);
    }
    out.push(piece);
    out.retain(|r| r.len() > 1);
    out
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The job as a form's preview works it out: one operation, cut in one pass, since the walls of
/// its passes would lie on one another. What the operation's place depends on stays in the job:
/// the panels it lies among, and for a facing the drawing that sizes the stock.
pub fn only_op(job: &Value, id: Option<&str>) -> Value {
    let mut one = job.clone();
    let ops = job["ops"].as_array().map(Vec::as_slice).unwrap_or_default();
    let op = match id {
        Some(id) => ops.iter().find(|o| o["id"].as_str() == Some(id)),
        None => ops.last(),
    };
    let Some(op) = op else {
        one["ops"] = json!([]);
        return one;
    };
    let of_panel = |o: &Value| o["sketch"].as_str().is_some_and(|s| part_of(s).is_some());
    let unsized_facing = op["type"] == "facing" && job["stock"]["length"].as_f64().unwrap_or(0.0) <= 0.0;
    one["ops"] = ops.iter().filter(|o| o["id"] == op["id"] || unsized_facing || (of_panel(op) && of_panel(o))).cloned().collect();
    one["stock"]["only"] = op["id"].clone();
    if op["type"] != "vcarve" {
        for t in one["tools"].as_array_mut().into_iter().flatten() {
            t["stepdown"] = json!(1000.0);
        }
    }
    one
}

/// Whether a job for one sheet, or one side of the board, has to be built: always, but for a
/// preview only when it holds the operation previewed.
pub fn wanted(job: &Value) -> bool {
    let (Some(id), side) = (job["stock"]["only"].as_str(), job["stock"]["cut_side"].as_str()) else { return true };
    job["ops"].as_array().is_some_and(|ops| ops.iter().any(|o| o["id"].as_str() == Some(id) && side.map_or(true, |s| o["face"].as_str().unwrap_or(FACES[0]) == s)))
}

/// Change a job as one action does. `entry` is the plugin entry; `params`
/// its form values or the panel event. Returns a line saying what happened.
pub fn apply(job: &mut Value, entry: &str, params: &Value, first_sketch: Option<&str>) -> Result<String, String> {
    match entry {
        "setup" => {
            let st = job["stock"].clone();
            let cur = |k: &str, d: f64| st[k].as_f64().unwrap_or(d);
            let thickness = num(params, "thickness", cur("thickness", 18.0), 0.1, 1000.0)?;
            let file = text(params, "file").map(String::from).unwrap_or_else(|| st["file"].as_str().unwrap_or("part.nc").to_string());
            let lower = file.to_ascii_lowercase();
            if file.contains(['/', '\\']) || file.starts_with('.') || !(lower.ends_with(".nc") || lower.ends_with(".ngc")) {
                return Err("the file name must be a plain name ending in .nc or .ngc".into());
            }
            let pick = |key: &str, allowed: &[&str]| -> Result<String, String> {
                let v = text(params, key).map(String::from).unwrap_or_else(|| st[key].as_str().unwrap_or(allowed[0]).to_string());
                if allowed.contains(&v.as_str()) { Ok(v) } else { Err(format!("{key} must be one of: {}", allowed.join(", "))) }
            };
            let (length, width) = (num(params, "length", cur("length", 0.0), 0.0, 10000.0)?, num(params, "width", cur("width", 0.0), 0.0, 10000.0)?);
            if (length > 0.0) != (width > 0.0) {
                return Err("give the stock both a length and a width, or leave both at 0 to use the drawing's size".into());
            }
            let mut machines = vec!["none"];
            machines.extend(MACHINES.iter().map(|m| m.0));
            machines.push("custom");
            let machine = pick("machine", &machines)?;
            let travel = match MACHINES.iter().find(|m| m.0 == machine) {
                Some(m) => m.1,
                None => [num(params, "travel_x", cur("travel_x", 0.0), 0.0, 100000.0)?, num(params, "travel_y", cur("travel_y", 0.0), 0.0, 100000.0)?, num(params, "travel_z", cur("travel_z", 0.0), 0.0, 100000.0)?],
            };
            if machine == "custom" && travel.iter().any(|t| *t <= 0.0) {
                return Err("a custom machine needs its travel in X, Y and Z".into());
            }
            job["stock"] = json!({
                "length": length,
                "width": width,
                "place": pick("place", &PLACES)?,
                "origin": pick("origin", &ORIGINS)?,
                "z_zero": pick("z_zero", &Z_ZEROS)?,
                "machine": machine,
                "travel_x": travel[0],
                "travel_y": travel[1],
                "travel_z": travel[2],
                "thickness": thickness,
                // the gap left on each side of a panel that goes into a slot or recess of a part laid flat from a body
                "fit_clearance": num(params, "fit_clearance", cur("fit_clearance", 0.1), 0.0, 2.0)?,
                "overcut": num(params, "overcut", cur("overcut", 0.3), 0.0, 1.0)?,
                "safe_z": num(params, "safe_z", cur("safe_z", 10.0), 1.0, 200.0)?,
                "file": file,
                // the stock as a see-through body in the design
                "show_stock": params.get("show_stock").and_then(Value::as_bool).unwrap_or_else(|| st["show_stock"].as_bool().unwrap_or(true)),
                // one G-code file per tool: nothing depends on the controller stopping at M6
                "arcs": params.get("arcs").and_then(Value::as_bool).unwrap_or_else(|| st["arcs"].as_bool().unwrap_or(true)),
                "split_tools": params.get("split_tools").and_then(Value::as_bool).unwrap_or_else(|| st["split_tools"].as_bool().unwrap_or(true)),
                // a tool changer with a tool setter: one file, Z zeroed once
                "atc": params.get("atc").and_then(Value::as_bool).unwrap_or_else(|| st["atc"].as_bool().unwrap_or(false)),
                // a job that cuts both sides: how the board is turned over, and the dowels it goes onto
                "flip": pick("flip", &FLIPS)?,
                "pin_tool": num(params, "pin_tool", cur("pin_tool", 0.0), 0.0, 99.0)? as i64,
                "pin_depth": num(params, "pin_depth", cur("pin_depth", 10.0), 1.0, 50.0)?,
            });
            let pin_tool = job["stock"]["pin_tool"].as_i64().unwrap_or(0);
            if pin_tool > 0 {
                let t = job["tools"].as_array().and_then(|ts| ts.iter().find(|t| t["number"].as_i64() == Some(pin_tool)));
                let t = t.ok_or_else(|| format!("there is no tool {pin_tool} to drill the alignment pins' holes with; add it first with Add tool"))?;
                if t["kind"].as_str().unwrap_or("end mill") != "end mill" {
                    return Err(format!("tool {pin_tool} is not an end mill: the alignment pins' holes are drilled with an end mill as wide as the dowels"));
                }
            }
            Ok(if length > 0.0 { format!("stock {length} x {width} x {thickness} mm") } else { format!("stock {thickness} mm") })
        }
        "tool" => {
            let tools = job["tools"].as_array().cloned().unwrap_or_default();
            let id = text(params, "id");
            let at = match id {
                Some(id) => Some(position(&tools, id).ok_or_else(|| format!("no tool `{id}`"))?),
                None => None,
            };
            let mut tool = tool_from(params, at.map(|i| &tools[i]))?;
            if tool["number"].as_i64() == Some(0) {
                let free = (1..=99).find(|n| !tools.iter().any(|t| t["number"].as_i64() == Some(*n))).ok_or("tool numbers 1 to 99 are all taken")?;
                tool["number"] = match at {
                    Some(i) => tools[i]["number"].clone(),
                    None => json!(free),
                };
            }
            let number = tool["number"].as_i64();
            if tools.iter().enumerate().any(|(i, t)| Some(i) != at && t["number"].as_i64() == number) {
                return Err(format!("tool {} already exists; double-click it in the Tools table to change it", number.unwrap_or(0)));
            }
            if let Some(i) = at {
                let used = job["ops"].as_array().map_or(false, |ops| ops.iter().any(|op| ["tool", "clear_tool", "rest_tool", "rough_tool"].iter().any(|k| op[*k] == tools[i]["number"])));
                if used && tools[i]["kind"].as_str().unwrap_or("end mill") != tool["kind"].as_str().unwrap_or("end mill") {
                    return Err("operations use this tool; its type cannot change while they do".into());
                }
            }
            let mut tools = tools;
            let mut said = format!("tool {}", number.unwrap_or(0));
            if tool.as_object_mut().and_then(|o| o.remove("preset_applied")).is_some() {
                said.push_str(&format!(
                    ": {} starting point, feed {}, plunge {} mm/min, {} mm per pass, {} rpm; try it on scrap first",
                    tool["material"].as_str().unwrap_or(""),
                    plain(tool["feed"].as_f64().unwrap_or(0.0)),
                    plain(tool["plunge"].as_f64().unwrap_or(0.0)),
                    plain(tool["stepdown"].as_f64().unwrap_or(0.0)),
                    tool["rpm"].as_i64().unwrap_or(0)
                ));
            }
            match at {
                Some(i) => {
                    let old_number = tools[i]["number"].clone();
                    tool["id"] = tools[i]["id"].clone();
                    tools[i] = tool;
                    // operations name their tool by number: follow a renumbering
                    if let Some(ops) = job["ops"].as_array_mut() {
                        for op in ops.iter_mut() {
                            for key in ["tool", "clear_tool", "rest_tool", "rough_tool"] {
                                if op[key] == old_number {
                                    op[key] = json!(number);
                                }
                            }
                        }
                    }
                }
                None => {
                    tool["id"] = json!(next_id(job, &tools, "t"));
                    tools.push(tool);
                }
            }
            tools.sort_by_key(|t| t["number"].as_i64().unwrap_or(0));
            job["tools"] = Value::Array(tools);
            Ok(said)
        }
        "remove_tool" => {
            let id = row(params, "t", "a tool")?;
            let tools = job["tools"].as_array_mut().ok_or("no tools")?;
            let i = position(tools, id).ok_or_else(|| format!("no tool `{id}`"))?;
            let number = tools[i]["number"].clone();
            if job["ops"].as_array().map_or(false, |ops| ops.iter().any(|op| ["tool", "clear_tool", "rest_tool", "rough_tool"].iter().any(|k| op[*k] == number))) {
                return Err(format!("tool {number} is used by an operation; change or remove that operation first"));
            }
            job["tools"].as_array_mut().unwrap().remove(i);
            Ok(format!("removed tool {number}"))
        }
        "profile" | "pocket" | "drill" | "vcarve" | "facing" | "chamfer" | "engrave" | "inlay" | "relief" => {
            let ops = job["ops"].as_array().cloned().unwrap_or_default();
            let id = text(params, "id");
            let at = match id {
                Some(id) => Some(position(&ops, id).ok_or_else(|| format!("no operation `{id}`"))?),
                None => None,
            };
            if let Some(i) = at {
                if ops[i]["type"].as_str() != Some(entry) {
                    return Err(format!("operation {} is a {}, not a {entry}", ops[i]["id"], ops[i]["type"]));
                }
            }
            let mut op = op_from(entry, params, at.map(|i| &ops[i]), job, first_sketch)?;
            let said = op["name"].as_str().unwrap_or(entry).to_string();
            let mut ops = ops;
            match at {
                Some(i) => {
                    op["id"] = ops[i]["id"].clone();
                    ops[i] = op;
                }
                None => {
                    op["id"] = json!(next_id(job, &ops, "op"));
                    ops.push(op);
                }
            }
            job["ops"] = Value::Array(ops);
            Ok(said)
        }
        // a copy of an operation right after it, under a name and an id of its own
        "duplicate_op" => {
            let id = row(params, "op", "an operation")?;
            let mut ops = job["ops"].as_array().cloned().unwrap_or_default();
            let i = position(&ops, id).ok_or_else(|| format!("no operation `{id}`"))?;
            let mut copy = ops[i].clone();
            let name = copy["name"].as_str().unwrap_or(id);
            // "slot", "slot copy", "slot copy 2": never a copy of a copy of a copy
            let base = match name.rsplit_once(" copy") {
                Some((b, n)) if n.trim().is_empty() || n.trim().parse::<u32>().is_ok() => b,
                _ => name,
            };
            let taken = |n: &str| ops.iter().any(|o| o["name"].as_str() == Some(n));
            let mut name = format!("{base} copy");
            let mut n = 2;
            while taken(&name) {
                name = format!("{base} copy {n}");
                n += 1;
            }
            copy["name"] = json!(name);
            copy["id"] = json!(next_id(job, &ops, "op"));
            ops.insert(i + 1, copy);
            job["ops"] = Value::Array(ops);
            Ok(name)
        }
        "remove_op" | "move_up" | "move_down" => {
            let id = row(params, "op", "an operation")?;
            let ops = job["ops"].as_array_mut().ok_or("no operations")?;
            let i = position(ops, id).ok_or_else(|| format!("no operation `{id}`"))?;
            match entry {
                "remove_op" => {
                    let gone = ops.remove(i);
                    Ok(format!("removed {}", gone["name"].as_str().unwrap_or(id)))
                }
                "move_up" if i > 0 => {
                    ops.swap(i, i - 1);
                    Ok("moved up".into())
                }
                "move_down" if i + 1 < ops.len() => {
                    ops.swap(i, i + 1);
                    Ok("moved down".into())
                }
                _ => Ok("already at the end".into()),
            }
        }
        _ => Err(format!("no entry `{entry}`")),
    }
}

/// Whether the job is worked out fast enough to check after every change: a relief is not.
pub fn quick(job: &Value) -> bool {
    job["ops"].as_array().is_some_and(|ops| !ops.is_empty() && ops.iter().all(|o| o["type"] != "relief"))
}

/// What a build that was told to stop ends with; see `stop_when`.
pub const STOPPED: &str = "stopped: the job takes long to work out";

thread_local! {
    static STOP: std::cell::Cell<Option<fn() -> bool>> = const { std::cell::Cell::new(None) };
}

/// Builds from now on ask `stop` between shapes and operations whether to give up with `STOPPED`;
/// None lets them run to the end, as they do at first.
pub fn stop_when(stop: Option<fn() -> bool>) {
    STOP.set(stop);
}

/// Is the build to give up?
pub(crate) fn stopping() -> bool {
    STOP.get().is_some_and(|stop| stop())
}

fn go_on() -> Result<(), String> {
    if stopping() { Err(STOPPED.into()) } else { Ok(()) }
}

/// The sketches a job's operations cut, each once, in order of first use.
pub fn sketches_needed(job: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for op in job["ops"].as_array().map(Vec::as_slice).unwrap_or_default() {
        // the sketch an operation cuts, and the one a relief keeps to
        for s in [&op["sketch"], &op["boundary"]].into_iter().filter_map(|s| s.as_str()).filter(|s| !s.is_empty()) {
            if !out.iter().any(|x| x == s) {
                out.push(s.to_string());
            }
        }
    }
    out
}

pub struct Built {
    /// The whole program. Its text is empty when that is more than `MAX_FILE`: it is in `files`.
    pub program: Program,
    pub warnings: Vec<String>,
    pub file: String,
    /// What to write: the whole program under `file`, or one program per tool.
    pub files: Vec<(String, String)>,
    pub operations: usize,
    /// A picture of the job, as SVG.
    pub picture: String,
    /// The tool's way through the whole job, for drawing in the model: stretches of
    /// points in mm, Z0 on the top of the stock, each a rapid move (true) or cutting.
    pub path: Vec<(bool, Vec<[f64; 3]>)>,
    /// Where the job sits: the stock, the program's zero, the machine.
    pub datum: Datum,
    /// What the safety check held the program to, in the program's coordinates.
    pub limits: Limits,
    /// For each of `files`, the Z of the stock's first top in it: `limits.top`, or more
    /// in a file that is run after zeroing Z on a surface an earlier file faced.
    pub file_tops: Vec<f64>,
    /// The board as the job leaves it, from replaying every cut.
    pub simulated: crate::sim::Simulated,
    /// Where the top of the stock is in the design, in Z: the highest point of the model a
    /// relief carves, or 0 for a job cut from sketches. `path` is lifted by this when drawn.
    pub model_top: f64,
    /// For the bottom of a board cut from both sides: how its program lies in the design.
    pub underside: Option<Underside>,
    /// For a board cut from both sides: what to do at the machine for this side.
    pub turn: Option<String>,
}

/// Where a job sits. Everything in the sketch's coordinates, mm.
#[derive(Debug, Clone)]
pub struct Datum {
    /// The stock seen from above: min x, min y, max x, max y.
    pub stock: [f64; 4],
    /// Was the stock's size given, or is it the drawing's?
    pub sized: bool,
    /// The program's X0 Y0.
    pub origin: [f64; 2],
    /// The Z of the top of the stock in the program: 0, or the thickness with Z0 on the bed.
    pub top: f64,
    pub travel: Option<[f64; 3]>,
    /// The origin in words: "the sketch's origin", "the stock's lower left corner".
    pub origin_name: String,
}

/// Where the job sits, from the stock's settings and the drawing's extents
/// (min x, min y, max x, max y; None when no operation cuts a sketch).
pub fn datum(stock: &Value, drawing: Option<[f64; 4]>) -> Result<Datum, String> {
    let n = |k: &str| stock[k].as_f64().unwrap_or(0.0);
    let (length, width) = (n("length"), n("width"));
    let sized = length > 0.0 && width > 0.0;
    let rect = match (sized, drawing) {
        (false, Some(d)) => d,
        (false, None) => return Err("give the stock a length and a width in Stock: no operation cuts a sketch to take its size from".into()),
        (true, Some(d)) if stock["place"].as_str() != Some(PLACES[1]) => {
            let (cx, cy) = ((d[0] + d[2]) / 2.0, (d[1] + d[3]) / 2.0);
            [cx - length / 2.0, cy - width / 2.0, cx + length / 2.0, cy + width / 2.0]
        }
        (true, _) => [0.0, 0.0, length, width],
    };
    let where_ = stock["origin"].as_str().unwrap_or(ORIGINS[0]);
    let origin = match where_ {
        "lower left" => [rect[0], rect[1]],
        "lower right" => [rect[2], rect[1]],
        "upper left" => [rect[0], rect[3]],
        "upper right" => [rect[2], rect[3]],
        "centre" => [(rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0],
        _ => [0.0, 0.0],
    };
    let origin_name = match where_ {
        "centre" => "the centre of the stock".to_string(),
        w if ORIGINS[1..].contains(&w) => format!("the stock's {w} corner"),
        _ => "the sketch's origin".to_string(),
    };
    let top = if stock["z_zero"].as_str() == Some(Z_ZEROS[1]) { stock["thickness"].as_f64().unwrap_or(18.0) } else { 0.0 };
    let travel = (stock["machine"].as_str().unwrap_or("none") != "none" && n("travel_x") > 0.0 && n("travel_y") > 0.0 && n("travel_z") > 0.0)
        .then(|| [n("travel_x"), n("travel_y"), n("travel_z")]);
    Ok(Datum { stock: rect, sized, origin, top, travel, origin_name })
}

/// How deep a V-bit of whole angle `angle` (degrees) runs to cut a chamfer `width` wide
/// with its tip `tip_offset` outside the edge: the bit's side must reach from the tip to
/// the chamfer's inner edge at the surface.
pub fn chamfer_depth(width: f64, tip_offset: f64, angle: f64) -> f64 {
    (width + tip_offset) / (angle.to_radians() / 2.0).tan()
}

/// A number as people write it: no needless ".0".
fn plain(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Built {
    /// A point of `path` where it is in the design: lifted by the model's top, or for the bottom
    /// of a board turned over, mirrored back and measured up from the bottom face.
    pub fn placed(&self, p: [f64; 3]) -> [f64; 3] {
        match self.underside {
            Some(u) => {
                let q = u.mirror([p[0], p[1]]);
                [q[0], q[1], u.bottom_z - p[2]]
            }
            None => [p[0], p[1], p[2] + self.model_top],
        }
    }

    /// The picture's file name: the G-code's, ending .svg.
    pub fn picture_file(&self) -> String {
        format!("{}.svg", stem(&self.file).0)
    }

    /// The file name of the picture of the board as cut: the G-code's, ending -cut.png.
    pub fn cut_picture_file(&self) -> String {
        format!("{}-cut.png", stem(&self.file).0)
    }

    /// The board as cut, seen from above, as a PNG of at most 1 MiB.
    pub fn cut_picture(&self) -> Vec<u8> {
        crate::sim::picture(&self.simulated.stock, 1_000_000)
    }

    /// What the simulation found, in a line.
    pub fn simulated_line(&self) -> String {
        let s = &self.simulated;
        format!(
            "{} cm\u{b3} of wood removed, deepest {} mm{}",
            plain((s.removed_cm3 * 10.0).round() / 10.0),
            plain((s.deepest * 100.0).round() / 100.0),
            if s.through_cm2 > 0.0 { format!(", {} cm\u{b2} cut through", plain((s.through_cm2 * 10.0).round() / 10.0)) } else { String::new() }
        )
    }
}

/// A file name without its ending, and the ending with its dot.
fn stem(file: &str) -> (&str, &str) {
    match file.rfind('.') {
        Some(i) if i > 0 => file.split_at(i),
        _ => (file, ""),
    }
}

/// The most points of the tool's way that are drawn in the model: the app refuses a 3D sketch
/// of more than 20,000 lines.
const MOST_DRAWN: usize = 18_000;

/// `ops` as the G-code file `name` and `ending`, or as several to be run in order when one would
/// be bigger than the host writes. Each is checked on its own, and that they fit the machine
/// together with those before (`span`).
#[allow(clippy::too_many_arguments)]
fn in_files(ops: &[Op], setup: &Setup, name: &str, ending: &str, limits: &Limits, span: &mut Span, refuse: &dyn Fn(Vec<String>) -> String, warnings: &mut Vec<String>) -> Result<Vec<(String, String)>, String> {
    let length = measure(ops, setup).bytes;
    let mut texts = if length > MAX_FILE { Vec::new() } else { vec![emit(ops, setup).text] };
    let mut n = length.div_ceil(MAX_FILE);
    while texts.is_empty() {
        let mut count = 0;
        split_each(ops, n, |_| count += 1);
        let mut before: Option<ToolSpec> = None;
        split_each(ops, n, |part| {
            let k = texts.len();
            let mut notes = setup.notes.clone();
            if k > 0 {
                notes = vec![match part[0].tool {
                    ref t if Some(t) == before.as_ref() => format!("Carries on from part {k}: leave the tool, the stock and the zeros as they were for it"),
                    ref t => format!("Carries on from part {k} with tool {}: leave the stock and the zeros as they were for it", t.number),
                }];
            }
            texts.push(emit(&part, &Setup { title: format!("{}, part {} of {count}", setup.title, k + 1), notes, datum: setup.datum.clone(), ..*setup }).text);
            before = part.last().map(|o| o.tool.clone());
        });
        if texts.iter().any(|t| t.len() > MAX_FILE) {
            texts.clear();
        }
        n += 1;
    }
    for text in &texts {
        go_on()?;
        let problems = verify_spanning(text, limits, span);
        if !problems.is_empty() {
            return Err(refuse(problems));
        }
    }
    if texts.len() == 1 {
        return Ok(vec![(format!("{name}{ending}"), texts.remove(0))]);
    }
    warnings.push(format!(
        "{name}{ending} would be bigger than the app lets a plugin write, so it is in {} parts: run {name}-part1{ending} to {name}-part{}{ending} in order, without moving the stock or zeroing again between them",
        texts.len(),
        texts.len()
    ));
    Ok(texts.into_iter().enumerate().map(|(k, t)| (format!("{name}-part{}{ending}", k + 1), t)).collect())
}

/// The rectangle an inlay's plug is cut in: its shapes' extents and a margin.
fn plug_border(found: &[Target], margin: f64) -> Option<[f64; 4]> {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for t in found {
        let pl = match t {
            Target::Outline(part) => &part.outer,
            Target::Hole(h) => &h.pline,
        };
        if let Some(e) = pl.extents() {
            b = [b[0].min(e.min_x), b[1].min(e.min_y), b[2].max(e.max_x), b[3].max(e.max_y)];
        }
    }
    (b[0] <= b[2]).then(|| [b[0] - margin, b[1] - margin, b[2] + margin, b[3] + margin])
}

/// The operations that cut the stock or a body, not a drawing.
const NO_SKETCH: [&str; 2] = ["facing", "relief"];
/// What an operation cuts when its shapes were clicked in the model.
pub const PICKED: &str = "picked shapes";
/// What a V-carve does in places too wide for its bit at the depth given.
pub const WIDE: [&str; 2] = ["v only", "flat bottom"];

/// Where `build_with` keeps the shapes picked for an operation, among the sketches' parts.
fn picked_key(op: &Value) -> String {
    format!("{}\0{}", op["sketch"].as_str().unwrap_or_default(), op["id"].as_str().unwrap_or_default())
}

/// What follows `picked_key` for the shapes picked that lie inside another one.
const PICKED_INSIDE: &str = "\0inside";

/// The closed shapes an operation cuts: those picked for it, or its sketch's of its kind.
fn targets_of<'a>(parsed: &'a HashMap<String, Vec<Part>>, o: &Value) -> Vec<Target<'a>> {
    let shapes = o["shapes"].as_str().unwrap_or("outlines");
    if shapes == PICKED {
        let of = |key: String| parsed.get(&key).map(Vec::as_slice).unwrap_or_default();
        let inside = of(picked_key(o) + PICKED_INSIDE).iter().flat_map(|p| &p.holes).map(Target::Hole);
        return of(picked_key(o)).iter().map(Target::Outline).chain(inside).collect();
    }
    match parsed.get(o["sketch"].as_str().unwrap_or_default()) {
        Some(ps) if shapes != ENGRAVE_SHAPES[0] => targets(ps, shapes, o["diameter"].as_f64().unwrap_or(0.0)),
        _ => Vec::new(),
    }
}

enum Target<'a> {
    Outline(&'a Part),
    Hole(&'a Hole),
}

fn targets<'a>(parts: &'a [Part], shapes: &str, diameter: f64) -> Vec<Target<'a>> {
    let mut out = Vec::new();
    for p in parts {
        match shapes {
            "outlines" => out.push(Target::Outline(p)),
            "round holes" => out.extend(
                p.holes
                    .iter()
                    .filter(|h| h.circle.map_or(false, |c| diameter <= 0.0 || (c.1 - diameter).abs() <= 0.05))
                    .map(Target::Hole),
            ),
            _ => out.extend(p.holes.iter().filter(|h| h.circle.is_none()).map(Target::Hole)),
        }
    }
    out
}

/// The start of the name an operation gives as its sketch when it cuts a panel laid flat
/// from a body: `body:Base` is the outline of body Base and the cuts through it,
/// `body:Base@6` its recesses 6 mm deep, `body:Base@6 from below` those 6 mm deep in its
/// other face.
pub const PART: &str = "body:";
const BELOW: &str = " from below";

/// The name such an operation gives as its sketch: the depth of the recesses it holds, and
/// whether they open to the panel's lower face.
pub fn part_sketch(body: &str, depth: Option<(f64, bool)>) -> String {
    match depth {
        Some((d, under)) => format!("{PART}{body}@{}{}", plain(d), if under { BELOW } else { "" }),
        None => format!("{PART}{body}"),
    }
}

/// The body such a sketch name is cut from, and the depth of the recesses it holds with
/// whether they open to its lower face.
fn part_of(sketch: &str) -> Option<(&str, Option<(f64, bool)>)> {
    let rest = sketch.strip_prefix(PART)?;
    let depth = |d: &str| -> Option<(f64, bool)> {
        let (d, under) = d.strip_suffix(BELOW).map_or((d, false), |d| (d, true));
        Some((d.parse::<f64>().ok()?, under))
    };
    Some(match rest.rsplit_once('@').and_then(|(body, d)| Some((body, depth(d)?))) {
        Some((body, d)) => (body, Some(d)),
        None => (rest, None),
    })
}

/// The bodies the job's operations cut as panels: in the order they were added, which is
/// the order they lie in along the sheet.
pub fn part_bodies(job: &Value) -> Vec<String> {
    let used: Vec<String> = sketches_needed(job).iter().filter_map(|s| part_of(s).map(|p| p.0.to_string())).collect();
    let mut out: Vec<String> = job["parts"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter_map(|b| b.as_str().map(String::from)).filter(|b| used.contains(b)).collect();
    for b in used {
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// The space left between panels: room for the cut-out's tool on both and wood between.
fn part_gap(job: &Value) -> f64 {
    let widest = job["tools"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter(|t| t["kind"].as_str().unwrap_or("end mill") == "end mill").filter_map(|t| t["diameter"].as_f64()).fold(0.0, f64::max);
    2.0 * widest + 3.0
}

/// Where a panel goes: the sheet it is cut from (0 the first), its lower left corner there,
/// and whether it lies a quarter turn from how it was laid flat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub sheet: usize,
    pub at: [f64; 2],
    pub turned: bool,
}

/// Where panels of the given sizes go, in order. With no stock size they lie side by side
/// in one row from X0 Y0. On a sheet of a given length and width they start half a gap in
/// from its corner and fill rows along X, the largest panel first: each goes into the first
/// row that has the length left and is tall enough for it, else starts a row above; if the sheet has no room for
/// it that way, the same is tried with the panel a quarter turn round; else it goes on to
/// the next sheet. The error is the index of a panel that no sheet holds, even alone.
fn part_places(job: &Value, sizes: &[[f64; 2]]) -> Result<Vec<Place>, usize> {
    let gap = part_gap(job);
    let n = |k: &str| job["stock"][k].as_f64().unwrap_or(0.0);
    let Some([length, width]) = (n("length") > 0.0 && n("width") > 0.0).then(|| [n("length"), n("width")]) else {
        let mut x = 0.0;
        return Ok(sizes
            .iter()
            .map(|size| {
                let at = [x, 0.0];
                x += size[0] + gap;
                Place { sheet: 0, at, turned: false }
            })
            .collect());
    };
    let margin = gap / 2.0;
    let holds = |size: [f64; 2]| size[0] + 2.0 * margin <= length + 1e-6 && size[1] + 2.0 * margin <= width + 1e-6;
    // Each sheet's rows; a row is its Y, its height, and the X its next panel starts at.
    let mut sheets: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut places = vec![Place { sheet: 0, at: [0.0, 0.0], turned: false }; sizes.len()];
    // the largest panels are placed first: the small ones then fill what is left beside them
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|a, b| (sizes[*b][0] * sizes[*b][1]).total_cmp(&(sizes[*a][0] * sizes[*a][1])));
    if let Some(i) = (0..sizes.len()).find(|i| !holds(sizes[*i]) && !holds([sizes[*i][1], sizes[*i][0]])) {
        return Err(i);
    }
    for i in order {
        let size = &sizes[i];
        let ways: Vec<(bool, [f64; 2])> = [(false, *size), (true, [size[1], size[0]])].into_iter().filter(|w| holds(w.1)).collect();
        let mut k = 0;
        let (k, r, turned, size) = 'placed: loop {
            if k == sheets.len() {
                sheets.push(Vec::new());
            }
            let rows = &mut sheets[k];
            for &(turned, size) in &ways {
                if let Some(r) = rows.iter().position(|r| r[2] + size[0] <= length - margin + 1e-6 && size[1] <= r[1] + 1e-6) {
                    break 'placed (k, r, turned, size);
                }
                let y = rows.last().map_or(margin, |r| r[0] + r[1] + gap);
                if y + size[1] <= width - margin + 1e-6 {
                    rows.push([y, size[1], margin]);
                    break 'placed (k, rows.len() - 1, turned, size);
                }
            }
            k += 1;
        };
        let row = &mut sheets[k][r];
        places[i] = Place { sheet: k, at: [row[2], row[0]], turned };
        row[2] += size[0] + gap;
    }
    Ok(places)
}

/// The job's panels laid flat, each with where it goes.
fn part_layout<'a>(job: &Value, panels: &'a HashMap<String, Result<Panel, String>>) -> Result<Vec<(String, &'a Panel, Place)>, String> {
    let bodies = part_bodies(job);
    let mut flat = Vec::new();
    for body in &bodies {
        flat.push(match panels.get(body) {
            Some(Ok(p)) => p,
            Some(Err(e)) => return Err(format!("body {body} cannot be cut as a flat panel: {e}")),
            None => return Err(format!("the design has no body named {body}; remove its operations or run Parts from bodies again")),
        });
    }
    let places = part_places(job, &flat.iter().map(|p| p.size).collect::<Vec<_>>()).map_err(|i| {
        let n = |k: &str| job["stock"][k].as_f64().unwrap_or(0.0);
        let room = part_gap(job);
        format!(
            "body {} does not fit the stock: laid flat it is {} x {} mm, and with {} mm round it for the tool that is more than the {} x {} mm stock either way round. Give a larger stock in Stock, or remove its operations",
            bodies[i],
            plain((flat[i].size[0] * 10.0).round() / 10.0),
            plain((flat[i].size[1] * 10.0).round() / 10.0),
            plain(room / 2.0),
            plain(n("length")),
            plain(n("width"))
        )
    })?;
    Ok(bodies.into_iter().zip(flat).zip(places).map(|((b, p), place)| (b, p, place)).collect())
}

/// The drawings the job's panel operations cut, by the sketch names they give: the panels
/// laid out by `part_places`, in one row or in rows on the sheet, each sheet's from its own
/// corner, a panel turned where that found it room. `panels` maps each of `part_bodies` to that body laid flat, or why it could not be.
pub fn part_sketches(job: &Value, panels: &HashMap<String, Result<Panel, String>>) -> Result<HashMap<String, Value>, String> {
    let needed = sketches_needed(job);
    let mut out = HashMap::new();
    for (body, panel, place) in part_layout(job, panels)? {
        let at = place.at;
        let turned;
        let panel = if place.turned {
            turned = panel.turned();
            &turned
        } else {
            panel
        };
        for name in &needed {
            match part_of(name) {
                Some((b, None)) if b == body => out.insert(name.clone(), panel.sketch(at)),
                Some((b, Some((d, under)))) if b == body => out.insert(
                    name.clone(),
                    panel
                        .recess_sketch(d, under, at)
                        .ok_or_else(|| format!("body {body} has no recess {} mm deep{} any more; run Parts from bodies again", plain(d), if under { " in its other face" } else { "" }))?,
                ),
                _ => None,
            };
        }
    }
    Ok(out)
}

/// Where each of the job's panels goes, by body.
pub fn part_placed(job: &Value, panels: &HashMap<String, Result<Panel, String>>) -> Result<Vec<(String, Place)>, String> {
    Ok(part_layout(job, panels)?.into_iter().map(|(b, _, place)| (b, place)).collect())
}

/// The bodies cut from each sheet, in order: one sheet unless the stock has a size and the
/// panels need more than one of it.
pub fn part_sheets(job: &Value, panels: &HashMap<String, Result<Panel, String>>) -> Result<Vec<Vec<String>>, String> {
    let mut sheets: Vec<Vec<String>> = Vec::new();
    for (body, _, place) in part_layout(job, panels)? {
        let k = place.sheet;
        if sheets.len() <= k {
            sheets.resize(k + 1, Vec::new());
        }
        sheets[k].push(body);
    }
    Ok(sheets)
}

/// The job as one job for each sheet of `part_sheets`: a sheet's job has the operations
/// that cut its bodies, and the first also those that cut drawn sketches or carve a model.
/// Each writes its own file, the job's with -sheet1, -sheet2 ... before the ending. A job
/// of one sheet is given back as it is.
pub fn sheet_jobs(job: &Value, sheets: &[Vec<String>]) -> Vec<Value> {
    if sheets.len() < 2 {
        return vec![job.clone()];
    }
    let file = job["stock"]["file"].as_str().unwrap_or("part.nc").to_string();
    let (name, ending) = stem(&file);
    sheets
        .iter()
        .enumerate()
        .map(|(k, bodies)| {
            let mut one = job.clone();
            one["stock"]["file"] = json!(format!("{name}-sheet{}{ending}", k + 1));
            if let Some(ops) = one["ops"].as_array_mut() {
                ops.retain(|o| match o["sketch"].as_str().and_then(part_of) {
                    Some((body, _)) => bodies.iter().any(|b| b == body),
                    None => k == 0,
                });
            }
            one
        })
        .collect()
}

/// What Parts from bodies did.
pub struct PartsAdded {
    /// The bodies whose operations were made, in order.
    pub added: Vec<String>,
    /// The bodies that are not flat panels, each with the reason.
    pub left_out: Vec<(String, String)>,
    /// Things to know about what was made.
    pub notes: Vec<String>,
    /// How many operations were made.
    pub ops: usize,
}

/// Make the operations that cut `panels` (bodies laid flat, in the order given): for each,
/// pockets for its recesses, its holes and slots cut through as pockets (no loose piece
/// comes free), then its outline cut out with tabs. A body that already has operations
/// gets them afresh. `params`: tool, tabs, tab_width, tab_height, corners.
pub fn add_parts(job: &mut Value, panels: &[(String, Result<Panel, String>)], params: &Value) -> Result<PartsAdded, String> {
    let mut next = job.clone();
    let mut did = PartsAdded { added: Vec::new(), left_out: Vec::new(), notes: Vec::new(), ops: 0 };
    let tool = num(params, "tool", 1.0, 1.0, 99.0)? as i64;
    let tool_d = next["tools"].as_array().and_then(|t| t.iter().find(|t| t["number"].as_i64() == Some(tool))).and_then(|t| t["diameter"].as_f64()).ok_or_else(|| format!("there is no tool {tool}; add it first with Add tool"))?;
    let corners = text(params, "corners").unwrap_or(CORNERS[1]).to_string();
    if !CORNERS.contains(&corners.as_str()) {
        return Err(format!("corners must be one of {}", CORNERS.join(", ")));
    }
    let sheet = next["stock"]["thickness"].as_f64().unwrap_or(18.0);
    for (body, panel) in panels {
        let panel = match panel {
            Ok(p) => p,
            Err(e) => {
                did.left_out.push((body.clone(), e.clone()));
                continue;
            }
        };
        if let Some(ops) = next["ops"].as_array_mut() {
            ops.retain(|o| o["sketch"].as_str().and_then(part_of).map_or(true, |p| p.0 != body));
        }
        let before = next["ops"].as_array().map_or(0, Vec::len);
        let add = |next: &mut Value, kind: &str, mut op: Value| -> Result<(), String> {
            op["tool"] = json!(tool);
            apply(next, kind, &op, None).map(|_| ()).map_err(|e| format!("body {body}: {e}"))
        };
        // round holes by diameter: a pocket where the tool goes in, a drilling where it just fits
        let round = |next: &mut Value, notes: &mut Vec<String>, sketch: &str, loops: Vec<f64>, depth: Option<f64>, face: &str| -> Result<(), String> {
            let mut sizes: Vec<f64> = loops.iter().map(|d| (d * 100.0).round() / 100.0).collect();
            sizes.sort_by(f64::total_cmp);
            sizes.dedup();
            for d in sizes {
                let (through, deep) = (depth.is_none(), depth.unwrap_or(1.0));
                let name = format!("{body}: {} mm holes{}{}", plain(d), depth.map_or(String::new(), |x| format!(", {} mm deep", plain(x))), if face == FACES[1] { " from below" } else { "" });
                if d > tool_d + 0.05 {
                    add(next, "pocket", json!({"name": name, "sketch": sketch, "shapes": "round holes", "diameter": d, "through": through, "depth": deep, "face": face}))?;
                } else if (d - tool_d).abs() <= 0.05 {
                    add(next, "drill", json!({"name": name, "sketch": sketch, "diameter": d, "through": through, "depth": deep, "face": face}))?;
                } else {
                    notes.push(format!("{body}: its {} mm holes are narrower than the {} mm tool and are left out; add a drilling or a pocket with a thinner tool for sketch {sketch}", plain(d), plain(tool_d)));
                }
            }
            Ok(())
        };
        // corner relief is asked for only where the tool leaves a corner to relieve
        let style = if corners == CORNERS[2] { Corners::Tbone } else if corners == CORNERS[1] { Corners::Dogbone } else { Corners::AsCut };
        let relieved = |drawn: Option<Value>, outline: bool| -> &str {
            let ps = drawn.and_then(|d| parts(&d).ok()).unwrap_or_default();
            let any = ps.iter().any(|p| {
                if outline {
                    !reliefs(&p.outer, false, tool_d / 2.0, style).is_empty()
                } else {
                    p.holes.iter().filter(|h| h.circle.is_none()).any(|h| !reliefs(&h.pline, true, tool_d / 2.0, style).is_empty() || h.islands.iter().any(|i| !reliefs(i, false, tool_d / 2.0, style).is_empty()))
                }
            });
            if any { corners.as_str() } else { CORNERS[0] }
        };
        // recesses in the panel's other face are cut from the bottom, the sheet turned over
        for (depth, under) in panel.depths() {
            let sketch = part_sketch(body, Some((depth, under)));
            let face = if under { FACES[1] } else { FACES[0] };
            let here: Vec<&crate::panel::Recess> = panel.recesses.iter().filter(|r| r.under == under && (r.depth - depth).abs() < 1e-3).collect();
            if here.iter().any(|r| r.outer.circle().is_none()) {
                add(
                    &mut next,
                    "pocket",
                    json!({"name": format!("{body}: recess {} mm deep{}", plain(depth), if under { " from below" } else { "" }), "sketch": sketch, "shapes": "inner shapes", "through": false, "depth": depth, "face": face,
                           "corners": relieved(panel.recess_sketch(depth, under, [0.0, 0.0]), false)}),
                )?;
            }
            round(&mut next, &mut did.notes, &sketch, here.iter().filter_map(|r| r.outer.circle()).collect(), Some(depth), face)?;
            if here.iter().any(|r| r.open) {
                did.notes.push(format!("{body}: a recess {} mm deep runs out at the panel's edge; the tool stops at the edge, so look at its corners there in Show path", plain(depth)));
            }
        }
        let sketch = part_sketch(body, None);
        if panel.cuts.iter().any(|c| c.circle().is_none()) {
            add(&mut next, "pocket", json!({"name": format!("{body}: slots"), "sketch": sketch, "shapes": "inner shapes", "through": true, "corners": relieved(Some(panel.sketch([0.0, 0.0])), false)}))?;
        }
        round(&mut next, &mut did.notes, &sketch, panel.cuts.iter().filter_map(|c| c.circle()).collect(), None, FACES[0])?;
        // a panel with recesses in both faces is cut out last, from the bottom: the sheet is
        // turned over while the panel is still whole
        let mut cut_out = json!({"name": format!("{body}: cut out"), "sketch": sketch, "shapes": "outlines", "through": true, "corners": relieved(Some(panel.sketch([0.0, 0.0])), true),
                                 "face": if panel.two_sided() { FACES[1] } else { FACES[0] }});
        for key in ["tabs", "tab_width", "tab_height"] {
            if let Some(v) = params.get(key).filter(|v| !v.is_null()) {
                cut_out[key] = v.clone();
            }
        }
        add(&mut next, "profile", cut_out)?;
        if panel.two_sided() {
            did.notes.push(format!("{body} has recesses in both faces: those in its other face are cut from the bottom, with the sheet turned over, and it is cut out from there"));
        }
        if (panel.thickness - sheet).abs() > 0.05 {
            did.notes.push(format!("{body} is modelled {} mm thick; the stock is {} mm (Stock, Stock thickness)", plain(panel.thickness), plain(sheet)));
        }
        if !next["parts"].is_array() {
            next["parts"] = json!([]);
        }
        if let Some(parts) = next["parts"].as_array_mut().filter(|p| !p.iter().any(|b| b.as_str() == Some(body))) {
            parts.push(json!(body));
        }
        did.ops += next["ops"].as_array().map_or(0, Vec::len) - before;
        did.added.push(body.clone());
    }
    // cut from both sides, the sheet must be found again turned over
    if panels.iter().any(|(b, p)| did.added.contains(b) && p.as_ref().is_ok_and(Panel::two_sided)) {
        let stock = &next["stock"];
        let sized = stock["length"].as_f64().unwrap_or(0.0) > 0.0 && stock["width"].as_f64().unwrap_or(0.0) > 0.0;
        let found = stock["pin_tool"].as_i64().unwrap_or(0) > 0 || stock["origin"].as_str().unwrap_or(ORIGINS[0]) != ORIGINS[0];
        let mut needs = Vec::new();
        if !sized {
            needs.push("the sheet's length and width");
        }
        if !found {
            needs.push("X0 Y0 on a corner of the sheet, or alignment pins");
        }
        if !needs.is_empty() {
            did.notes.push(format!("to turn the sheet over and find it again, give {} in Stock", needs.join(", and ")));
        }
    }
    if did.added.is_empty() {
        return Err(match did.left_out.as_slice() {
            [] => "the design has no body to make parts from".to_string(),
            [(body, why)] => format!("body {body} is not a flat panel: {why}"),
            many => format!("none of the bodies is a flat panel. {}", many.iter().map(|(b, w)| format!("{b}: {w}")).collect::<Vec<_>>().join("; ")),
        });
    }
    *job = next;
    Ok(did)
}

/// A straight-sided rectangle's corners, in order, when `pl` is one.
fn rectangle(pl: &Polyline<f64>) -> Option<[[f64; 2]; 4]> {
    if pl.vertex_count() != 4 || (0..4).any(|i| pl.at(i).bulge != 0.0) {
        return None;
    }
    let p: Vec<[f64; 2]> = (0..4).map(|i| [pl.at(i).x, pl.at(i).y]).collect();
    let side = |i: usize| [p[(i + 1) % 4][0] - p[i][0], p[(i + 1) % 4][1] - p[i][1]];
    let square = (0..4).all(|i| {
        let (a, b) = (side(i), side((i + 1) % 4));
        (a[0] * b[0] + a[1] * b[1]).abs() <= 1e-6 * a[0].hypot(a[1]) * b[0].hypot(b[1])
    });
    square.then(|| [p[0], p[1], p[2], p[3]])
}

/// Make the notches in a panel's outline fit the sheet. A notch is a square-cornered bay in
/// the edge: two walls, each from a corner of the edge in to an inside corner, and a floor
/// between them. Each wall and the floor move `clearance` into the panel, and a notch as wide
/// as the body is thick (it takes another panel's edge) becomes as wide as the sheet's real
/// thickness first. The shoulders beside a tab are not notches (one inside corner each): a
/// tab keeps its size, its slot has the clearance. Returns how many took the sheet's thickness.
fn fit_notches(outer: &mut Polyline<f64>, modelled: f64, sheet: f64, clearance: f64) -> usize {
    let n = outer.vertex_count();
    if n < 8 {
        return 0;
    }
    let at = |i: usize| outer.at(i % n);
    let p = |i: usize| [at(i).x, at(i).y];
    let side = |i: usize| [p(i + 1)[0] - p(i)[0], p(i + 1)[1] - p(i)[1]];
    let len = |v: [f64; 2]| v[0].hypot(v[1]);
    let ccw = if outer.area() >= 0.0 { 1.0 } else { -1.0 };
    // the turn at vertex i: 1 a square corner sticking out, -1 a square inside corner, 0 neither
    let turn = |i: usize| {
        let (a, b) = (side(i + n - 1), side(i));
        if at(i + n - 1).bulge != 0.0 || at(i).bulge != 0.0 || (a[0] * b[0] + a[1] * b[1]).abs() > 1e-6 * len(a) * len(b) {
            return 0;
        }
        if (a[0] * b[1] - a[1] * b[0]) * ccw > 0.0 { 1 } else { -1 }
    };
    let mut moved: Vec<[f64; 2]> = (0..n).map(|i| p(i)).collect();
    let mut resized = 0;
    // a notch: a mouth corner at i, inside corners at i+1 and i+2, a mouth corner at i+3
    for i in 0..n {
        if [turn(i), turn(i + 1), turn(i + 2), turn(i + 3)] != [1, -1, -1, 1] {
            continue;
        }
        let (wall, floor) = (side(i), side(i + 1));
        let width = len(floor);
        let takes_sheet = (width - modelled).abs() <= 0.05 && (sheet - modelled).abs() >= 1e-9;
        let wider = ((if takes_sheet { sheet } else { width }) + 2.0 * clearance - width) / 2.0;
        // the edge beside each wall must have the room: half of it, as its other end may move too
        if wider >= len(side(i + n - 1)) / 2.0 || wider >= len(side(i + 3)) / 2.0 || width + 2.0 * wider <= 0.0 {
            continue;
        }
        resized += takes_sheet as usize;
        let (f, w) = ([floor[0] / width, floor[1] / width], [wall[0] / len(wall), wall[1] / len(wall)]);
        for (k, along, deeper) in [(i, -wider, 0.0), (i + 1, -wider, clearance), (i + 2, wider, clearance), (i + 3, wider, 0.0)] {
            let m = &mut moved[k % n];
            *m = [m[0] + f[0] * along + w[0] * deeper, m[1] + f[1] * along + w[1] * deeper];
        }
    }
    let mut pl = Polyline::new_closed();
    for (i, m) in moved.iter().enumerate() {
        pl.add(m[0], m[1], outer.at(i).bulge);
    }
    *outer = pl;
    resized
}

/// Make the slots, recesses and notches of a panel laid flat from a body fit the sheet: each
/// slot and recess is cut `clearance` outside its line on every side (its corners stay sharp,
/// so they can still be relieved), and a rectangular one as wide as the body is thick (it
/// takes another panel's edge or tab) is made as wide as the sheet's real thickness instead
/// of the modelled one. Notches in the outline as `fit_notches` makes them. Round holes stay
/// as modelled. Returns how many took the sheet's thickness.
fn fit(ps: &mut [Part], modelled: f64, sheet: f64, clearance: f64) -> usize {
    let mut resized = 0;
    for part in ps.iter_mut() {
        resized += fit_notches(&mut part.outer, modelled, sheet, clearance);
    }
    for hole in ps.iter_mut().flat_map(|p| p.holes.iter_mut()).filter(|h| h.circle.is_none()) {
        hole.grow = clearance;
        let Some(p) = rectangle(&hole.pline) else { continue };
        let (a, b) = ([p[1][0] - p[0][0], p[1][1] - p[0][1]], [p[2][0] - p[1][0], p[2][1] - p[1][1]]);
        let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
        let takes_sheet = |l: f64| (l - modelled).abs() <= 0.05;
        if !(takes_sheet(la) || takes_sheet(lb)) || (sheet - modelled).abs() < 1e-9 {
            continue;
        }
        resized += 1;
        let (na, nb) = (if takes_sheet(la) { sheet } else { la }, if takes_sheet(lb) { sheet } else { lb });
        let c = [(p[0][0] + p[2][0]) / 2.0, (p[0][1] + p[2][1]) / 2.0];
        let (ua, ub) = ([a[0] / la * na / 2.0, a[1] / la * na / 2.0], [b[0] / lb * nb / 2.0, b[1] / lb * nb / 2.0]);
        let mut pl = Polyline::new_closed();
        for (sa, sb) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            pl.add(c[0] + sa * ua[0] + sb * ub[0], c[1] + sa * ua[1] + sb * ub[1], 0.0);
        }
        hole.pline = pl;
    }
    resized
}

/// Toolpaths, G-code and its safety check for a job. `sketches` maps a sketch
/// name to what `sketch.inspect` returned for it.
pub fn build(job: &Value, sketches: &HashMap<String, Value>, title: &str) -> Result<Built, String> {
    build_with(job, sketches, &HashMap::new(), title)
}

/// The bodies the job's relief operations carve, by name; "" is the design's first body.
pub fn bodies_needed(job: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for op in job["ops"].as_array().map(Vec::as_slice).unwrap_or_default() {
        if op["type"].as_str() == Some("relief") {
            let b = op["body"].as_str().unwrap_or("").to_string();
            if !out.contains(&b) {
                out.push(b);
            }
        }
    }
    out
}

/// The model's surface on a grid coarse enough that a tapered tool can follow it in the app's
/// time and memory. How many grid points such a tool is tried against depends on the surface,
/// so that is measured on it. (For the other tools the grid is chosen before.)
fn fit_grid(mesh: &Mesh, mut m: HeightMap, cuts: &[Cut], above: f64, area: [f64; 4]) -> Result<HeightMap, String> {
    loop {
        let (mut tried, mut points) = (0.0, 0.0f64);
        for c in cuts.iter().filter(|c| c.taper.is_some()) {
            let passes_apart = (c.stepover * c.tip_diameter() / m.cell).round().max(1.0);
            let set_down = (m.nx * m.ny) as f64 / passes_apart;
            tried += set_down * Cutter::new(c, &m).effort(&m);
            points = points.max(set_down);
        }
        // how much coarser: the points go by the square of the grid step (by the step alone once
        // the passes are more than a step apart), the tries by its third or fourth power
        let over = (tried / 2.5e8).powf(0.25).max((points / 1.2e6).sqrt());
        if over <= 1.0 || m.cell >= 1.0 {
            return Ok(m);
        }
        let cell = (m.cell * over.max(1.05) * 100.0).ceil() / 100.0;
        m = height_map_over(mesh, cell, -m.floor, above, area)?;
    }
}

/// Whether a relief of this body asks for a big mesh to be read in full, page by page.
pub fn mesh_in_full(job: &Value, body: &str) -> bool {
    job["ops"].as_array().is_some_and(|ops| ops.iter().any(|op| op["type"] == "relief" && op["body"].as_str().unwrap_or("") == body && op["big_mesh"] == true))
}

fn is_plug(op: &Value) -> bool {
    op["type"].as_str() == Some("inlay") && op["part"].as_str() == Some(INLAY_PARTS[1])
}

/// What a job cuts, read from the design's sketches and bodies, before any toolpath.
struct Laid {
    /// The shapes of each sketch, and of each operation with picked ones.
    parsed: HashMap<String, Vec<Part>>,
    /// The open lines, the same way.
    lines: HashMap<String, Vec<Polyline<f64>>>,
    /// min x, min y, max x, max y of everything that is cut; None when that is the stock alone.
    drawing: Option<[f64; 4]>,
    /// The design's Z of the stock's top: a carved model's highest point, or 0.
    model_top: f64,
    fit_notes: Vec<String>,
}

/// `extents`: min x, y, z and max x, y, z of each body of `bodies_needed`.
fn lay(job: &Value, sketches: &HashMap<String, Value>, extents: &HashMap<String, [f64; 6]>) -> Result<Laid, String> {
    let stock = &job["stock"];
    let thickness = stock["thickness"].as_f64().unwrap_or(18.0);
    let ops_json = job["ops"].as_array().cloned().unwrap_or_default();
    let mut parsed: HashMap<String, Vec<Part>> = HashMap::new();
    let mut lines: HashMap<String, Vec<Polyline<f64>>> = HashMap::new();
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut fit_notes: Vec<String> = Vec::new();
    for name in sketches_needed(job) {
        go_on()?;
        let data = sketches.get(&name).ok_or_else(|| format!("the design has no sketch named {name}"))?;
        // lines that close no shape matter only to an engraving along them
        let has_line = |o: &Value| o["picked"].as_array().is_some_and(|ps| ps.iter().any(|p| p["line"].is_string()));
        let wants_lines = ops_json.iter().any(|o| o["sketch"].as_str() == Some(&name) && (o["shapes"].as_str() == Some(ENGRAVE_SHAPES[0]) || has_line(o)));
        let open = if wants_lines { open_paths(data).map_err(|e| format!("sketch {name}: {e}"))? } else { Vec::new() };
        let mut ps = match parts(data) {
            Ok(ps) => ps,
            Err(_) if !open.is_empty() => Vec::new(), // a sketch of lines only
            Err(e) => return Err(format!("sketch {name}: {e}")),
        };
        // a panel laid flat from a body: its slots and recesses are cut to fit the sheet
        if let Some(modelled) = data["part"]["thickness"].as_f64() {
            let resized = fit(&mut ps, modelled, thickness, stock["fit_clearance"].as_f64().unwrap_or(0.1));
            let body = data["part"]["body"].as_str().unwrap_or(&name);
            let said = format!("{body} is modelled {} mm thick and the stock is {} mm: its slots, recesses and notches {} mm wide are cut to take the stock's thickness", plain(modelled), plain(thickness), plain(modelled));
            if resized > 0 && (modelled - thickness).abs() > 0.05 && !fit_notes.contains(&said) {
                fit_notes.push(said);
            }
        }
        // a sketch that only bounds a relief is not something to cut: the model is
        let cut = ops_json.iter().any(|o| o["sketch"].as_str() == Some(&name));
        for b in ps.iter().filter_map(|p| p.outer.extents()).chain(open.iter().filter_map(|l| l.extents())).filter(|_| cut) {
            bounds = [bounds[0].min(b.min_x), bounds[1].min(b.min_y), bounds[2].max(b.max_x), bounds[3].max(b.max_y)];
        }
        for o in ops_json.iter().filter(|o| o["shapes"].as_str() == Some(PICKED) && o["sketch"].as_str() == Some(&name)) {
            let picks = o["picked"].as_array().map(Vec::as_slice).unwrap_or_default();
            // a pocket and a drilling cut the inside of whatever is picked
            let as_holes = ["pocket", "drill"].contains(&o["type"].as_str().unwrap_or(""));
            let got = sketch::picked(data, picks, as_holes).map_err(|e| format!("{}: sketch {name}: {e}", o["name"].as_str().unwrap_or("operation")))?;
            parsed.insert(picked_key(o), got.outlines);
            if let Some(first) = got.inside.first() {
                // the shapes picked inside others, as the holes of a part of their own
                parsed.insert(picked_key(o) + PICKED_INSIDE, vec![Part { outer: first.pline.clone(), holes: got.inside }]);
            }
            lines.insert(picked_key(o), got.lines);
        }
        parsed.insert(name.clone(), ps);
        lines.insert(name, open);
    }

    // An inlay's plug is cut from a board of its own, mirrored: it cannot share a program with the pocket.
    if ops_json.iter().any(is_plug) {
        if let Some(other) = ops_json.iter().find(|o| !is_plug(o) && o["type"].as_str() != Some("facing")) {
            return Err(format!(
                "{}: an inlay's plug is cut from its own board, so it cannot be in one job with {}. Keep the plug in a copy of the design (Save As) with only plug and facing operations",
                ops_json.iter().find(|o| is_plug(o)).and_then(|o| o["name"].as_str()).unwrap_or("plug"),
                other["name"].as_str().unwrap_or("other operations")
            ));
        }
        // the plug's border counts as part of the drawing
        for o in ops_json.iter().filter(|o| is_plug(o)) {
            let found = targets_of(&parsed, o);
            if let Some(b) = plug_border(&found, o["margin"].as_f64().unwrap_or(10.0)) {
                bounds = [bounds[0].min(b[0]), bounds[1].min(b[1]), bounds[2].max(b[2]), bounds[3].max(b[3])];
            }
        }
    }
    // a model to carve counts as part of the drawing
    for o in ops_json.iter().filter(|o| o["type"].as_str() == Some("relief")) {
        let body = o["body"].as_str().unwrap_or("");
        let b = extents.get(body).ok_or_else(|| {
            let name = o["name"].as_str().unwrap_or("relief");
            if body.is_empty() { format!("{name}: the design has no body to carve") } else { format!("{name}: the design has no body named {body}") }
        })?;
        bounds = [bounds[0].min(b[0]), bounds[1].min(b[1]), bounds[2].max(b[3]), bounds[3].max(b[4])];
    }
    let drawing = (bounds[0] <= bounds[2]).then_some(bounds);
    let model_top = extents.values().map(|b| b[5]).fold(f64::NEG_INFINITY, f64::max);
    let model_top = if model_top.is_finite() { model_top } else { 0.0 };
    Ok(Laid { parsed, lines, drawing, model_top, fit_notes })
}

/// The name of the body, and of its step in the timeline, that shows the stock in the design.
pub const STOCK_BODY: &str = "CAM stock";

/// Whether the design shows the stock as a body; None until a Stock form has said.
pub fn shows_stock(job: &Value) -> Option<bool> {
    job["stock"]["show_stock"].as_bool()
}

/// The name of the small cone that stands on the stock's body with its tip at the program's X0 Y0.
pub const ZERO_MARK: &str = "CAM zero";

/// The stock as a box in the design, before anything is cut from it.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    /// The lowest x, y and z.
    pub corner: [f64; 3],
    pub size: [f64; 3],
    /// The program's X0 Y0, on the board's top.
    pub zero: [f64; 3],
}

/// The extents of everything drawn in a sketch: min x, min y, max x, max y.
pub fn sketch_extents(data: &Value) -> Option<[f64; 4]> {
    let shapes = parts(data).unwrap_or_default();
    let open = open_paths(data).unwrap_or_default();
    shapes
        .iter()
        .filter_map(|p| p.outer.extents())
        .chain(open.iter().filter_map(|l| l.extents()))
        .map(|b| [b.min_x, b.min_y, b.max_x, b.max_y])
        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

/// Where the stock lies, as the build places it. `uncut` is what stands for the drawing while the
/// job has no operations. None when nothing says how big the stock is yet.
pub fn board(job: &Value, sketches: &HashMap<String, Value>, extents: &HashMap<String, [f64; 6]>, uncut: Option<[f64; 4]>) -> Result<Option<Board>, String> {
    let job = normalise(job);
    let laid = lay(&job, sketches, extents)?;
    let stock = &job["stock"];
    let none = job["ops"].as_array().map_or(true, Vec::is_empty);
    let drawing = laid.drawing.or(uncut.filter(|_| none));
    let sized = ["length", "width"].iter().all(|k| stock[*k].as_f64().unwrap_or(0.0) > 0.0);
    if !sized && drawing.is_none() {
        return Ok(None);
    }
    let d = datum(stock, drawing)?;
    let ([x0, y0, x1, y1], top) = (d.stock, laid.model_top);
    let thickness = stock["thickness"].as_f64().unwrap_or(18.0);
    // a drawing of one straight line has no width to make a board of
    Ok((x1 - x0 > 0.01 && y1 - y0 > 0.01).then(|| Board { corner: [x0, y0, top - thickness], size: [x1 - x0, y1 - y0, thickness], zero: [d.origin[0], d.origin[1], top] }))
}

/// `build` for a job that carves models: `bodies` maps each name of `bodies_needed` to
/// that body as triangles.
pub fn build_with(job: &Value, sketches: &HashMap<String, Value>, bodies: &HashMap<String, Mesh>, title: &str) -> Result<Built, String> {
    let mut job = normalise(job);
    let full_thickness = job["stock"]["thickness"].as_f64().unwrap_or(18.0);
    let side = job["stock"]["cut_side"].as_str().map(String::from);
    let bottom = side.as_deref() == Some(FACES[1]);
    if bottom {
        // what facing took off the top is gone from the board turned over
        let faced_top: f64 = job["ops"]
            .as_array()
            .map(|ops| ops.iter().filter(|o| o["type"] == "facing" && o["face"].as_str().unwrap_or(FACES[0]) == FACES[0]).map(|o| o["depth"].as_f64().unwrap_or(0.0)).sum())
            .unwrap_or(0.0);
        job["stock"]["thickness"] = json!(full_thickness - faced_top);
    }
    let job = job;
    let stock = &job["stock"];
    let thickness = stock["thickness"].as_f64().unwrap_or(18.0);
    let overcut = stock["overcut"].as_f64().unwrap_or(0.3);
    let safe_z = stock["safe_z"].as_f64().unwrap_or(10.0);
    let ops_json = job["ops"].as_array().cloned().unwrap_or_default();
    if ops_json.is_empty() {
        return Err("the job has no operations yet; add a profile, pocket or drill".into());
    }

    let extents = bodies.iter().map(|(k, m)| (k.clone(), m.bounds())).collect();
    let Laid { mut parsed, mut lines, drawing, model_top, fit_notes } = lay(&job, sketches, &extents)?;
    let datum = datum(stock, drawing)?;

    // A job cut from both sides: each side is built on its own, from the whole job so that the
    // stock lies the same for both. The bottom's drawing and models are seen in a mirror: the
    // board is turned over about the stock's middle.
    let two = two_sided(&job);
    let along_y = stock["flip"].as_str() != Some(FLIPS[1]);
    let r = datum.stock;
    let centre = if along_y { (r[0] + r[2]) / 2.0 } else { (r[1] + r[3]) / 2.0 };
    let under = bottom.then_some(Underside { along_y, centre, bottom_z: model_top - full_thickness });
    let pin_tool = stock["pin_tool"].as_i64().unwrap_or(0);
    let pin_depth = stock["pin_depth"].as_f64().unwrap_or(10.0);
    let mut ops_json = ops_json;
    if let Some(side) = &side {
        ops_json.retain(|o| o["face"].as_str().unwrap_or(FACES[0]) == side);
    }
    let mut pins: Option<(f64, [[f64; 2]; 2])> = None;
    if two {
        if !datum.sized {
            return Err("a job cut from both sides needs the stock's length and width in Stock: the board's edges, or alignment pins between them, are what line up its two sides".into());
        }
        if pin_tool == 0 && stock["origin"].as_str().unwrap_or(ORIGINS[0]) == ORIGINS[0] {
            return Err("a job cut from both sides needs X0 Y0 at a corner or the centre of the stock, to be found again on the board turned over; or alignment pins (Stock: Alignment pins tool)".into());
        }
        if pin_tool > 0 {
            let t = job["tools"].as_array().and_then(|ts| ts.iter().find(|t| t["number"].as_i64() == Some(pin_tool)));
            let t = t.ok_or_else(|| format!("alignment pins: there is no tool {pin_tool}"))?;
            if t["kind"].as_str().unwrap_or("end mill") != "end mill" || is_ball(t) || corner_of(t) > 0.0 {
                return Err(format!("alignment pins: tool {pin_tool} is not an end mill; the holes are drilled with an end mill as wide as the dowels"));
            }
            let d = t["diameter"].as_f64().unwrap_or(6.0);
            // on the line the board turns over about, one each side of the drawing
            let dr = drawing.unwrap_or([(r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0, (r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0]);
            let (lo, hi, d_lo, d_hi) = if along_y { (r[1], r[3], dr[1], dr[3]) } else { (r[0], r[2], dr[0], dr[2]) };
            let need = d + 6.0;
            if d_lo - lo < need - 1e-9 || hi - d_hi < need - 1e-9 {
                return Err(format!(
                    "there is no room for the alignment pins: they go on the line the board turns over about, between the drawing and the stock's {} edges, and need {} mm there; the drawing leaves {} and {} mm. Make the stock {}, or turn the board over the other way",
                    if along_y { "front and back" } else { "left and right" },
                    plain(need),
                    plain(((d_lo - lo) * 10.0).round() / 10.0),
                    plain(((hi - d_hi) * 10.0).round() / 10.0),
                    if along_y { "wider (Y)" } else { "longer (X)" }
                ));
            }
            let at = [(lo + d_lo) / 2.0, (hi + d_hi) / 2.0];
            let pts = at.map(|a| if along_y { [centre, a] } else { [a, centre] });
            if !bottom {
                let mut outer = Polyline::new_closed();
                for p in [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]] {
                    outer.add(p[0], p[1], 0.0);
                }
                let holes = pts.iter().map(|p| Hole { pline: circle_loop(*p, d), circle: Some((*p, d)), islands: Vec::new(), label: "alignment pin".into(), grow: 0.0 }).collect();
                parsed.insert(PINS.to_string(), vec![Part { outer, holes }]);
                ops_json.insert(0, json!({"type": "drill", "name": "alignment pins", "sketch": PINS, "shapes": "round holes", "diameter": 0.0, "tool": pin_tool, "through": true, "depth": 0.0, "face": FACES[0], "pins": true}));
            }
            pins = Some((d, pts));
        }
    }
    let unflipped = bodies;
    let flipped: HashMap<String, Mesh>;
    let bodies = match under {
        Some(u) => {
            let m = |p: [f64; 2]| u.mirror(p);
            for ps in parsed.values_mut() {
                *ps = ps.iter().map(|p| mirrored_part(p, &m)).collect();
            }
            for ls in lines.values_mut() {
                *ls = ls.iter().map(|l| mirrored(l, &m)).collect();
            }
            // only the models this side carves
            let wanted: Vec<&str> = ops_json.iter().filter(|o| o["type"] == "relief").map(|o| o["body"].as_str().unwrap_or("")).collect();
            flipped = bodies
                .iter()
                .filter(|(k, _)| wanted.contains(&k.as_str()))
                .map(|(k, mesh)| {
                    let positions = mesh.positions.iter().map(|p| { let q = u.mirror([p[0], p[1]]); [q[0], q[1], -p[2]] }).collect();
                    (k.clone(), Mesh { positions, triangles: mesh.triangles.clone(), tolerance: mesh.tolerance })
                })
                .collect();
            &flipped
        }
        None => bodies,
    };
    let (mut ops, mut warnings, mut widest) = (Vec::new(), fit_notes, 0.0f64);
    // how far facing has lowered the top of the stock so far, and that figure before each built operation
    let (mut faced, mut faced_before) = (0.0f64, Vec::new());
    // a preview works one operation out, where the whole job puts it
    let only = stock["only"].as_str();
    for o in ops_json.iter().filter(|o| only.map_or(true, |id| o["id"].as_str() == Some(id))) {
        go_on()?;
        let kind = o["type"].as_str().unwrap_or("");
        // what is left of the stock under the faced surface
        let thickness = thickness - faced;
        let name = o["name"].as_str().unwrap_or("operation").to_string();
        let number = o["tool"].as_i64().unwrap_or(1);
        let find_tool = |n: i64| {
            job["tools"].as_array().and_then(|ts| ts.iter().find(|t| t["number"].as_i64() == Some(n))).ok_or_else(|| format!("{name}: there is no tool {n}"))
        };
        let spec = |t: &Value| ToolSpec {
            number: t["number"].as_i64().unwrap_or(1),
            name: t["name"].as_str().unwrap_or("tool").to_string(),
            diameter: t["diameter"].as_f64().unwrap_or(6.0),
            rpm: t["rpm"].as_i64().unwrap_or(18000),
            feed: t["feed"].as_f64().unwrap_or(2500.0),
            plunge: t["plunge"].as_f64().unwrap_or(1500.0),
            v_angle: (t["kind"].as_str() == Some("v-bit")).then(|| t["angle"].as_f64().unwrap_or(60.0)),
            ball: is_ball(t),
            taper: taper_of(t),
            corner: corner_of(t),
            round: round_of(t),
        };
        if let Some(why) = misfit(o, &job) {
            return Err(format!("{name}: {why}"));
        }
        let t = find_tool(number)?;
        let f = |k: &str, d: f64| t[k].as_f64().unwrap_or(d);
        let dia = f("diameter", 6.0);
        let stepdown = f("stepdown", 3.0);
        let tool = spec(t);
        widest = widest.max(dia);
        // an end mill to clear the flat middle of shapes too wide to V-carve
        let clearer = match o["clear_tool"].as_i64().unwrap_or(0) {
            0 => None,
            n => {
                let c = find_tool(n)?;
                if c["kind"].as_str() == Some("v-bit") {
                    return Err(format!("{name}: tool {n} is a V-bit; flat clearing needs an end mill"));
                }
                widest = widest.max(c["diameter"].as_f64().unwrap_or(6.0));
                Some(c)
            }
        };
        let mut clearing: Vec<Segment> = Vec::new();
        // a thinner end mill for what a pocket's tool leaves in corners and narrow places
        let rester = match o["rest_tool"].as_i64().unwrap_or(0) {
            0 => None,
            n => {
                let c = find_tool(n)?;
                let thin = c["diameter"].as_f64().unwrap_or(6.0);
                // a pocket's own tool, or the flat clearing tool of a carving
                let (before, before_d) = match (kind, clearer) {
                    ("pocket", _) => (number, dia),
                    (_, Some(cl)) => (cl["number"].as_i64().unwrap_or(0), cl["diameter"].as_f64().unwrap_or(6.0)),
                    _ => return Err(format!("{name}: a rest tool needs a flat clearing tool to follow")),
                };
                if c["kind"].as_str() == Some("v-bit") || thin > before_d - 0.1 {
                    return Err(format!("{name}: the rest tool, tool {n}, must be an end mill thinner than tool {before}"));
                }
                Some(c)
            }
        };
        let (mut resting, mut rest_places): (Vec<Segment>, usize) = (Vec::new(), 0);
        let through = o["through"].as_bool().unwrap_or(false);
        let plug = is_plug(o);
        // the alignment pins' holes go through the board into the spoilboard
        let pin_holes = o["pins"].as_bool() == Some(true);
        let depth = if pin_holes {
            thickness + pin_depth
        } else if through {
            thickness + overcut
        } else if plug {
            o["plug_start"].as_f64().unwrap_or(0.0) + o["plug_flat"].as_f64().unwrap_or(2.5)
        } else if kind == "chamfer" {
            chamfer_cut(o, t).2
        } else {
            o["depth"].as_f64().unwrap_or(1.0)
        };
        let own_start = if kind == "inlay" { 0.0 } else { o["start"].as_f64().unwrap_or(0.0) };
        if (!pin_holes && depth > thickness + overcut + 1e-9) || (kind == "vcarve" && faced > 0.0 && own_start + depth > thickness + 1e-9) {
            return Err(format!(
                "{name}: depth {} mm is more than the {} mm stock{}",
                plain(own_start + depth),
                plain(thickness),
                if faced > 0.0 { format!(" left after facing {} mm off", plain(faced)) } else { String::new() }
            ));
        }
        let sketch = o["sketch"].as_str().unwrap_or_default();
        let shapes = o["shapes"].as_str().unwrap_or("outlines");
        let along_lines = shapes == ENGRAVE_SHAPES[0];
        let found = targets_of(&parsed, o);
        // the lines to run along: all that close no shape, or those picked
        let open = if along_lines { lines.get(sketch) } else { lines.get(&picked_key(o)).filter(|_| shapes == PICKED) };
        let open = open.map(Vec::as_slice).unwrap_or_default();
        if found.is_empty() && open.is_empty() && !NO_SKETCH.contains(&kind) {
            return Err(format!("{name}: sketch {sketch} has no {shapes} to cut"));
        }
        let is_v = t["kind"].as_str() == Some("v-bit");
        let rounds = kind == "chamfer" && round_of(t) > 0.0;
        if kind != "engrave" && !rounds && (kind == "vcarve" || kind == "chamfer" || kind == "inlay") != is_v {
            return Err(format!("{name}: tool {number} is the wrong type of tool for this operation"));
        }
        let mut segments: Vec<Segment> = Vec::new();
        if kind == "chamfer" && chamfer_cut(o, t).0 + chamfer_cut(o, t).1 > dia / 2.0 + 1e-9 {
            return Err(format!("{name}: the chamfer is wider than the {dia} mm bit can cut"));
        }
        for l in open {
            segments.push(open_line(l, depth, stepdown).map_err(|e| format!("{name}: {e}"))?);
        }
        // a relief's roughing: its cuts, its tool, and what to say of the whole carving
        let (mut roughing, mut rougher, mut carved): (Vec<Segment>, Option<&Value>, String) = (Vec::new(), None, String::new());
        let mut kept = String::new();
        if kind == "relief" {
            if is_v {
                return Err(format!("{name}: tool {number} is a V-bit; a relief is carved with a ball nose, or an end mill"));
            }
            let mesh = bodies.get(o["body"].as_str().unwrap_or("")).ok_or_else(|| format!("{name}: the design has no body to carve"))?;
            let b = mesh.bounds();
            let rt = match o["rough_tool"].as_i64().unwrap_or(0) {
                0 => t,
                n => {
                    let c = find_tool(n)?;
                    if c["kind"].as_str() == Some("v-bit") {
                        return Err(format!("{name}: tool {n} is a V-bit; roughing needs an end mill or a ball nose"));
                    }
                    widest = widest.max(c["diameter"].as_f64().unwrap_or(6.0));
                    c
                }
            };
            let cut_of = |t: &Value, stepover: f64| Cut {
                diameter: t["diameter"].as_f64().unwrap_or(6.0),
                ball: is_ball(t),
                taper: taper_of(t),
                stepover,
                stepdown: t["stepdown"].as_f64().unwrap_or(2.0),
            };
            let (finish, rough) = (cut_of(t, o["stepover"].as_f64().unwrap_or(0.1)), cut_of(rt, rt["stepover"].as_f64().unwrap_or(0.4)));
            // On a board bigger than the model, with no boundary drawn, the carving takes in a
            // margin round the model, a tool's width and a little more, so that both tools reach the
            // floor beside it and leave it standing on a flat floor; both stop at the margin's edge.
            // (Carved to the model's own extents, its corners were sunk into the waste, with wood
            // left standing between them, and the roughing tool's wider edge stepped past the finish.)
            // Where the board's edge is nearer than that, the carving goes to the edge, and the tools past it.
            let boundary = o["boundary"].as_str().unwrap_or("");
            let clear = finish.diameter.max(rough.diameter) + 1.0;
            let mut area = [b[0], b[1], b[3], b[4]];
            let mut margin: Option<[f64; 4]> = None;
            if boundary.is_empty() && datum.sized {
                let s = datum.stock;
                let mut line = [f64::MIN; 4];
                for k in 0..4 {
                    // (sides 0 and 1 are the low ones, 2 and 3 the high)
                    let out = if k < 2 { -1.0 } else { 1.0 };
                    let model = [b[0], b[1], b[3], b[4]][k];
                    if (s[k] - model) * out > clear + 1e-6 {
                        area[k] = model + out * clear;
                        line[k] = area[k];
                        margin = Some([0.0; 4]);
                    } else {
                        area[k] = if out < 0.0 { s[k].min(model) } else { s[k].max(model) };
                        line[k] = model + out * 1000.0;
                    }
                }
                margin = margin.map(|_| line);
            }
            // The grid: 0.1 mm, coarser for a large model, and coarser again while the working-out
            // (tool positions times the grid points under the tool) would be too long for the app's time limit.
            let b = [area[0], area[1], b[2], area[2], area[3], b[5]];
            let mut cell = cell_for(b[3] - b[0], b[4] - b[1], 1_200_000);
            let work = |cell: f64| -> f64 {
                // (a tapered tool's work depends on the surface: see `fit_grid`)
                [finish, rough].iter().filter(|c| c.taper.is_none()).map(|c| {
                    let passes_apart = (c.stepover * c.diameter / cell).round().max(1.0);
                    (b[3] - b[0]) * (b[4] - b[1]) / (cell * cell) / passes_apart * std::f64::consts::PI * (c.diameter / 2.0 / cell).powi(2)
                }).sum()
            };
            while work(cell) > 2.5e8 && cell < 1.0 {
                cell = ((cell * 1.1) * 100.0).ceil() / 100.0;
            }
            // Turned over, the model lies as it did: its top at the board's top, so its bottom,
            // now its highest point, as far under the bottom face as the stock is thicker than it.
            let above = if under.is_some() {
                let high = b[5] - b[2];
                if high > thickness + 1e-6 {
                    return Err(format!(
                        "{name}: the model is {} mm high and the stock {} mm: to carve it from both sides the whole model must fit in the stock",
                        plain((high * 100.0).round() / 100.0),
                        plain(thickness)
                    ));
                }
                thickness - high
            } else {
                0.0
            };
            let m = height_map_over(mesh, cell, o["depth"].as_f64().unwrap_or(0.0), above, area).map_err(|e| format!("{name}: {e}"))?;
            let m = fit_grid(mesh, m, &[finish, rough], above, area).map_err(|e| format!("{name}: {e}"))?;
            cell = m.cell;
            // Carved from both sides, the two floors round the model must leave wood between
            // them, or the model comes loose while the bottom is cut; a thick web is work to sand off.
            let top_carving = job["ops"].as_array().and_then(|ops| {
                ops.iter().find(|t| t["type"] == "relief" && t["face"].as_str().unwrap_or(FACES[0]) == FACES[0] && t["body"] == o["body"])
            });
            if let (Some(_), Some(t), Some(whole)) = (under, top_carving, unflipped.get(o["body"].as_str().unwrap_or(""))) {
                if let Ok(top_map) = height_map(whole, 1.0, t["depth"].as_f64().unwrap_or(0.0), 0.0) {
                    let (from_top, from_bottom) = (-top_map.floor, -m.floor);
                    let web = thickness - from_top - from_bottom;
                    let set = plain(((thickness - from_top - 1.0) * 10.0).floor() / 10.0);
                    if web < 0.3 {
                        warnings.push(format!(
                            "{name}: the two sides meet, with {} mm of wood between their floors: the model comes loose while the bottom is cut. The top is carved {} mm deep (down to the model's widest point, or its Deepest cut) and this {} mm, in {} mm of stock; set this operation's Deepest cut to {set} mm to leave a 1 mm web",
                            plain((web.max(0.0) * 100.0).round() / 100.0), plain((from_top * 100.0).round() / 100.0), plain((from_bottom * 100.0).round() / 100.0), plain(thickness)
                        ));
                    } else if web > 3.0 + 1e-6 {
                        warnings.push(format!(
                            "{name}: a web {} mm thick is left round the model, between the two sides' floors (the top is carved {} mm deep, down to the model's widest point or its Deepest cut); set this operation's Deepest cut to {set} mm to leave 1 mm",
                            plain((web * 10.0).round() / 10.0), plain((from_top * 100.0).round() / 100.0)
                        ));
                    }
                }
            }
            if -m.floor > thickness + 1e-9 {
                return Err(format!(
                    "{name}: the model's surface goes {} mm down from its highest point, more than the {} mm stock; set Deepest cut, or use thicker stock",
                    plain((-m.floor * 100.0).round() / 100.0),
                    plain(thickness)
                ));
            }
            let allowance = o["allowance"].as_f64().unwrap_or(0.5);
            let (fc, rc) = (Cutter::new(&finish, &m), Cutter::new(&rough, &m));
            // A boundary: the closed shapes of a sketch, a shape inside a shape being a hole in it.
            // The finishing tool's edge stops at the line, or its centre does; the roughing tool's
            // edge goes no further than the finishing tool's.
            let on_line = o["boundary_edge"].as_str() == Some(BOUNDARY_EDGES[1]);
            let masks = if let Some(l) = margin.filter(|_| boundary.is_empty()) {
                // the margin's edge, kept to as a boundary is, inside the line
                let rect = |inset: f64| -> Ring {
                    let (x0, y0, x1, y1) = (l[0] + inset, l[1] + inset, l[2] - inset, l[3] - inset);
                    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]
                };
                let (fr, rr) = (finish.reach(-m.floor), rough.reach(-m.floor));
                Some((allowed(&m, &[rect(0.0)], fr), allowed(&m, &[rect(0.0)], rr), vec![rect(fr)], vec![rect(rr)], 1.0))
            } else if boundary.is_empty() {
                None
            } else {
                let ps = parsed.get(boundary).filter(|ps| !ps.is_empty()).ok_or_else(|| format!("{name}: sketch {boundary} has no closed shape to keep the carving to"))?;
                // every loop, and whether the kept side of it is its inside
                let mut loops: Vec<(&Polyline<f64>, bool)> = Vec::new();
                for part in ps {
                    loops.push((&part.outer, true));
                    for h in &part.holes {
                        loops.push((&h.pline, false));
                        loops.extend(h.islands.iter().map(|i| (i, true)));
                    }
                }
                // The sketch may be drawn on the model's top or any plane level with it: its
                // points are taken to the model's X and Y.
                let plane = &sketches.get(boundary).map(|s| &s["world_plane"]).unwrap_or(&Value::Null);
                let axis = |key: &str, default: [f64; 3]| -> [f64; 3] {
                    let v: Vec<f64> = plane[key].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                    if v.len() == 3 { [v[0], v[1], v[2]] } else { default }
                };
                let (origin, xd, yd) = (axis("origin", [0.0; 3]), axis("x_dir", [1.0, 0.0, 0.0]), axis("y_dir", [0.0, 1.0, 0.0]));
                if xd[2].abs() > 1e-6 || yd[2].abs() > 1e-6 {
                    return Err(format!("{name}: sketch {boundary} is not drawn level (on the XY plane, the model's top, or a plane parallel to them), so it cannot bound a carving from above"));
                }
                // (on the bottom the sketch's shapes are mirrored already: back, placed, and mirrored again)
                let placed = |ring: Ring| -> Ring {
                    ring.iter()
                        .map(|p| {
                            let p = under.map_or(*p, |u| u.mirror(*p));
                            let w = [origin[0] + p[0] * xd[0] + p[1] * yd[0], origin[1] + p[0] * xd[1] + p[1] * yd[1]];
                            under.map_or(w, |u| u.mirror(w))
                        })
                        .collect()
                };
                let rings: Vec<Ring> = loops.iter().map(|(pl, _)| placed(ring_of(pl, true))).collect();
                // the line a tool's axis follows along the boundary's edge, `inset` to the kept side
                let edge = |inset: f64| -> Vec<Ring> {
                    if inset.abs() < 1e-9 {
                        return rings.clone();
                    }
                    loops.iter().flat_map(|(pl, inside)| offset_loops(pl, inset.abs(), *inside != (inset > 0.0))).filter(|pl| pl.vertex_count() > 1).map(|pl| placed(ring_of(&pl, true))).collect()
                };
                // how far the tools reach sideways: a tapered one no wider than its cone is at the model's floor
                let (fr, rr) = (finish.reach(-m.floor), rough.reach(-m.floor));
                let reach = if on_line { fr } else { 0.0 };
                let (fi, ri) = (fr - reach, rr - reach);
                // how much of the model lies inside the boundary, for the list of operations
                let share = within(&m, &rings).iter().filter(|k| **k).count() as f64 / (m.nx * m.ny) as f64;
                Some((allowed(&m, &rings, fi), allowed(&m, &rings, ri), edge(fi), edge(ri), share))
            };
            let keep = masks.as_ref().map(|(f, r, fe, re, _)| Keep { finish: f, rough: r, finish_edge: fe, rough_edge: re });
            let c = carve_with(&m, &finish, &rough, &fc, &rc, allowance, o["direction"].as_str() == Some(FACING_WAYS[1]), keep.as_ref()).map_err(|e| format!("{name}: {e}"))?;
            if let Some((.., share)) = masks.as_ref().filter(|_| !boundary.is_empty()) {
                if finish.taper.is_none() && rough.diameter > finish.diameter + 1e-9 {
                    // Where the finishing tool goes but the wider roughing tool cannot (corners and
                    // narrow parts of the boundary), the finishing tool meets wood at full height.
                    let bite = c.bite.unwrap_or(0.0);
                    if bite > finish.stepdown + allowance + 1e-6 {
                        warnings.push(format!(
                            "{name}: tool {} cannot rough everywhere inside the boundary (its corners, and narrow places between it and the model); the finishing tool cuts up to {} mm deep there in one pass, against its {} mm per pass. Rough with a thinner tool, or slow the finishing feed",
                            rt["number"].as_i64().unwrap_or(0),
                            plain((bite * 10.0).round() / 10.0),
                            plain(finish.stepdown)
                        ));
                    }
                }
                kept = format!(", kept to {boundary} ({}% of the model)", ((*share * 100.0).round() as i64).clamp(1, 100));
            }
            // A tapered tool's ball is thin: wood left standing over it in narrow valleys, where the
            // roughing tool does not fit, is what breaks one.
            if finish.taper.is_some() {
                let bite = c.bite.unwrap_or(if c.deepest > finish.stepdown { c.deepest } else { 0.0 });
                if bite > 1.5 * finish.tip_diameter() + allowance + 1e-6 {
                    warnings.push(format!(
                        "{name}: in places tool {number}, with its {} mm ball, cuts up to {} mm deep in one pass, because roughing with tool {} leaves that much there. Rough with a thinner tool, or slow the feed",
                        plain(finish.tip_diameter()),
                        plain((bite * 10.0).round() / 10.0),
                        rt["number"].as_i64().unwrap_or(0)
                    ));
                }
            }
            // the cuts are tried against the surface again as they will be written
            let into = gouge_with(&m, &fc, 0.0, &c.finish).max(gouge_with(&m, &rc, allowance, &c.rough));
            if into > 0.03 {
                return Err(format!("{name}: safety check: the tool would cut {into:.2} mm into the model"));
            }
            if !finish.ball {
                warnings.push(format!("{name}: a flat end mill leaves steps on a sloping surface; a ball nose follows it"));
            }
            if mesh.tolerance > 0.02 + 1e-9 {
                warnings.push(format!("{name}: the model's surface was read to within {} mm (finer is more than the plugin can read); the carving leaves up to that much extra on", plain(mesh.tolerance)));
            }
            if cell > 0.1 + 1e-9 {
                warnings.push(format!("{name}: to keep the working-out short for a model this size with these tools, its surface is followed on a {:.2} mm grid, not 0.1; slopes are left up to {:.2} mm proud for each mm they rise per mm", cell, 2.2 * cell));
            }
            carved = format!(
                "{} mm deep, passes {} mm apart{}{kept}",
                plain((c.deepest * 100.0).round() / 100.0),
                plain((c.pass * 100.0).round() / 100.0),
                if finish.ball { format!(", ridges about {:.3} mm", c.scallop) } else { String::new() }
            );
            segments = c.finish;
            roughing = c.rough;
            rougher = Some(rt);
        }
        if kind == "facing" {
            let along_y = o["direction"].as_str() == Some(FACING_WAYS[1]);
            segments = facing(datum.stock, dia, o["stepover"].as_f64().unwrap_or(0.5), depth, stepdown, along_y, o["outline"].as_bool().unwrap_or(true))
                .map_err(|e| format!("{name}: {e}"))?;
        }
        if kind == "inlay" {
            let angle = f("angle", 60.0);
            let slope = (angle.to_radians() / 2.0).tan();
            let (pocket_depth, s, g) = (o["depth"].as_f64().unwrap_or(5.0), o["plug_start"].as_f64().unwrap_or(4.0), o["plug_flat"].as_f64().unwrap_or(2.5));
            if depth * slope > dia / 2.0 + 1e-9 {
                return Err(format!("{name}: a {angle} degree bit cutting {} mm deep is {:.1} mm wide at the top; tool {number} is {dia} mm", plain(depth), 2.0 * depth * slope));
            }
            // what is carved: (outline, islands left standing)
            let ccw = |pl: &Polyline<f64>| {
                let mut pl = pl.clone();
                if pl.area() < 0.0 {
                    pl.invert_direction_mut();
                }
                pl
            };
            let mut regions: Vec<(Polyline<f64>, Vec<Polyline<f64>>)> = Vec::new();
            let border = plug_border(&found, o["margin"].as_f64().unwrap_or(10.0)).or(drawing).unwrap_or([0.0; 4]);
            if plug {
                // everything round the shapes inside a border, and the holes within the shapes
                let mut rect = Polyline::new_closed();
                for p in [[border[0], border[1]], [border[2], border[1]], [border[2], border[3]], [border[0], border[3]]] {
                    rect.add(p[0], p[1], 0.0);
                }
                let mut standing = Vec::new();
                for target in &found {
                    match target {
                        Target::Outline(part) => {
                            standing.push(ccw(&part.outer));
                            regions.extend(part.holes.iter().map(|h| (ccw(&h.pline), h.islands.iter().map(&ccw).collect())));
                        }
                        Target::Hole(h) => {
                            standing.push(ccw(&h.pline));
                            regions.extend(h.islands.iter().map(|i| (ccw(i), Vec::new())));
                        }
                    }
                }
                regions.insert(0, (rect, standing));
            } else {
                for target in &found {
                    regions.push(match target {
                        Target::Outline(part) => (ccw(&part.outer), part.holes.iter().map(|h| ccw(&h.pline)).collect()),
                        Target::Hole(h) => (ccw(&h.pline), h.islands.iter().map(&ccw).collect()),
                    });
                }
            }
            // the flat floor stands this far in from the drawn edge; within `band` of the floor's
            // edge the V-bit alone cuts low enough for the other part to seat
            let (max_r, band, start, what) = if plug { (g * slope, g * slope, s, "plug") } else { (pocket_depth * slope, (pocket_depth - s) * slope, 0.0, "pocket") };
            for (outer, islands) in &regions {
                go_on()?;
                let v = vcarve_from(outer, islands, angle, max_r, stepdown, 0.25, start).map_err(|e| format!("{name}: {e}"))?;
                if v.too_wide {
                    let c = clearer.ok_or_else(|| format!("{name}: the {what} has a flat floor the V-bit cannot clear; name a flat clearing tool (an end mill)"))?;
                    let cd = c["diameter"].as_f64().unwrap_or(6.0);
                    let fits = match pocket_inset(outer, islands, max_r, cd, c["stepover"].as_f64().unwrap_or(0.4), depth, c["stepdown"].as_f64().unwrap_or(3.0), 2.0 * cd) {
                        Ok(segs) => {
                            clearing.extend(segs);
                            true
                        }
                        Err(_) => false,
                    };
                    // a rest tool finishes the floor: what counts for seating is then what it leaves
                    let mut last_d = cd;
                    if let Some(rt) = rester {
                        let (rd, rso, rsd) = (rt["diameter"].as_f64().unwrap_or(3.0), rt["stepover"].as_f64().unwrap_or(0.4), rt["stepdown"].as_f64().unwrap_or(1.0));
                        last_d = rd;
                        if fits {
                            let (segs, places) = rest_inset(outer, islands, max_r, cd, rd, rso, depth, rsd, 2.0 * rd).map_err(|e| format!("{name}: {e}"))?;
                            resting.extend(segs);
                            rest_places += places;
                        } else if let Ok(segs) = pocket_inset(outer, islands, max_r, rd, rso, depth, rsd, 2.0 * rd) {
                            // a floor the clearing tool cannot enter at all is the rest tool's
                            resting.extend(segs);
                            rest_places += 1;
                        }
                    }
                    if left_standing(outer, islands, max_r, band, last_d / 2.0) > 0 {
                        return Err(format!(
                            "{name}: the {last_d} mm {} tool leaves wood standing in narrow places or sharp corners of the {what}'s floor, which would stop the inlay seating. A {} tool of {:.1} mm or less always clears enough{}; so does {}",
                            if rester.is_some() { "rest" } else { "clearing" },
                            if rester.is_some() { "rest" } else { "clearing" },
                            2.0 * band,
                            if rester.is_some() { "" } else { ", as does a rest tool that size after this one" },
                            if plug { "a larger plug flat depth" } else { "a larger gap between the pocket's depth and the plug's start depth" }
                        ));
                    }
                }
                segments.extend(v.segments);
            }
            if plug {
                // face down into the pocket: cut as the mirror image, left to right, within its border
                for m in segments.iter_mut().chain(clearing.iter_mut()).chain(resting.iter_mut()).flat_map(|s| s.moves.iter_mut()) {
                    m.x = border[0] + border[2] - m.x;
                }
            }
        }
        let found = if kind == "inlay" { Vec::new() } else { found };
        let (mut too_wide, mut too_small, mut fillets) = (false, false, false);
        let style = match o["corners"].as_str().unwrap_or("") {
            "dogbone" => Corners::Dogbone,
            "t-bone" => Corners::Tbone,
            _ => Corners::AsCut,
        };
        let (mut corners_found, mut corners_made) = (0usize, 0usize);
        for target in &found {
            go_on()?;
            match (o["type"].as_str().unwrap_or(""), target) {
                ("profile", _) => {
                    let (pl, is_outline) = match target {
                        Target::Outline(part) => (&part.outer, true),
                        Target::Hole(h) => (&h.pline, false),
                    };
                    let outside = match o["side"].as_str().unwrap_or("auto") {
                        "outside" => true,
                        "inside" => false,
                        _ => is_outline,
                    };
                    // a slot of a panel laid flat from a body is cut its fit clearance wider
                    let grow = match target {
                        Target::Hole(h) if !outside => h.grow,
                        _ => 0.0,
                    };
                    let tabs = Tabs {
                        count: o["tabs"].as_u64().unwrap_or(0) as usize,
                        width: o["tab_width"].as_f64().unwrap_or(8.0),
                        height: o["tab_height"].as_f64().unwrap_or(3.0),
                    };
                    if through && !outside && tabs.count == 0 {
                        warnings.push(format!("{name}: cutting through on the inside with no tabs frees a loose piece; a pocket is safer"));
                    }
                    let rel = reliefs(pl, !outside, dia / 2.0 - grow, style);
                    let (segs, made) = profile_relieved(pl, dia / 2.0 - grow, outside, dia, depth, stepdown, 3.0 * dia, Some(&tabs), &rel).map_err(|e| format!("{name}: {e}"))?;
                    corners_found += rel.len();
                    corners_made += made;
                    segments.extend(segs);
                }
                ("chamfer", _) | ("engrave", _) => {
                    let (pl, is_outline) = match target {
                        Target::Outline(part) => (&part.outer, true),
                        Target::Hole(h) => (&h.pline, false),
                    };
                    // a chamfer's tip runs a little off the edge, on the side away from the part;
                    // an engraving runs on the line itself
                    let (offset, outside) = if kind == "chamfer" {
                        let outside = match o["side"].as_str().unwrap_or("auto") {
                            "outside" => true,
                            "inside" => false,
                            _ => is_outline,
                        };
                        // in a drawn sharp corner a pocket's tool leaves a round one, and this bit's thinner tip goes further in
                        if rounds && !outside && !reliefs(pl, true, 1.0, Corners::Dogbone).is_empty() {
                            let why = format!("{name}: in the shape's sharp corners the roundover bit reaches further in than the tool that cut the pocket, and leaves a small ledge there. Draw the corners round, with at least that tool's radius");
                            if !warnings.contains(&why) {
                                warnings.push(why);
                            }
                        }
                        (chamfer_cut(o, t).1, outside)
                    } else {
                        (0.0, is_outline)
                    };
                    segments.extend(profile_at(pl, offset, outside, dia, depth, stepdown, 3.0 * dia.min(6.0), None).map_err(|e| format!("{name}: {e}"))?);
                }
                ("pocket", Target::Hole(h)) => {
                    // the wall is cut `grow` outside the line: the reliefs sit on that path
                    let wall = -h.grow - narrower(t, depth);
                    let mut rel = reliefs(&h.pline, true, dia / 2.0 - h.grow, style);
                    for i in &h.islands {
                        rel.extend(reliefs(i, false, dia / 2.0 - h.grow, style));
                    }
                    let (segs, made) = pocket_relieved(&h.pline, &h.islands, wall, dia, pocket_stepover(t, &h.pline, &h.islands), depth, stepdown, 2.0 * dia, &rel).map_err(|e| format!("{name}: {e}"))?;
                    corners_found += rel.len();
                    corners_made += made;
                    segments.extend(segs);
                    if let Some(c) = rester {
                        let cd = c["diameter"].as_f64().unwrap_or(3.0);
                        let (segs, places) = rest_inset(&h.pline, &h.islands, wall, dia, cd, pocket_stepover(c, &h.pline, &h.islands), depth, c["stepdown"].as_f64().unwrap_or(1.0), 2.0 * cd)
                            .map_err(|e| format!("{name}: {e}"))?;
                        resting.extend(segs);
                        rest_places += places;
                    }
                }
                ("vcarve", _) => {
                    if t["kind"].as_str() != Some("v-bit") {
                        return Err(format!("{name}: tool {number} is not a V-bit"));
                    }
                    let angle = f("angle", 60.0);
                    let max_r = (dia / 2.0).min(depth * (angle.to_radians() / 2.0).tan());
                    let islands: Vec<Polyline<f64>>;
                    let (outer, islands) = match target {
                        Target::Outline(part) => {
                            islands = part.holes.iter().map(|h| h.pline.clone()).collect();
                            (&part.outer, &islands)
                        }
                        Target::Hole(h) => (&h.pline, &h.islands),
                    };
                    let v = vcarve(outer, islands, angle, max_r, stepdown, 0.25).map_err(|e| format!("{name}: {e}"))?;
                    let mut cleared = false;
                    if let (true, Some(c)) = (v.too_wide, clearer) {
                        let cd = c["diameter"].as_f64().unwrap_or(6.0);
                        let floor = max_r / (angle.to_radians() / 2.0).tan();
                        match pocket_inset(outer, islands, max_r, cd, c["stepover"].as_f64().unwrap_or(0.4), floor, c["stepdown"].as_f64().unwrap_or(3.0), 2.0 * cd) {
                            Ok(segs) => {
                                clearing.extend(segs);
                                cleared = true;
                                if let Some(rt) = rester {
                                    let rd = rt["diameter"].as_f64().unwrap_or(3.0);
                                    let (segs, places) = rest_inset(outer, islands, max_r, cd, rd, rt["stepover"].as_f64().unwrap_or(0.4), floor, rt["stepdown"].as_f64().unwrap_or(1.0), 2.0 * rd)
                                        .map_err(|e| format!("{name}: {e}"))?;
                                    resting.extend(segs);
                                    rest_places += places;
                                }
                            }
                            Err(_) => {
                                // a middle the clearing tool cannot enter at all is the rest tool's, if it fits
                                let by_rest = rester.and_then(|rt| {
                                    let rd = rt["diameter"].as_f64().unwrap_or(3.0);
                                    pocket_inset(outer, islands, max_r, rd, rt["stepover"].as_f64().unwrap_or(0.4), floor, rt["stepdown"].as_f64().unwrap_or(1.0), 2.0 * rd).ok()
                                });
                                match by_rest {
                                    Some(segs) => {
                                        resting.extend(segs);
                                        rest_places += 1;
                                        cleared = true;
                                    }
                                    None if !too_small => {
                                        too_small = true;
                                        let (d, what) = match rester {
                                            Some(rt) => (rt["diameter"].as_f64().unwrap_or(3.0), "rest"),
                                            None => (cd, "clearing"),
                                        };
                                        warnings.push(format!("{name}: the {d} mm {what} tool does not fit in a shape's flat middle; that middle is left standing"));
                                    }
                                    None => {}
                                }
                            }
                        }
                    } else if v.too_wide && !too_wide {
                        too_wide = true;
                        warnings.push(format!(
                            "{name}: a shape is wider than the bit can carve ({:.1} mm at this depth); it is cut along its edge and its middle is left standing. Choose a flat bottom, or name a clearing tool, to clear it",
                            2.0 * max_r
                        ));
                    }
                    if cleared && !fillets {
                        fillets = true;
                        warnings.push(format!("{name}: the flat floor's corners keep a fillet the size of the {} tool", if rester.is_some() { "rest" } else { "clearing" }));
                    }
                    segments.extend(v.segments);
                }
                ("drill", Target::Hole(h)) => {
                    let (c, hole) = h.circle.ok_or_else(|| format!("{name}: only round holes can be drilled; a shape picked is not a circle"))?;
                    if dia > hole + 0.05 {
                        return Err(format!("{name}: the {dia} mm tool is bigger than the {hole:.2} mm hole"));
                    }
                    if (hole - dia).abs() > 0.25 {
                        warnings.push(format!("{name}: a hole drawn {hole:.2} mm will be drilled {dia} mm"));
                    }
                    segments.push(drill(c, depth, dia));
                }
                (kind, _) => return Err(format!("{name}: a {kind} cannot cut {shapes}")),
            }
        }
        let start = own_start;
        // everything is cut from the surface as it is by now: lower by what was faced off, and by the operation's own start
        let lower = start + faced;
        if lower > 0.0 {
            for m in segments.iter_mut().chain(clearing.iter_mut()).chain(resting.iter_mut()).chain(roughing.iter_mut()).flat_map(|s| s.moves.iter_mut()) {
                if m.z < 0.0 || (m.z == 0.0 && m.kind != Kind::Rapid) {
                    m.z -= lower;
                }
            }
        }
        if style != Corners::AsCut {
            let what = o["corners"].as_str().unwrap_or("");
            if corners_found == 0 {
                warnings.push(format!("{name}: no sharp inside corners between straight edges to give a {what}; cut as drawn"));
            } else if corners_made < corners_found {
                warnings.push(format!(
                    "{name}: {} of {corners_found} inside corners get no {what}: the tool does not fit into them",
                    corners_found - corners_made
                ));
            }
        }
        let detail = format!(
            "{}{}, {}{}",
            if start > 0.0 { format!("from {start} mm down: ") } else { String::new() },
            match o["type"].as_str().unwrap_or("") {
                "vcarve" => "V-carve",
                other => other,
            },
            if through {
                "through".to_string()
            } else if kind == "facing" {
                format!("{} mm off the top", plain(depth))
            } else if kind == "relief" {
                carved.clone()
            } else if rounds {
                format!("the edge rounded over, R{}", round_of(t))
            } else if kind == "chamfer" {
                format!("{} mm wide, {} mm deep", plain(o["width"].as_f64().unwrap_or(1.0)), plain(depth))
            } else if plug {
                format!("plug, mirrored, {} mm into the pocket, cut {} mm deep", plain(o["plug_start"].as_f64().unwrap_or(0.0)), plain(depth))
            } else if kind == "inlay" {
                format!("pocket, {} mm deep", plain(depth))
            } else {
                format!("{} {depth} mm", if o["type"].as_str() == Some("vcarve") { "at most" } else { "to" })
            },
            if corners_made > 0 {
                format!(", {corners_made} {} corners", o["corners"].as_str().unwrap_or(""))
            } else if kind == "pocket" && corner_of(t) > 0.0 {
                format!(", the floor rounded up to the wall, R{}", corner_of(t))
            } else {
                String::new()
            }
        );
        if let (Some(rt), false) = (rougher, roughing.is_empty()) {
            let allowance = o["allowance"].as_f64().unwrap_or(0.5);
            ops.push(Op { name: format!("{name}: roughing"), detail: format!("in depth levels, {} mm left on", plain(allowance)), tool: spec(rt), segments: roughing });
            faced_before.push(faced);
        }
        let flat_cleared = !clearing.is_empty();
        if let (Some(c), false) = (clearer, clearing.is_empty()) {
            // the flat middle first, so the V-bit's last cut leaves the edges clean
            let floor = clearing.iter().flat_map(|s| &s.moves).map(|m| -m.z).fold(0.0, f64::max);
            ops.push(Op { name: format!("{name}: flat clearing"), detail: format!("pocket, to {floor:.2} mm"), tool: spec(c), segments: clearing });
            faced_before.push(faced);
        }
        let carving = kind == "vcarve" || kind == "inlay";
        let rest_op = match rester {
            // a carving with nothing wide enough to need flat clearing has nothing for a rest tool either
            Some(_) if resting.is_empty() && carving && !flat_cleared => None,
            Some(c) if resting.is_empty() => {
                warnings.push(format!(
                    "{name}: tool {} reaches everything tool {} could, so the rest tool has nothing to cut and is left out",
                    if carving { o["clear_tool"].as_i64().unwrap_or(0) } else { number },
                    c["number"].as_i64().unwrap_or(0)
                ));
                None
            }
            Some(c) => {
                if carving && !flat_cleared {
                    warnings.push(format!(
                        "{name}: tool {}, the flat clearing tool, fits in none of the floors and is not used; the rest tool clears them alone",
                        o["clear_tool"].as_i64().unwrap_or(0)
                    ));
                }
                let floor = resting.iter().flat_map(|s| &s.moves).map(|m| -m.z).fold(0.0, f64::max);
                let places = format!("{rest_places} corner{0} or narrow place{0}", if rest_places == 1 { "" } else { "s" });
                let detail = if carving {
                    format!("what the flat clearing left of the floor in {places}, to {floor:.2} mm")
                } else {
                    format!("what the {} mm tool left in {places}, {}", plain(dia), if through { "through".to_string() } else { format!("to {depth} mm") })
                };
                Some(Op { name: format!("{name}: rest cuts"), detail, tool: spec(c), segments: resting })
            }
            None => None,
        };
        if carving {
            // the floor is finished before the V-bit, whose last cut leaves the edges clean
            if let Some(op) = rest_op {
                ops.push(op);
                faced_before.push(faced);
            }
            ops.push(Op { name, detail, tool, segments });
            faced_before.push(faced);
        } else {
            ops.push(Op { name, detail, tool, segments });
            faced_before.push(faced);
            if let Some(op) = rest_op {
                // after the pocket: each rest cut starts in space the pocket's tool has cleared
                ops.push(op);
                faced_before.push(faced);
            }
        }
        if kind == "facing" {
            faced += depth;
        }
    }
    let thickness = stock["thickness"].as_f64().unwrap_or(18.0);

    // a thin end mill fed like a thick one breaks: say so when a feed is well over the default for its size
    let mut fast: Vec<i64> = Vec::new();
    for op in &ops {
        let t = &op.tool;
        if t.v_angle.is_none() && !fast.contains(&t.number) && t.feed > default_feeds(t.taper.map_or(t.diameter, |p| 2.0 * p.tip)).0 * 1.2 {
            fast.push(t.number);
            let (what, usual) = match t.taper {
                Some(p) => (format!("tapered ball nose with a {} mm tip radius", p.tip), default_feeds(2.0 * p.tip).0),
                None => (format!("{} mm {}", t.diameter, if t.round > 0.0 { ROUNDOVER } else if t.corner > 0.0 { BOWL } else if t.ball { "ball nose" } else { "end mill" }), default_feeds(t.diameter).0),
            };
            warnings.push(format!("tool {}: a feed of {} mm/min is fast for a {what}; about {usual} is usual", t.number, t.feed));
        }
    }

    // a tool that comes back after another has been loaded costs a tool change that reordering saves
    let mut seen: Vec<i64> = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let n = op.tool.number;
        if seen.last() != Some(&n) {
            if seen.contains(&n) {
                // a pocket's rest cuts always follow it: the way to save that change is to put the pocket last
                let since = ops[..i].iter().rposition(|o| o.tool.number == n).map_or(0, |at| at + 1);
                if ops[since..i].iter().all(|o| o.name.ends_with(": rest cuts")) {
                    warnings.push(format!(
                        "tool {n} is loaded again after {}; where the order allows, making that pocket the last of tool {n}'s operations saves a tool change",
                        ops[since].name
                    ));
                } else {
                    warnings.push(format!("tool {n} is loaded more than once; move its operations together to save a tool change"));
                }
            }
            seen.push(n);
        }
    }

    // the machine: what can be said without knowing where the stock is clamped
    if let Some(t) = datum.travel {
        let (l, w) = (datum.stock[2] - datum.stock[0], datum.stock[3] - datum.stock[1]);
        if datum.sized && (l > t[0] + 1e-9 || w > t[1] + 1e-9) {
            warnings.push(format!("the stock ({} x {} mm) is bigger than the machine's working area ({} x {} mm)", plain(l), plain(w), plain(t[0]), plain(t[1])));
        }
        if thickness + safe_z > t[2] + 1e-9 {
            warnings.push(format!(
                "the stock ({} mm) and the safe height ({} mm) together need {} mm of Z; the machine has {} mm, less with a short bit",
                plain(thickness), plain(safe_z), plain(thickness + safe_z), plain(t[2])
            ));
        }
    }

    let arcs = stock["arcs"].as_bool().unwrap_or(true);
    let offset = [-datum.origin[0], -datum.origin[1], datum.top];
    let on_bed = datum.top > 0.0;
    let usual = !on_bed && stock["origin"].as_str().unwrap_or(ORIGINS[0]) == ORIGINS[0];
    let datum_text = if usual {
        DATUM.to_string()
    } else {
        format!(
            "X0 Y0 = {}. Z0 = {}. Units: mm",
            datum.origin_name,
            if on_bed { format!("machine bed, top of stock at Z{}", plain(datum.top)) } else { "top of stock".to_string() }
        )
    };
    let atc = stock["atc"].as_bool().unwrap_or(false);
    let mut notes: Vec<String> = Vec::new();
    // a board cut from both sides: what to do before each side
    let turn = two.then(|| {
        let over = if along_y { "its left edge going to the right" } else { "its front edge going to the back" };
        let (name, ending) = stem(stock["file"].as_str().unwrap_or("part.nc"));
        let pin_note = pins.map(|(d, _)| plain(d));
        if bottom {
            let onto = match &pin_note {
                Some(d) => format!(", onto {d} mm dowels in the alignment holes; X0 Y0 stays where it was"),
                None => format!("; zero X and Y again on {} as it now lies", datum.origin_name),
            };
            format!("Side 2 of 2, the bottom: turn the board over, {over}{onto}. {}", if on_bed { "Z0 stays on the machine bed" } else { "Zero Z on the new top" })
        } else {
            let first = match &pin_note {
                Some(d) => format!(" The alignment holes go {} mm into the spoilboard: leave the board's clamps where they are until they are drilled, and fit {d} mm dowels in them before turning it over.", plain(pin_depth)),
                None => " Mark the board's corners: X0 Y0 is found again on the stock's edges.".to_string(),
            };
            format!("Side 1 of 2, the top. Then turn the board over, {over}, and run {}{ending}.{first}", name.trim_end_matches("-top").to_string() + "-bottom")
        }
    });
    notes.extend(turn.iter().cloned());
    if atc {
        // what the person at the machine has to have right before pressing start
        notes.push(format!(
            "For a tool changer with a tool setter. Zero Z once, on the {}, with a tool the machine has measured",
            if on_bed { "machine bed" } else { "stock" }
        ));
        notes.push("Tool numbers are those of the controller's tool table:".to_string());
        let mut listed: Vec<i64> = Vec::new();
        for op in &ops {
            if !listed.contains(&op.tool.number) {
                listed.push(op.tool.number);
                let size = format!("{:.3}", op.tool.diameter);
                notes.push(format!("  T{} = {}, {} mm", op.tool.number, op.tool.name, size.trim_end_matches('0').trim_end_matches('.')));
            }
        }
    }
    notes.extend(warnings.iter().map(|w| format!("warning: {w}")));
    let setup = Setup { arcs, title: format!("Router CAM: {title}"), safe_z, notes, offset, datum: datum_text.clone(), atc };
    let mut program = measure(&ops, &setup);
    if program.bytes <= MAX_FILE {
        program = emit(&ops, &setup);
    }
    // a stock of a given size: a tool may hang over its edge but must still touch it;
    // a stock taken from the drawing: the cut round the outline lies a tool's width outside it
    let margin = if datum.sized { widest / 2.0 + 0.05 } else { widest + 1.0 };
    let [ox, oy] = datum.origin;
    let limits = Limits {
        safe_z,
        thickness,
        max_overcut: if pins.is_some() && !bottom { pin_depth.max(1.0) + 1e-6 } else { 1.0 },
        bounds: [datum.stock[0] - ox, datum.stock[1] - oy, datum.stock[2] - ox, datum.stock[3] - oy],
        margin,
        top: datum.top,
        travel: datum.travel,
    };
    let refuse = |problems: Vec<String>| -> String {
        let mut said = format!("the G-code failed its own safety check and was not written: {}", problems.join("; "));
        if let (true, Some(d)) = (datum.sized && problems.iter().any(|p| p.contains("outside the stock")), drawing) {
            said.push_str(&format!(
                ". The stock is {} x {} mm; the drawing is {} x {} mm",
                plain(datum.stock[2] - datum.stock[0]), plain(datum.stock[3] - datum.stock[1]), plain(d[2] - d[0]), plain(d[3] - d[1])
            ));
        }
        said
    };
    // (a program too long for one file is checked file by file)
    let problems = if program.text.is_empty() { Vec::new() } else { verify(&program.text, &limits) };
    if !problems.is_empty() {
        return Err(refuse(problems));
    }
    let mut span = NOWHERE;
    let file = stock["file"].as_str().unwrap_or("part.nc").to_string();
    // One file per tool: each run of operations with the same tool is a program of its
    // own, checked on its own, to be run after fitting that tool and zeroing Z.
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    go_on()?;
    for (i, op) in ops.iter().enumerate() {
        match runs.last_mut() {
            Some(r) if ops[r.start].tool.number == op.tool.number => r.end = i + 1,
            _ => runs.push(i..i + 1),
        }
    }
    let (mut files, mut file_tops) = (Vec::new(), Vec::new());
    if !atc && stock["split_tools"].as_bool().unwrap_or(true) && runs.len() > 1 {
        let (name, ending) = stem(&file);
        for (k, r) in runs.iter().enumerate() {
            let tool = &ops[r.start].tool;
            // Z is zeroed again for each file. On the stock, that is by now the surface earlier files
            // faced: this file's heights are measured from there, so the stock's first top is above its Z0.
            let lowered = if on_bed { 0.0 } else { faced_before[r.start] };
            let part = Setup {
                arcs,
                title: format!("Router CAM: {title}, file {} of {}: tool {} ({})", k + 1, runs.len(), tool.number, tool.name),
                safe_z,
                // the first file of a side says how the board lies for it
                notes: turn.iter().filter(|_| k == 0).cloned().chain(std::iter::once(format!(
                    "Fit this tool and zero Z on the {} before running",
                    if on_bed { "machine bed" } else if lowered > 0.0 { "faced surface" } else { "stock" }
                ))).collect(),
                offset: [offset[0], offset[1], offset[2] + lowered],
                datum: if lowered > 0.0 { format!("{} [the surface as faced, {} mm below the first top]", datum_text.trim_end_matches(". Units: mm"), plain(lowered)) + ". Units: mm" } else { datum_text.clone() },
                atc: false,
            };
            let within = Limits { top: limits.top + lowered, ..limits.clone() };
            for f in in_files(&ops[r.clone()], &part, &format!("{name}-{}-T{}", k + 1, tool.number), ending, &within, &mut span, &refuse, &mut warnings)? {
                files.push(f);
                file_tops.push(within.top);
            }
        }
        if !on_bed && file_tops.iter().any(|t| *t > limits.top) {
            warnings.push("after facing, zero Z on the faced surface for the files that follow: their heights are measured from it".to_string());
        }
    } else {
        let (name, ending) = stem(&file);
        for f in in_files(&ops, &setup, name, ending, &limits, &mut span, &refuse, &mut warnings)? {
            files.push(f);
            file_tops.push(limits.top);
        }
    }
    // The job cut out of a board, move by move with each tool's shape. A stock whose size was
    // not given is taken as the drawing and a tool's width round it.
    let board = if datum.sized { datum.stock } else { [datum.stock[0] - limits.margin, datum.stock[1] - limits.margin, datum.stock[2] + limits.margin, datum.stock[3] + limits.margin] };
    go_on()?;
    let simulated = crate::sim::simulate(&ops, board, thickness, 900_000);
    if let Some(c) = simulated.crashes.first() {
        return Err(format!(
            "the G-code failed its own safety check and was not written: simulation: in {}, a rapid move goes {:.2} mm into wood that nothing has cut yet, at X{:.2} Y{:.2}{}",
            c.op,
            c.into,
            c.at[0] - datum.origin[0],
            c.at[1] - datum.origin[1],
            if simulated.crashes.len() > 1 { format!(" (and in {} more places)", simulated.crashes.len() - 1) } else { String::new() }
        ));
    }
    let mut outlines = Vec::new();
    for ps in sketches_needed(&job).iter().filter_map(|n| parsed.get(n)) {
        for p in ps {
            outlines.push(ring_of(&p.outer, true));
            for h in &p.holes {
                outlines.push(ring_of(&h.pline, true));
                outlines.extend(h.islands.iter().map(|i| ring_of(i, true)));
            }
        }
    }
    let facts = vec![
        if usual && !datum.sized {
            format!("Stock {thickness} mm thick. Z0 is the top of the stock; X0 Y0 is the sketch's origin, marked in red.")
        } else {
            format!(
                "Stock {} x {} x {} mm{}. Z0 is the {}; X0 Y0 is {}, marked in red.",
                plain(datum.stock[2] - datum.stock[0]),
                plain(datum.stock[3] - datum.stock[1]),
                plain(thickness),
                if datum.sized { ", drawn in grey" } else { " (the drawing's size)" },
                if on_bed { "machine bed" } else { "top of the stock" },
                datum.origin_name
            )
        },
        format!(
            "{} operations, {:.1} m of cutting, about {:.0} min, {} tool change(s). The G-code passed its safety check.",
            ops.len(),
            program.cut_mm / 1000.0,
            program.minutes.ceil(),
            program.tool_changes
        ),
        format!("G-code: {}", files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>().join(", then ")),
    ];
    let picture = preview::svg(&preview::Scene {
        title: &file,
        ops: &ops,
        outlines: &outlines,
        thickness,
        facts: &facts,
        warnings: &warnings,
        origin: datum.origin,
        stock: datum.sized.then_some(datum.stock),
    });
    let path = crate::gcode::trace(&ops, safe_z, 0.03, MOST_DRAWN);
    Ok(Built { program, warnings, file, files, operations: ops.len(), picture, path, datum, limits, file_tops, simulated, model_top, underside: under, turn })
}

/// A short account of a built program for the panel.
pub fn summary(b: &Built) -> Map<String, Value> {
    let p = &b.program;
    let mut m = Map::new();
    m.insert("Operations".into(), json!(b.operations.to_string()));
    m.insert("Cutting".into(), json!(format!("{:.2} m", p.cut_mm / 1000.0)));
    m.insert("Estimated time".into(), json!(format!("{:.1} min", p.minutes)));
    m.insert("Tool changes".into(), json!(p.tool_changes.to_string()));
    m.insert("Lines".into(), json!(p.lines.to_string()));
    m.insert("G-code files".into(), json!(b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>().join(", ")));
    m.insert("Safety check".into(), json!("passed"));
    m.insert("Simulated".into(), json!(b.simulated_line()));
    m.insert("Warnings".into(), json!(if b.warnings.is_empty() { "none".to_string() } else { b.warnings.join("; ") }));
    m
}
