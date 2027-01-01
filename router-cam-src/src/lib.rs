//! The Router CAM panel: a job (stock, tools, operations) kept in the design,
//! shown in a docked panel, and written out as checked G-code.
//!
//! All the CAM is in the `router-cam-core` crate (`camjob`); this file is the
//! SolidCraft side: storage, the panel's data, forms and the file write.
#![cfg(target_arch = "wasm32")]

wit_bindgen::generate!({ path: "../router-cam-core/wit", world: "panel-dialog-plugin" });

use std::collections::HashMap;

use craft::plugin::types::{CommandFailure, Datum, FieldFailure, PluginError, Value as Cell};
use craft::plugin::ui::{
    self, ButtonSpec, Column, Declarations, DockZone, Layout, Node, PanelSpec, SelectionMode, Tab, TableSpec, UiEvent, Widget,
};
use craft::plugin::{commands, control, files, forms, user_storage};
use router_cam_core::camjob::{self, Built};
use router_cam_core::carveco::{Tree, View};
use router_cam_core::panel::{self, Panel};
use router_cam_core::sketch;
use router_cam_core::relief::{Mesh, PagesError};
use serde_json::{json, Value};

const PANEL: &str = "cam";
/// The panel that lists a CarveCo file's tools to pick from; shown when a file is listed.
const CARVECO: &str = "carveco";
/// User storage: the CarveCo panel's `View`, the file it lists and which groups are open.
const LISTED: &str = "carveco-listed";
/// The 3D sketch the tool's way is drawn in; drawn afresh each time.
const TOOLPATH: &str = "Toolpath";
/// How many strokes go to the host in one `sketch.paste_ink`.
const STROKES: usize = 4000;
/// The most triangles the app hands over in one reply.
const PAGE: usize = 16384;
/// The most triangles a model may have: what fits in the plugin's memory with room to work.
const MOST_TRIANGLES: usize = 1_500_000;
/// The most pages read of one body: a command may make 256 calls to the app in all.
const MOST_PAGES: usize = 200;
/// How far apart the sheets of a job of several are drawn by Show path, mm.
const SHEET_GAP: f64 = 100.0;
/// Cuts are drawn in orange, rapid moves thinner in blue: [r, g, b] and width in mm.
const CUT_INK: ([u8; 3], f64) = ([255, 138, 31], 0.3);
const RAPID_INK: ([u8; 3], f64) = ([77, 163, 255], 0.15);
/// The stock's edge, when its size is given, in grey; the program's X0 Y0 as a red corner.
const STOCK_INK: ([u8; 3], f64) = ([134, 142, 150], 0.25);
const ORIGIN_INK: ([u8; 3], f64) = ([201, 42, 42], 0.5);
/// The sketch and the bodies of a form's live preview; the app never keeps them.
const PREVIEW: &str = "CAM preview";
/// The most cuts a preview shows: each takes a call to the app, which allows 256 in all.
const MOST_WALLS: usize = 200;
const MANIFEST: &str = include_str!("../../router-cam/plugin.json");

struct Plugin;

fn invalid(field: &str, reason: impl ToString) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.to_string() })
}

fn run(command: &str, args: Value) -> Result<Value, PluginError> {
    let reply = commands::run(command, &args.to_string())?;
    serde_json::from_str(&reply).map_err(|e| invalid(command, e))
}

/// The key the tool library is kept under in the user's own settings, outside any design.
const LIBRARY: &str = "tools";

/// The user's saved tools; none when nothing is saved or it cannot be read.
fn library() -> Value {
    user_storage::get(LIBRARY).ok().flatten().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_else(|| json!([]))
}

/// A CarveCo tool database out of the G-code folder.
fn carveco_file(file: &str) -> Result<router_cam_core::tdb::Database, PluginError> {
    let bytes = files::read_file("gcode", file)
        .map_err(|_| invalid("file", format!("`{file}` could not be read: copy the .tdb file into the G-code folder, and allow the plugin to read that folder in Preferences, Plugins")))?;
    router_cam_core::tdb::parse(&bytes).map_err(|e| invalid("file", e))
}

/// Shows the CarveCo panel's tree, and keeps what it shows for the next press on it.
fn show_carveco(tree: &Tree, view: &View) -> Result<(), PluginError> {
    let mut cells = Vec::new();
    for (i, r) in tree.rows(view).into_iter().enumerate() {
        let mut put = |key: &str, value: Cell| cells.push(Datum { path: format!("/tools/{i}/{key}"), value });
        put("id", Cell::Text(r.id));
        put("indent", Cell::Integer(r.indent));
        put("name", Cell::Text(r.name));
        put("what", Cell::Text(r.what));
        put("note", Cell::Text(r.note));
    }
    ui::clear_data(CARVECO)?;
    ui::set_data(CARVECO, &cells)?;
    user_storage::set(LISTED, &view.to_json().to_string())
}

/// What the CarveCo panel shows, when a file has been listed.
fn carveco_view() -> Option<View> {
    user_storage::get(LISTED).ok().flatten().and_then(|t| serde_json::from_str(&t).ok()).and_then(|v| View::from_json(&v))
}

fn read_job() -> Result<Value, PluginError> {
    let doc = run("storage.get", json!({}))?["document"].take();
    // a design with no job yet starts with the user's saved tools
    Ok(if doc.is_null() { camjob::new_job(&library()) } else { camjob::normalise(&doc) })
}

/// Write the job into the design: one undo step, saved with it.
fn save(job: &Value) -> Result<(), PluginError> {
    run("storage.set", json!({"document": job})).map(|_| ())
}

fn sketch_names() -> Result<Vec<String>, PluginError> {
    let doc = run("document.inspect", json!({"measure": false, "sketches": false, "timeline": false, "bodies": false}))?;
    Ok(doc["sketches"].as_array().map(|a| a.iter().filter_map(|s| s["name"].as_str()).map(String::from).collect()).unwrap_or_default())
}

/// Toolpaths, G-code and its check for the job: one build for each sheet its parts from
/// bodies are cut from (one, unless the stock has a size and they need more of it).
fn build(job: &Value) -> Result<Result<Builds, String>, PluginError> {
    let mut sketches = HashMap::new();
    let mut sheets: Vec<Vec<String>> = Vec::new();
    let mut turned: Vec<String> = Vec::new();
    // a name that starts "body:" is a panel laid flat from a body, read below
    for name in camjob::sketches_needed(job).into_iter().filter(|n| !n.starts_with(camjob::PART)) {
        match commands::run("sketch.inspect", &json!({"sketch": name}).to_string()) {
            Ok(reply) => {
                sketches.insert(name, serde_json::from_str(&reply).map_err(|e| invalid("sketch.inspect", e))?);
            }
            Err(PluginError::CommandFailed(_)) => {} // `build` says which sketch is missing
            // the host hands a plugin at most 1 MiB per reply: about a thousand curves
            Err(PluginError::LimitExceeded(_)) => {
                return Ok(Err(format!("sketch {name} has too many curves to read at once (about 1000 is the most); move some of its shapes to another sketch and add an operation for that one")))
            }
            Err(e) => return Err(e),
        }
    }
    let parts = camjob::part_bodies(job);
    if !parts.is_empty() {
        let known = body_names()?;
        let mut panels = HashMap::new();
        for body in parts.into_iter().filter(|b| known.contains(b)) {
            let flat = read_panel(&body)?;
            panels.insert(body, flat);
        }
        match camjob::part_sketches(job, &panels) {
            Ok(drawn) => sketches.extend(drawn),
            Err(e) => return Ok(Err(e)),
        }
        match camjob::part_sheets(job, &panels) {
            Ok(s) => sheets = s,
            Err(e) => return Ok(Err(e)),
        }
        if let Ok(placed) = camjob::part_placed(job, &panels) {
            turned = placed.into_iter().filter(|p| p.1.turned).map(|p| p.0).collect();
        }
    }
    let mut bodies = HashMap::new();
    for name in camjob::bodies_needed(job) {
        // "" is the design's first body; a body that is not there is left for `build` to name
        let known = body_names()?;
        let body = if name.is_empty() { known.first().cloned() } else { known.iter().find(|b| **b == name).cloned() };
        if let Some(body) = body {
            match mesh_of(&body, camjob::mesh_in_full(job, &name))? {
                Ok(mesh) => bodies.insert(name, mesh),
                Err(e) => return Ok(Err(e)),
            };
        }
    }
    // one build for each sheet, and for each side of it a job cuts both sides of
    let jobs = camjob::sheet_jobs(job, &sheets);
    let many_sheets = jobs.len() > 1;
    let (mut built, mut on, mut labels) = (Vec::new(), Vec::new(), Vec::new());
    for (k, sheet) in jobs.iter().enumerate() {
        let sides = camjob::side_jobs(sheet);
        let two = camjob::two_sided(sheet);
        for one in sides.iter().filter(|one| camjob::wanted(one)) {
            let mut label = if many_sheets { format!("sheet {}", k + 1) } else { String::new() };
            if two {
                let face = one["stock"]["cut_side"].as_str().unwrap_or("top");
                label = if label.is_empty() { face.to_string() } else { format!("{label}, {face}") };
            }
            match camjob::build_with(one, &sketches, &bodies, one["stock"]["file"].as_str().unwrap_or("part")) {
                Ok(b) => built.push(b),
                Err(e) if many_sheets => return Ok(Err(format!("{label} ({}): {e}", sheets[k].join(", ")))),
                Err(e) if !label.is_empty() => return Ok(Err(format!("{label}: {e}"))),
                Err(e) => return Ok(Err(e)),
            }
            on.push(sheets.get(k).cloned().unwrap_or_default());
            labels.push(label);
        }
    }
    Ok(Ok(Builds { built, sheets: on, labels, many_sheets, turned }))
}

/// A job built: one program (with its files and pictures) for each sheet.
struct Builds {
    built: Vec<Built>,
    /// The bodies cut from each build's sheet; empty when no part comes from a body.
    sheets: Vec<Vec<String>>,
    /// What each build is: "sheet 2", "bottom", "sheet 1, top"; empty for a job of one build.
    labels: Vec<String>,
    /// Do the parts need more than one sheet?
    many_sheets: bool,
    /// The bodies that lie a quarter turn round on their sheet, to find room.
    turned: Vec<String>,
}

impl Builds {
    fn many(&self) -> bool {
        self.built.len() > 1
    }

    fn lines(&self) -> usize {
        self.built.iter().map(|b| b.program.lines).sum()
    }

    fn minutes(&self) -> f64 {
        self.built.iter().map(|b| b.program.minutes).sum()
    }

    /// Every sheet's warnings, each saying its sheet when there are several.
    fn warnings(&self) -> Vec<String> {
        self.built.iter().zip(&self.labels).flat_map(|(b, label)| b.warnings.iter().map(move |w| if label.is_empty() { w.clone() } else { format!("{label}: {w}") })).collect()
    }

    /// The names of the G-code files, in the order they are run.
    fn files(&self) -> Vec<&str> {
        self.built.iter().flat_map(|b| b.files.iter().map(|f| f.0.as_str())).collect()
    }

    /// The panel's rows for the result: a job of one sheet as ever, else what is on each
    /// sheet and each sheet's own figures.
    fn rows(&self) -> Vec<(String, String)> {
        let turned = (!self.turned.is_empty()).then(|| ("Turned".to_string(), format!("{} lie{} a quarter turn round on the sheet, to fit: mind the grain", self.turned.join(", "), if self.turned.len() == 1 { "s" } else { "" })));
        if !self.many() {
            return result_rows(&self.built[0]).into_iter().chain(turned).collect();
        }
        let mut rows = vec![("Safety check".to_string(), "passed".to_string())];
        if self.many_sheets {
            let mut on: Vec<String> = Vec::new();
            for (label, bodies) in self.labels.iter().zip(&self.sheets) {
                let sheet = label.split(',').next().unwrap_or("").to_string();
                let said = format!("{sheet}: {}", bodies.join(", "));
                if !on.contains(&said) {
                    on.push(said);
                }
            }
            rows.push(("Sheets".to_string(), format!("the parts need {} of the stock, each cut by its own G-code. {}", on.len(), on.join("; "))));
        }
        if self.built.iter().any(|b| b.turn.is_some()) {
            rows.push(("Sides".to_string(), "the board is cut from the top, then turned over and cut from the bottom, each side by its own G-code".to_string()));
        }
        for (label, b) in self.labels.iter().zip(&self.built) {
            let mut head = label.clone();
            head[..1].make_ascii_uppercase();
            rows.extend(result_rows(b).into_iter().filter(|r| r.0 != "Safety check").map(|(what, text)| (format!("{head}: {}", what.to_lowercase()), text)));
        }
        rows.extend(turned);
        rows
    }

    /// For a reply: what is cut from each sheet; empty for a job of one sheet.
    fn sheets_reply(&self) -> Value {
        if !self.many() {
            return json!([]);
        }
        Value::Array(
            self.built
                .iter()
                .zip(&self.sheets)
                .zip(&self.labels)
                .map(|((b, bodies), label)| json!({"label": label, "side": b.underside.map_or("top", |_| "bottom"), "bodies": bodies, "files": b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), "lines": b.program.lines, "minutes": b.program.minutes, "limits": limits_of(b), "simulated": simulated_of(b)}))
                .collect(),
        )
    }
}

/// The names of the design's bodies that are shown.
fn body_names() -> Result<Vec<String>, PluginError> {
    let doc = run("document.inspect", json!({"measure": false, "sketches": false, "timeline": false, "bodies": true}))?;
    Ok(doc["bodies"]
        .as_array()
        .map(|b| b.iter().filter(|b| b["visible"].as_bool() != Some(false)).filter_map(|b| b["name"].as_str().map(String::from)).collect())
        .unwrap_or_default())
}

/// A body's surface as triangles, as finely as it can be read.
fn mesh_of(body: &str, in_full: bool) -> Result<Result<Mesh, String>, PluginError> {
    // The app hands over at most 16384 triangles a reply, and a refused read ends the whole
    // command. An imported mesh has a face for each of its triangles: so a big one is known first.
    let doc = run("document.inspect", json!({"measure": true, "sketches": false, "timeline": false, "bodies": true}))?;
    let faces = doc["bodies"].as_array().and_then(|b| b.iter().find(|b| b["name"] == body)).and_then(|b| b["faces"].as_u64()).unwrap_or(0) as usize;
    if faces > PAGE {
        return mesh_in_pages(body, faces, in_full);
    }
    let read = |tolerance: f64| -> Result<Value, PluginError> { run("model.mesh", json!({"body": body, "tolerance": tolerance})) };
    let triangles = |v: &Value| v["triangles"].as_array().map_or(0, Vec::len);
    let (mut tolerance, mut v) = (0.2f64, read(0.2)?);
    if triangles(&v) == faces {
        tolerance = 0.0; // every face is one triangle: a mesh, and this is all of it
    }
    // Finer is asked for only while the last answer leaves room for it (halving the tolerance has
    // been seen to more than double the triangles; room for a factor 2.8 is kept).
    for finer in [0.1f64, 0.05, 0.02] {
        if tolerance <= finer || triangles(&v) as f64 * (tolerance / finer).powf(1.5) > PAGE as f64 {
            break;
        }
        v = read(finer)?;
        tolerance = finer;
    }
    Ok(Mesh::from_json(&v, tolerance).map_err(|e| format!("body {body}: {e}")))
}

/// `mesh_of` for an imported mesh of `total` triangles, more than fit in one reply: read a page
/// at a time, which needs tangency-labs/solidcraft#30616. An app without it ends the command at
/// the first page, and a plugin with panels cannot ask beforehand: so it is the user who says
/// (the relief's "Read big meshes in full").
fn mesh_in_pages(body: &str, total: usize, in_full: bool) -> Result<Result<Mesh, String>, PluginError> {
    let lighter = |why: &str, most: usize| format!("body {body} is a mesh of {total} triangles, {why}. Make a lighter copy of it with Reduce Mesh (triangle count {most}) and carve that body");
    if !in_full {
        return Ok(Err(format!("{}; or, if your SolidCraft can hand meshes over in pages, switch on \"Read big meshes in full\" in the relief", lighter(&format!("and SolidCraft hands a plugin at most {PAGE} at a time"), PAGE / 1000 * 1000))));
    }
    if total > MOST_TRIANGLES {
        return Ok(Err(lighter("more than the plugin has room for", MOST_TRIANGLES)));
    }
    Ok(match Mesh::from_pages(total, MOST_PAGES, |first| run("model.mesh", json!({"body": body, "first": first})))? {
        Ok(mesh) => Ok(mesh),
        Err(PagesError::TooMany(fits)) => Err(lighter("more than the plugin can read in one go", fits / 1000 * 1000)),
        Err(PagesError::Bad(e)) => Err(format!("body {body}: {e}")),
    })
}

/// A body laid flat as a panel, from its exact faces and edges; or why it is not one.
fn read_panel(body: &str) -> Result<Result<Panel, String>, PluginError> {
    let mut got = Vec::new();
    for command in ["model.faces", "model.edges"] {
        match commands::run(command, &json!({"body": body}).to_string()) {
            Ok(reply) => got.push(serde_json::from_str::<Value>(&reply).map_err(|e| invalid(command, e))?),
            Err(PluginError::CommandFailed(f)) => return Ok(Err(format!("it could not be read: {}", f.reason))),
            // the host hands a plugin at most 1 MiB per reply
            Err(PluginError::LimitExceeded(_)) => return Ok(Err("it has too many faces or edges to read at once".into())),
            Err(e) => return Err(e),
        }
    }
    Ok(panel::flatten(body, &got[0], &got[1]))
}

fn build_error(e: String) -> PluginError {
    if e.contains("safety check") {
        PluginError::CommandFailed(CommandFailure { command: "router-cam.check".into(), reason: e })
    } else {
        PluginError::Unsupported(e)
    }
}

/// Fill the panel: the job's rows, then `extra` rows (the result of a check).
/// A number without a needless ".0".
fn f(v: &Value) -> String {
    format!("{}", v.as_f64().unwrap_or_default())
}

const NOTE_WIDTH: usize = 68; // characters that fit across the panel at its usual width

fn show(job: &Value, extra: &[(String, String)]) -> Result<(), PluginError> {
    let mut cells = Vec::new();
    let mut put = |table: &str, row: usize, key: &str, value: Cell| cells.push(Datum { path: format!("/{table}/{row}/{key}"), value });
    let text = |v: &Value| Cell::Text(v.as_str().unwrap_or_default().to_string());

    // The result of a check first, then the job's settings: the table shows about seven rows.
    // Long text (warnings, a problem) goes to the notes table below, wrapped to the panel's width.
    let stock = &job["stock"];
    let long = |k: &str| k == "Warnings" || k == "Problem" || k == "Note";
    let mut status: Vec<(String, String)> = extra.iter().filter(|(k, _)| !long(k)).cloned().collect();
    let sized = stock["length"].as_f64().unwrap_or(0.0) > 0.0 && stock["width"].as_f64().unwrap_or(0.0) > 0.0;
    status.push((
        "Stock".to_string(),
        if sized {
            format!("{} x {} x {} mm", f(&stock["length"]), f(&stock["width"]), f(&stock["thickness"]))
        } else {
            format!("{} mm thick, {} mm overcut", f(&stock["thickness"]), f(&stock["overcut"]))
        },
    ));
    status.push(("Safe height".to_string(), format!("{} mm", f(&stock["safe_z"]))));
    status.push((
        "Zero".to_string(),
        format!(
            "{}, {}",
            stock["origin"].as_str().unwrap_or("sketch origin"),
            if stock["z_zero"].as_str() == Some("machine bed") { "machine bed" } else { "top of stock" }
        ),
    ));
    status.push((
        "Machine".to_string(),
        match stock["machine"].as_str().unwrap_or("none") {
            "none" => "none (travel not checked)".to_string(),
            name => format!("{} {} x {} x {}", name.trim_start_matches("Onefinity "), f(&stock["travel_x"]), f(&stock["travel_y"]), f(&stock["travel_z"])),
        },
    ));
    let parts = camjob::part_bodies(job);
    if !parts.is_empty() {
        status.push(("Parts".to_string(), format!("{}; fit clearance {} mm", parts.join(", "), f(&stock["fit_clearance"]))));
    }
    if !extra.iter().any(|(k, _)| k == "G-code") {
        status.push(("File".to_string(), stock["file"].as_str().unwrap_or("part.nc").to_string()));
    }
    status.push((
        "Tool changes".to_string(),
        if stock["atc"].as_bool().unwrap_or(false) {
            "tool changer, one file".to_string()
        } else if stock["split_tools"].as_bool().unwrap_or(true) { "one file per tool".to_string() } else { "in one file (needs Manual tool change)".to_string() },
    ));
    for (i, (item, value)) in status.iter().enumerate() {
        put("status", i, "id", Cell::Text(format!("s{i}")));
        put("status", i, "item", Cell::Text(item.clone()));
        put("status", i, "value", Cell::Text(value.clone()));
    }
    let mut notes: Vec<String> = Vec::new();
    for (k, v) in extra.iter().filter(|(k, _)| long(k)) {
        for part in v.split("; ") {
            let mut line = format!("{}: ", if k == "Warnings" { "Warning" } else { k.as_str() });
            for word in part.split_whitespace() {
                if line.chars().count() + word.chars().count() > NOTE_WIDTH && !line.trim().is_empty() {
                    notes.push(line.trim_end().to_string());
                    line = "   ".to_string();
                }
                line.push_str(word);
                line.push(' ');
            }
            notes.push(line.trim_end().to_string());
        }
    }
    if notes.is_empty() {
        notes.push(if extra.is_empty() { "Press Check to see warnings.".to_string() } else { "No warnings.".to_string() });
    }
    for (i, line) in notes.iter().enumerate() {
        put("notes", i, "id", Cell::Text(format!("n{i}")));
        put("notes", i, "line", Cell::Text(line.clone()));
    }
    for (i, op) in job["ops"].as_array().map(Vec::as_slice).unwrap_or_default().iter().enumerate() {
        for key in ["id", "name"] {
            put("ops", i, key, text(&op[key]));
        }
        // a relief is cut from a body, not a sketch
        put("ops", i, "sketch", text(if op["type"].as_str() == Some("relief") { &op["body"] } else { &op["sketch"] }));
        let kind = match (op["type"].as_str().unwrap_or_default(), op["part"].as_str()) {
            ("vcarve", _) => "V-carve".to_string(),
            ("inlay", Some(part)) => format!("inlay {part}"),
            (other, _) => other.to_string(),
        };
        // an operation on the bottom of the board, cut after turning it over
        let kind = if op["face"].as_str() == Some(camjob::FACES[1]) { format!("{kind}, bottom") } else { kind };
        put("ops", i, "type", Cell::Text(kind));
        let shapes = match (op["shapes"].as_str().unwrap_or_default(), op["diameter"].as_f64().unwrap_or(0.0)) {
            ("round holes", d) if d > 0.0 => format!("{d} mm holes"),
            ("round holes", _) => "holes".to_string(),
            ("inner shapes", _) => "inside".to_string(),
            ("open lines", _) => "lines".to_string(),
            (camjob::PICKED, _) => format!("{} picked", op["picked"].as_array().map_or(0, Vec::len)),
            // a relief kept to a boundary sketch: "in Edge"
            ("model", _) if op["boundary"].as_str().map_or(false, |b| !b.is_empty()) => format!("in {}", op["boundary"].as_str().unwrap_or_default()),
            (s, _) => s.to_string(),
        };
        // corner relief shows with what is cut: "inside, dogbone"
        let shapes = match op["corners"].as_str() {
            Some(c) if c != "as cut" => format!("{shapes}, {c}"),
            _ => shapes,
        };
        // a pocket's rest tool shows with it: "inside +T2"
        let shapes = match op["rest_tool"].as_i64().filter(|n| *n > 0).or(op["rough_tool"].as_i64()) {
            Some(n) if n > 0 => format!("{shapes} +T{n}"),
            _ => shapes,
        };
        put("ops", i, "shapes", Cell::Text(shapes));
        put("ops", i, "tool", Cell::Integer(op["tool"].as_i64().unwrap_or(1)));
        let depth = if op["through"].as_bool().unwrap_or(false) {
            "through".to_string()
        } else if op["type"].as_str() == Some("chamfer") {
            // a roundover bit leaves its own radius, whatever width is asked for
            let bit = job["tools"].as_array().and_then(|ts| ts.iter().find(|t| t["number"] == op["tool"])).map_or(0.0, camjob::round_of);
            if bit > 0.0 { format!("R{} round", f(&json!(bit))) } else { format!("{} mm wide", f(&op["width"])) }
        } else if op["part"].as_str() == Some("plug") {
            // how far the plug goes into the pocket, then how far it stands clear of the board
            format!("{} + {} mm", f(&op["plug_start"]), f(&op["plug_flat"]))
        } else if op["type"].as_str() == Some("relief") && op["depth"].as_f64().unwrap_or(0.0) == 0.0 {
            "full".to_string()
        } else if op["start"].as_f64().unwrap_or(0.0) > 0.0 {
            // a V-carve into a pocket's floor: where it starts, then how deep it goes from there
            format!("{} + {} mm", f(&op["start"]), f(&op["depth"]))
        } else {
            format!("{} mm", f(&op["depth"]))
        };
        put("ops", i, "depth", Cell::Text(depth));
    }
    let saved = library();
    for (i, t) in job["tools"].as_array().map(Vec::as_slice).unwrap_or_default().iter().enumerate() {
        put("tools", i, "id", text(&t["id"]));
        put("tools", i, "library", Cell::Text(camjob::library_state(&saved, t).to_string()));
        // few, short columns: the panel is narrow and the table shares its width evenly
        put("tools", i, "name", Cell::Text(format!("{}: {}", t["number"].as_i64().unwrap_or(0), t["name"].as_str().unwrap_or_default())));
        let size = if t["kind"].as_str() == Some("v-bit") {
            format!("{} mm, {}\u{b0} V", f(&t["diameter"]), t["angle"].as_f64().unwrap_or(60.0))
        } else if t["kind"].as_str() == Some(camjob::TAPERED) {
            format!("{} mm, R{} ball", f(&t["diameter"]), f(&t["tip_radius"]))
        } else if t["kind"].as_str() == Some(camjob::ROUNDOVER) {
            format!("{} mm, R{} over", f(&t["diameter"]), f(&t["round_radius"]))
        } else if t["kind"].as_str() == Some(camjob::BOWL) {
            format!("{} mm, R{} bowl", f(&t["diameter"]), f(&t["corner_radius"]))
        } else if t["kind"].as_str() == Some("ball nose") {
            format!("{} mm ball", f(&t["diameter"]))
        } else {
            format!("{} mm", f(&t["diameter"]))
        };
        put("tools", i, "size", Cell::Text(size));
        put("tools", i, "feed", Cell::Text(format!("{} / {}", f(&t["feed"]), f(&t["plunge"]))));
    }
    ui::clear_data(PANEL)?;
    ui::set_data(PANEL, &cells)
}

fn result_rows(b: &Built) -> Vec<(String, String)> {
    let p = &b.program;
    let mut rows: Vec<(String, String)> = vec![
        ("Safety check".into(), "passed".into()),
        ("Cutting".into(), format!("{:.2} m, about {:.0} min, {} operation(s)", p.cut_mm / 1000.0, p.minutes.ceil(), b.operations)),
        ("Simulated".into(), b.simulated_line()),
        ("G-code".into(), b.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>().join(", ")),
    ];
    if let Some(turn) = &b.turn {
        rows.push(("Turn over".into(), turn.clone()));
    }
    if !b.warnings.is_empty() {
        rows.push(("Warnings".into(), b.warnings.join("; ")));
    }
    if b.program.tool_changes > 0 && b.files.len() == 1 {
        rows.push(("Note".into(), "This file changes tools. The controller only stops for a change when Manual tool change is on in its tool settings.".into()));
    }
    rows
}

/// What the simulation found, for a reply: wood removed, the deepest cut, the area cut through,
/// and the board it was cut from (in the program's X and Y) with the grid's cell size.
fn simulated_of(b: &Built) -> Value {
    let (s, [ox, oy]) = (&b.simulated, b.datum.origin);
    let k = &s.stock;
    json!({
        "removed_cm3": (s.removed_cm3 * 100.0).round() / 100.0,
        "deepest": (s.deepest * 100.0).round() / 100.0,
        "through_cm2": (s.through_cm2 * 100.0).round() / 100.0,
        "cell": k.cell,
        "board": [k.x0 - ox, k.y0 - oy, k.x0 - ox + k.nx as f64 * k.cell, k.y0 - oy + k.ny as f64 * k.cell],
    })
}

/// What the safety check held the program to, for a reply: a second checker can use the same numbers.
fn limits_of(b: &Built) -> Value {
    let l = &b.limits;
    // tops: the Z of the stock's first top in each file, in the order of the files
    json!({"safe_z": l.safe_z, "thickness": l.thickness, "max_overcut": l.max_overcut, "bounds": l.bounds, "margin": l.margin, "top": l.top, "travel": l.travel, "tops": b.file_tops})
}

/// The table row a panel event is about.
fn row_of<'a>(params: &'a Value, what: &str) -> Result<&'a str, PluginError> {
    params["row"].as_str().ok_or_else(|| invalid("row", format!("select {what} in its table first")))
}

fn find<'a>(job: &'a Value, list: &str, id: &str, what: &str) -> Result<&'a Value, PluginError> {
    job[list]
        .as_array()
        .and_then(|items| items.iter().find(|i| i["id"].as_str() == Some(id)))
        .ok_or_else(|| invalid("row", format!("select {what} in its table first")))
}

/// A form's values as `camjob` takes them: shapes clicked in the model by what finds them
/// again, tools by number.
fn form_params(kind: &str, params: &Value, job: &Value) -> Result<Value, PluginError> {
    let mut p = camjob::form_op(kind, params, job).map_err(|e| invalid(kind, e))?;
    let picks = params["picks"].as_array().map(Vec::as_slice).unwrap_or_default();
    let Some(sketch) = picks.first().map(|k| k["sketch"].clone()) else { return Ok(p) };
    if picks.iter().any(|k| k["sketch"] != sketch) {
        return Err(invalid("picks", "pick shapes of one sketch; add another operation for the shapes of another"));
    }
    let data = run("sketch.inspect", json!({"sketch": sketch}))?;
    let kept: Result<Vec<Value>, String> = picks.iter().map(|k| sketch::pick_ref(&data, k)).collect();
    p["picked"] = json!(kept.map_err(|e| invalid("picks", e))?);
    p["sketch"] = data["name"].clone();
    Ok(p)
}

/// A stored operation as its form's values, its shapes picked again where they are now.
fn form_values(op: &Value) -> Result<Value, PluginError> {
    let mut f = camjob::form_fields(op);
    let picked = op["picked"].as_array().map(Vec::as_slice).unwrap_or_default();
    if !picked.is_empty() {
        // a sketch that is gone leaves nothing picked: the form still opens, to pick again
        if let Ok(data) = run("sketch.inspect", json!({"sketch": op["sketch"]})) {
            let at: Vec<Value> = picked.iter().filter_map(|k| sketch::found_ref(&data, k)).collect();
            if !at.is_empty() {
                f["picks"] = json!(at);
            }
        }
    }
    Ok(f)
}

/// The live preview of one operation: its cuts as orange walls from the board's face down to the
/// tool's tip. The app throws the run away; it draws a previewed run's bodies, not its sketches.
fn preview_op(job: &Value) -> Result<String, PluginError> {
    let all = build(job)?.map_err(build_error)?;
    // a drilling only plunges: its holes are drawn as wide as its tool
    let op = job["ops"].as_array().and_then(|ops| ops.iter().find(|o| o["id"] == job["stock"]["only"]));
    let drill = op.filter(|o| o["type"] == "drill").and_then(|o| job["tools"].as_array()?.iter().find(|t| t["number"] == o["tool"]));
    let hole = drill.map(|t| t["diameter"].as_f64().unwrap_or(6.0));
    let mut walls = Vec::new();
    let mut left = 0;
    for b in &all.built {
        let (w, more) = camjob::walls(&b.path, MOST_WALLS.saturating_sub(walls.len()), hole, |p| b.placed(p));
        walls.extend(w);
        left += more;
    }
    // one straight stroke for each move, all in one call; each wall is then a surface between two chains
    let edge = |pts: &[[f64; 3]]| pts.windows(2).map(|w| json!({"points": w, "diameter": CUT_INK.1, "color": CUT_INK.0})).collect::<Vec<_>>();
    let strokes: Vec<Value> = walls.iter().flat_map(|(top, tip)| edge(top).into_iter().chain(edge(tip))).collect();
    run("sketch.create3d", json!({"name": PREVIEW}))?;
    let made = run("sketch.paste_ink", json!({"strokes": strokes, "sketch": PREVIEW}))?;
    run("sketch.finish", json!({}))?;
    let ids = made["created"]["wires"].as_array().cloned().unwrap_or_default();
    let (mut at, mut names) = (0, Vec::new());
    for (top, _) in &walls {
        let n = top.len() - 1;
        let Some(curves) = ids.get(at..at + 2 * n) else { break };
        at += 2 * n;
        let name = format!("{PREVIEW} {}", names.len() + 1);
        let made = commands::run("surface.loft", &json!({"sections": [{"sketch": PREVIEW, "curves": curves[..n]}, {"sketch": PREVIEW, "curves": curves[n..]}], "body_name": name}).to_string());
        match made {
            Ok(_) => names.push(name),
            Err(PluginError::CommandFailed(_)) => left += 1, // a wall the app cannot make is left out
            Err(e) => return Err(e),
        }
    }
    if names.is_empty() {
        return Err(PluginError::Unsupported("the toolpath cannot be previewed; Show path draws it once the operation is added".into()));
    }
    run("appearance.assign", json!({"bodies": names, "color": CUT_INK.0}))?;
    Ok(json!({"previewed": names.len(), "left_out": left, "warnings": all.warnings()}).to_string())
}

impl exports::craft::plugin::entry::Guest for Plugin {
    fn execute(entry: String, params: String) -> Result<String, PluginError> {
        let params: Value = if params.trim().is_empty() { json!({}) } else { serde_json::from_str(&params).map_err(|e| invalid("params", e))? };
        // entry names use dashes in the manifest; the job model uses underscores
        let entry = entry.replace('-', "_");
        let mut job = read_job()?;
        let mut extra = Vec::new();
        let mut reply = json!({});
        match entry.as_str() {
            // the CAM button and the panel's Refresh: also brings back a panel the user closed
            "refresh" => ui::show_panel(PANEL, true)?,
            "setup" | "tool" | "profile" | "pocket" | "drill" | "vcarve" | "facing" | "chamfer" | "engrave" | "inlay" | "relief" | "remove_op" | "move_up" | "move_down" | "remove_tool" => {
                let adds_op = matches!(entry.as_str(), "profile" | "pocket" | "drill" | "vcarve" | "chamfer" | "engrave" | "inlay");
                let is_op = adds_op || entry == "facing" || entry == "relief";
                let needs_sketch = adds_op && params["id"].as_str().is_none() && params["sketch"].as_str().map_or(true, |s| s.trim().is_empty());
                let first = if needs_sketch { sketch_names()?.into_iter().next() } else { None };
                // a relief's boundary is a sketch by name: say so now if the design has none of that name
                if let Some(b) = params["boundary"].as_str().or_else(|| params["within"].as_str()).map(str::trim).filter(|b| entry == "relief" && !b.is_empty() && !["none", "-"].contains(&b.to_lowercase().as_str())) {
                    let names = sketch_names()?;
                    if !names.iter().any(|n| n == b) {
                        let have = if names.is_empty() { "it has no sketches".to_string() } else { format!("it has {}", names.join(", ")) };
                        return Err(invalid(&entry, format!("the design has no sketch named {b} to bound the carving; {have}")));
                    }
                }
                let mut params = if is_op { form_params(&entry, &params, &job)? } else { params };
                // a new relief is given its body by name, so that it stays with it
                if entry == "relief" && params["id"].is_null() && params["body"].as_str().map_or(true, |b| b.trim().is_empty()) {
                    if let Some(body) = body_names()?.into_iter().next() {
                        params["body"] = json!(body);
                    }
                }
                let did = camjob::apply(&mut job, &entry, &params, first.as_deref()).map_err(|e| invalid(&entry, e))?;
                if is_op && entry != "relief" && run("plugin.preview", json!({}))?["preview"] == true {
                    return preview_op(&camjob::only_op(&job, params["id"].as_str()));
                }
                save(&job)?;
                if entry != "remove_op" && entry != "remove_tool" {
                    ui::show_panel(PANEL, true)?;
                }
                reply["did"] = json!(did);
            }
            // Panel buttons that open a form: nothing changes until the form is applied.
            "edit_setup" => forms::open("setup", &job["stock"].to_string())?,
            // Panels laid flat from bodies, each with the operations that cut it. The panel's button
            // opens the form; the form, a script or a test runs it (one entry for both: the host allows 32).
            "parts" if params.get("panel").is_some() && params.get("bodies").is_none() => {
                forms::open("parts", "{}")?;
            }
            "parts" => {
                let known = body_names()?;
                // names, or the selection references a pick gives
                let picked: Vec<String> = params["bodies"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|b| b.as_str().or_else(|| b["name"].as_str())).map(String::from).collect())
                    .unwrap_or_default();
                if let Some(missing) = picked.iter().find(|b| !known.contains(b)) {
                    let have = if known.is_empty() { "it has no bodies shown".to_string() } else { format!("it has {}", known.join(", ")) };
                    return Err(invalid("bodies", format!("the design has no body named {missing} that is shown; {have}")));
                }
                let wanted = if picked.is_empty() { known } else { picked };
                let mut panels = Vec::new();
                for body in wanted {
                    let flat = read_panel(&body)?;
                    panels.push((body, flat));
                }
                let with_tool = camjob::form_op("parts", &params, &job).map_err(|e| invalid(&entry, e))?;
                let did = camjob::add_parts(&mut job, &panels, &with_tool).map_err(|e| invalid(&entry, e))?;
                save(&job)?;
                ui::show_panel(PANEL, true)?;
                extra.push(("Parts made".into(), format!("{}: {} operations, side by side along X", did.added.join(", "), did.ops)));
                let mut notes: Vec<String> = did.left_out.iter().map(|(b, why)| format!("{b} is not a flat panel and is left out: {why}")).collect();
                notes.extend(did.notes.iter().cloned());
                if !notes.is_empty() {
                    extra.push(("Note".into(), notes.join("; ")));
                }
                reply["parts"] = json!(did.added);
                reply["added"] = json!(did.ops);
                reply["left_out"] = json!(did.left_out.iter().map(|(b, why)| json!({"body": b, "reason": why})).collect::<Vec<_>>());
                reply["notes"] = json!(did.notes);
            }
            // A double-click on a row of either table (one entry for both: the host allows 32).
            // The Tools table's rows are t1, t2...; the Operations table's op1, op2...
            "edit_row" => {
                let row = row_of(&params, "an operation or a tool")?;
                if params["path"].as_str() == Some("/tools") || (params["path"].is_null() && row.starts_with('t')) {
                    let tool = find(&job, "tools", row, "a tool")?;
                    forms::open("tool", &tool.to_string())?;
                } else {
                    let op = find(&job, "ops", row, "an operation")?;
                    forms::open(op["type"].as_str().unwrap_or("profile"), &form_values(op)?.to_string())?;
                }
            }
            // Build and check the G-code without writing it. A job that cannot be cut is an
            // answer here, not a failure, so the panel can show why.
            "check" => match build(&job)? {
                Ok(all) => {
                    extra = all.rows();
                    let b = &all.built[0];
                    reply = json!({"ok": true, "lines": all.lines(), "minutes": all.minutes(), "warnings": all.warnings(), "limits": limits_of(b), "simulated": simulated_of(b)});
                    if all.many() {
                        reply["sheets"] = all.sheets_reply();
                    }
                    if !all.turned.is_empty() {
                        reply["turned"] = json!(all.turned);
                    }
                }
                Err(e) => {
                    extra.push(("Safety check".into(), "not passed: see below".into()));
                    extra.push(("Problem".into(), e.clone()));
                    reply = json!({"ok": false, "problem": e});
                }
            },
            // A job stored by another plugin id into this design: up to 0.50 this plugin was `sccam-cam`,
            // and the app lets a plugin read only its own data, so a script reads that and hands it over.
            "import_job" => {
                camjob::importable(&job, &params).map_err(|e| invalid("job", e))?;
                job = camjob::normalise(&params["job"]);
                save(&job)?;
                let (ops, tools) = (job["ops"].as_array().map_or(0, Vec::len), job["tools"].as_array().map_or(0, Vec::len));
                extra.push(("Imported".into(), format!("{ops} operations and {tools} tools")));
                reply["imported"] = json!({"ops": ops, "tools": tools});
            }
            // The design's tools into the user's library, for other designs.
            "save_tools" => {
                let all = camjob::library_with(&library(), &job);
                user_storage::set(LIBRARY, &all.to_string())?;
                let n = all.as_array().map_or(0, Vec::len);
                extra.push(("Tool library".into(), format!("saved; it holds tools {}", camjob::library_numbers(&all))));
                reply = json!({"library": n});
            }
            // The selected tool out of the library; the design keeps its own.
            "forget_tool" => {
                let tool = find(&job, "tools", row_of(&params, "a tool")?, "a tool")?;
                let number = tool["number"].as_i64().unwrap_or(0);
                let (rest, was) = camjob::library_without(&library(), number);
                if !was {
                    return Err(PluginError::Unsupported(format!("tool {number} is not in the tool library; it holds tools {}", camjob::library_numbers(&rest))));
                }
                user_storage::set(LIBRARY, &rest.to_string())?;
                extra.push(("Tool library".into(), format!("tool {number} removed; it holds tools {}", camjob::library_numbers(&rest))));
                reply = json!({"removed": number, "library": rest.as_array().map_or(0, Vec::len)});
            }
            // The library's tools into this design, after a CarveCo tool database's tools into
            // the library when a file is named (one entry for both: the host allows 32).
            // The panel's button opens the form; the form, a script or a test runs it.
            "library_tools" if params["panel"].as_str().is_some_and(|p| p != CARVECO) && params.get("file").is_none() => forms::open("library-tools", "{}")?,
            // A CarveCo file's tools listed in their own panel, to choose from: nothing comes in yet.
            "library_tools" if params.get("panel").is_none() && params["choose"].as_bool() == Some(true) && params.get("pick").is_none() && !params["file"].as_str().unwrap_or("").trim().is_empty() => {
                let file = params["file"].as_str().unwrap_or("").trim();
                let only = params["only"].as_str().unwrap_or("").trim();
                let db = carveco_file(file)?;
                let tree = Tree::new(&library(), &db, only);
                let (listed, can) = (tree.list.len(), tree.can());
                if listed == 0 {
                    return Err(invalid("only", format!("none of the {} tools in {file} match `{only}`", db.tools.len())));
                }
                let view = View {
                    file: file.into(),
                    only: only.into(),
                    tools: db.tools.len(),
                    list: carveco_view().map_or(0, |v| v.list) + 1,
                    open: tree.first_open(),
                    folded: Vec::new(),
                };
                show_carveco(&tree, &view)?;
                ui::show_panel(CARVECO, true)?;
                let of = if only.is_empty() { format!("the {listed} tools in {file}") } else { format!("{listed} of the {} tools in {file}, those matching `{only}`,", db.tools.len()) };
                extra.push(("CarveCo tools".into(), format!("{of} are listed in the CarveCo tools panel: click the ones you want there, or a group for all of it, and press Add selected. {can} can come in")));
                reply["listed"] = json!(listed);
                reply["can_add"] = json!(can);
                reply["rows"] = json!(tree.rows(&view).len());
            }
            "library_tools" => {
                // the tools picked: in the CarveCo panel's table (its button sends their rows), or by a script as `pick`
                let from_list = params["panel"].as_str() == Some(CARVECO);
                let mut view = View::default();
                if from_list {
                    view = carveco_view().ok_or_else(|| PluginError::Unsupported("no CarveCo file is listed: press From library in the CAM panel's Tools tab and name the .tdb file".into()))?;
                }
                let (file, only) = if from_list { (view.file.clone(), view.only.clone()) } else { (params["file"].as_str().unwrap_or("").trim().to_string(), params["only"].as_str().unwrap_or("").trim().to_string()) };
                let (file, only) = (file.as_str(), only.as_str());
                let listed = if from_list { Some(carveco_file(file)?) } else { None };
                let pick: Option<Vec<usize>> = if let Some(db) = &listed {
                    if view.tools != db.tools.len() {
                        return Err(PluginError::Unsupported(format!("{file} has changed since its tools were listed: press From library and list it again")));
                    }
                    let tree = Tree::new(&library(), db, only);
                    let rows = row_of(&params, "the tools you want")?;
                    // a double-click opens or closes a group, and adds nothing
                    if params["event"].as_str() == Some("edit") {
                        if view.fold(&tree, rows) {
                            show_carveco(&tree, &view)?;
                        }
                        return Ok(json!({"rows": tree.rows(&view).len()}).to_string());
                    }
                    let picked = tree.picked(&view, rows);
                    if picked.is_empty() {
                        return Err(invalid("row", "select the tools you want in the CarveCo tools panel first; a group is selected for the tools in it that can come in"));
                    }
                    Some(picked)
                } else if let Some(text) = params["pick"].as_str() {
                    let places = text.split(',').map(|n| n.trim().parse::<usize>()).collect::<Result<_, _>>();
                    Some(places.map_err(|_| invalid("pick", format!("`{text}` does not name tools: give their places in the file counted from 0, with commas between")))?)
                } else {
                    None
                };
                if pick.is_some() && file.is_empty() {
                    return Err(invalid("file", "name the CarveCo .tdb file the picked tools are in"));
                }
                if !file.is_empty() {
                    let db = match listed {
                        Some(db) => db,
                        None => carveco_file(file)?,
                    };
                    if let Some(n) = pick.iter().flatten().find(|n| **n >= db.tools.len()) {
                        return Err(invalid("pick", format!("{file} has {} tools, counted from 0: there is no tool {n}", db.tools.len())));
                    }
                    let taken: Vec<i64> = job["tools"].as_array().map(|t| t.iter().filter_map(|t| t["number"].as_i64()).collect()).unwrap_or_default();
                    // the words narrowed the list; the picked tools are named by their place in the file
                    let words = if pick.is_some() { "" } else { only };
                    let got = camjob::library_with_carveco_picked(&library(), &db, words, pick.as_deref(), &taken).map_err(|e| invalid("only", e))?;
                    if !got.added.is_empty() {
                        user_storage::set(LIBRARY, &got.library.to_string())?;
                    }
                    if from_list {
                        // the list again, as a new one so that nothing stays selected: what came in is now marked
                        view.list += 1;
                        show_carveco(&Tree::new(&library(), &db, only), &view)?;
                    }
                    let picked = if pick.is_some() {
                        format!("{} of the {} tools in {file} picked", got.matched, db.tools.len())
                    } else if only.is_empty() {
                        format!("{} tools in {file}", db.tools.len())
                    } else {
                        format!("{} of the {} tools in {file} match `{only}`", got.matched, db.tools.len())
                    };
                    let numbers = got.added.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
                    extra.push(("CarveCo import".into(), match got.added.len() {
                        0 => format!("{picked}; nothing new for the library"),
                        n => format!("{picked}; {n} put in the library as tools {numbers}, in mm"),
                    }));
                    if !got.left_out.is_empty() {
                        extra.push(("Left out".into(), camjob::left_out_text(&got.left_out)));
                        // nothing of the file came in and there is nothing else to add: say why, not that the library is empty
                        if got.added.is_empty() && library().as_array().map_or(true, Vec::is_empty) {
                            return Err(PluginError::Unsupported(format!("nothing came in from {file}: {}", camjob::left_out_text(&got.left_out))));
                        }
                    }
                    reply["imported"] = json!(got.added);
                    reply["matched"] = json!(got.matched);
                    reply["left_out"] = json!(got.left_out.len());
                }
                let all = library();
                let n = all.as_array().map_or(0, Vec::len);
                if n == 0 {
                    return Err(PluginError::Unsupported("the tool library is empty: set the tools up in one design, then press Save tools; or name a CarveCo .tdb file to bring tools in from".into()));
                }
                let added = camjob::add_from_library(&mut job, &all);
                if added > 0 {
                    save(&job)?;
                }
                extra.push(("Tool library".into(), format!("{added} added; it holds tools {}", camjob::library_numbers(&all))));
                reply["added"] = json!(added);
                reply["library"] = json!(n);
            }
            // The tool's way through the job, drawn in the model as a 3D sketch.
            "toolpath" => {
                control::progress(0.1, "Computing toolpaths");
                let all = build(&job)?.map_err(build_error)?;
                control::progress(0.5, "Drawing the toolpath");
                let doc = run("document.inspect", json!({"measure": false, "sketches": false, "timeline": false, "bodies": false}))?;
                let old = doc["sketches"].as_array().map_or(false, |s| s.iter().any(|s| s["name"] == TOOLPATH));
                if old {
                    run("timeline.delete", json!({"feature": TOOLPATH}))?;
                }
                run("sketch.create3d", json!({"name": TOOLPATH}))?;
                // one straight stroke for each move: a longer stroke is drawn as a smooth curve
                // (pasted a few thousand at a time, so that they are not all held at once)
                let mut strokes = Vec::new();
                let paste = |strokes: &mut Vec<Value>| run("sketch.paste_ink", json!({"strokes": std::mem::take(strokes), "sketch": TOOLPATH}));
                let mut moves = 0;
                // every sheet is cut at the same place on the machine; drawn, they lie side by side along X
                let (mut along, mut last) = (0.0, 0.0);
                for b in &all.built {
                    // the bottom of a board is drawn where it is in the design, under its top
                    if b.underside.is_some() {
                        along = last;
                    }
                    for (rapid, pts) in &b.path {
                        let (color, diameter) = if *rapid { RAPID_INK } else { CUT_INK };
                        // the path has Z0 on the top of the stock; a carved model's top is not at the design's Z 0
                        let lifted: Vec<[f64; 3]> = pts.iter().map(|p| { let q = b.placed(*p); [q[0] + along, q[1], q[2]] }).collect();
                        moves += lifted.len().saturating_sub(1);
                        for w in lifted.windows(2) {
                            strokes.push(json!({"points": w, "diameter": diameter, "color": color}));
                            if strokes.len() >= STROKES {
                                paste(&mut strokes)?;
                            }
                        }
                    }
                    // where the job sits: the stock's edge when its size is given, and the program's X0 Y0 when it is not the sketch's
                    let line = |a: [f64; 2], c: [f64; 2], ink: ([u8; 3], f64)| json!({"points": [[a[0] + along, a[1], b.model_top], [c[0] + along, c[1], b.model_top]], "diameter": ink.1, "color": ink.0});
                    let d = &b.datum;
                    last = along;
                    if d.sized && b.underside.is_none() {
                        let [x0, y0, x1, y1] = d.stock;
                        for (a, c) in [([x0, y0], [x1, y0]), ([x1, y0], [x1, y1]), ([x1, y1], [x0, y1]), ([x0, y1], [x0, y0])] {
                            strokes.push(line(a, c, STOCK_INK));
                        }
                    }
                    if (d.sized || d.origin != [0.0, 0.0]) && b.underside.is_none() {
                        let [ox, oy] = d.origin;
                        strokes.push(line([ox, oy], [ox + 15.0, oy], ORIGIN_INK));
                        strokes.push(line([ox, oy], [ox, oy + 15.0], ORIGIN_INK));
                    }
                    along += d.stock[2] - d.stock[0] + SHEET_GAP;
                }
                if !strokes.is_empty() {
                    paste(&mut strokes)?;
                }
                run("sketch.finish", json!({}))?;
                // pasted strokes are left selected, which hides their colours
                run("select.clear", json!({}))?;
                extra = all.rows();
                let mut side = if all.many_sheets { format!(" The {} sheets are drawn side by side along X; each is cut at the first one's place on the machine.", all.built.iter().filter(|b| b.underside.is_none()).count()) } else { String::new() };
                if all.built.iter().any(|b| b.underside.is_some()) {
                    side.push_str(" The bottom's cuts are drawn from the board's bottom face, where they are in the design.");
                }
                extra.push(("Shown".into(), format!("sketch {TOOLPATH}: {moves} moves, cuts in orange and rapid moves in blue. Hide or delete it in the Browser.{side}")));
                reply = json!({"sketch": TOOLPATH, "moves": moves, "warnings": all.warnings()});
                if all.many() {
                    reply["sheets"] = all.sheets_reply();
                }
            }
            "write" => {
                control::progress(0.1, "Computing toolpaths");
                let all = build(&job)?.map_err(build_error)?;
                control::progress(0.9, "Writing the files");
                let (mut pictures, mut cut_pictures) = (Vec::new(), Vec::new());
                for b in &all.built {
                    for (name, text) in &b.files {
                        files::write_file("gcode", name, text.as_bytes())?;
                    }
                    files::write_file("gcode", &b.picture_file(), b.picture.as_bytes())?;
                    // the board as the simulation leaves it
                    files::write_file("gcode", &b.cut_picture_file(), &b.cut_picture())?;
                    pictures.push(b.picture_file());
                    cut_pictures.push(b.cut_picture_file());
                }
                let names = all.files();
                extra = all.rows();
                extra.push(("Written".into(), format!("{}, {} and {}", names.join(", "), pictures.join(", "), cut_pictures.join(", "))));
                let b = &all.built[0];
                reply = json!({"files": names, "picture": pictures[0], "cut_picture": cut_pictures[0], "simulated": simulated_of(b), "lines": all.lines(), "minutes": all.minutes(), "tool_changes": all.built.iter().map(|b| b.program.tool_changes).sum::<usize>(), "warnings": all.warnings(), "limits": limits_of(b)});
                if !all.turned.is_empty() {
                    reply["turned"] = json!(all.turned);
                }
                if all.many() {
                    reply["sheets"] = all.sheets_reply();
                    reply["pictures"] = json!(pictures);
                    reply["cut_pictures"] = json!(cut_pictures);
                }
            }
            _ => return Err(invalid("entry", format!("no entry `{entry}`"))),
        }
        show(&job, &extra)?;
        reply["ops"] = json!(job["ops"].as_array().map_or(0, Vec::len));
        reply["tools"] = json!(job["tools"].as_array().map_or(0, Vec::len));
        Ok(reply.to_string())
    }
}

/// `runtime.ui` of plugin.json as the typed declarations, so the two cannot disagree.
fn declarations() -> Declarations {
    let manifest: Value = serde_json::from_str(MANIFEST).expect("plugin.json");
    let opt = |v: &Value| v.as_str().map(String::from);
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let button = |b: &Value| ButtonSpec { label: s(&b["label"]), icon: opt(&b["icon"]), entry: s(&b["entry"]) };
    let widget = |w: &Value| -> Widget {
        if let Some(children) = w["group"].as_array() {
            Widget::Group(children.iter().map(|c| c.as_u64().unwrap_or(0) as u32).collect())
        } else if let Some(tabs) = w["tabs"].as_array() {
            Widget::Tabs(tabs.iter().map(|t| Tab { label: s(&t["label"]), child: t["child"].as_u64().unwrap_or(0) as u32 }).collect())
        } else if let Some(buttons) = w["toolbar"].as_array() {
            Widget::Toolbar(buttons.iter().map(button).collect())
        } else if w["button"].is_object() {
            Widget::Button(button(&w["button"]))
        } else if w["table"].is_object() {
            let t = &w["table"];
            Widget::Table(TableSpec {
                bind: s(&t["bind"]),
                row_id: s(&t["row_id"]),
                columns: t["columns"].as_array().map(Vec::as_slice).unwrap_or_default().iter().map(|c| Column { key: s(&c["key"]), label: s(&c["label"]), unit: opt(&c["unit"]) }).collect(),
                select: match t["select"].as_str() {
                    Some("single") => SelectionMode::Single,
                    Some("multi") => SelectionMode::Multi,
                    _ => SelectionMode::None,
                },
                on_select: opt(&t["on_select"]),
                on_edit: opt(&t["on_edit"]),
            })
        } else {
            Widget::Text(s(&w["text"]))
        }
    };
    let ui = &manifest["runtime"]["ui"];
    let panels = ui["panels"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|p| PanelSpec {
            id: s(&p["id"]),
            title: s(&p["title"]),
            zones: p["zones"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(|z| match z.as_str() {
                    Some("left") => DockZone::Left,
                    Some("bottom") => DockZone::Bottom,
                    _ => DockZone::Right,
                })
                .collect(),
            layout: Layout {
                root: p["layout"]["root"].as_u64().unwrap_or(0) as u32,
                nodes: p["layout"]["nodes"].as_array().map(Vec::as_slice).unwrap_or_default().iter().map(|n| Node { widget: widget(&n["widget"]) }).collect(),
            },
        })
        .collect();
    Declarations { ui_version: ui["ui_version"].as_u64().unwrap_or(1) as u32, panels, workspaces: vec![] }
}

impl exports::craft::plugin::ui_provider::Guest for Plugin {
    fn describe() -> Declarations {
        declarations()
    }
    fn on_event(_event: UiEvent) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_enter(_workspace: String) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_exit(_workspace: String) -> Result<(), PluginError> {
        Ok(())
    }
}

/// Lists the design's tools by name in the operations' forms, hides what does not apply, and says
/// what the figures come to. It answers in 250 ms at most, so it reads names only.
impl exports::craft::plugin::dialog_provider::Guest for Plugin {
    fn update_fields(entry: String, values: String) -> Result<String, PluginError> {
        let values: Value = serde_json::from_str(&values).unwrap_or_default();
        let job = camjob::normalise(&run("storage.get", json!({}))?["document"].take());
        let sketches = if entry == "relief" { sketch_names()? } else { Vec::new() };
        let manifest: Value = serde_json::from_str(MANIFEST).unwrap_or_default();
        let form = manifest["runtime"]["entries"].as_array().and_then(|es| es.iter().find(|e| e["name"].as_str() == Some(&entry)));
        let keys: Vec<String> = form.and_then(|f| f["input_schema"]["properties"].as_object()).map(|p| p.keys().cloned().collect()).unwrap_or_default();
        Ok(camjob::form_hook(&entry, &job, &values, &sketches, &keys).to_string())
    }
}

export!(Plugin);
