//! Reads a CarveCo (ArtCAM) tool database, a `.tdb` file, as far as its layout is known.
//!
//! The file is an MFC object archive, little-endian: a 16-bit object count, then that many
//! objects. An object starts with a class tag: `FFFF`, a schema word, a length word and the
//! class's name the first time a class appears, `8000 | index` afterwards (classes and
//! objects are numbered together, from 1, in the order they appear). Text is `FF FE FF`, a
//! length (one byte, or `FF` and a word) and that many UTF-16 units; numbers are 8-byte floats.
//!
//! The layout was worked out from saved files, not from any documentation, and some fields
//! are still unknown: they are stepped over. A tool whose record is not one of those below
//! stops the reading there, since its length is not known; what was read up to it is kept.

/// One tool as the file holds it, in the file's own units.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// The record's class without its prefix, one of `CLASSES`.
    pub class: String,
    pub name: String,
    pub notes: String,
    /// The names of the groups the tool is in, outermost first.
    pub groups: Vec<String>,
    pub diameter: f64,
    pub stepdown: f64,
    /// A distance, not a share of the diameter.
    pub stepover: f64,
    pub rpm: f64,
    pub feed: f64,
    pub plunge: f64,
    /// The unit of the lengths: `INCH`, `MM`, or a code not met yet.
    pub length_unit: u32,
    /// The unit of the feeds: `INCH_PER_MINUTE`, `MM_PER_MINUTE`, or a code not met yet.
    pub rate_unit: u32,
    /// The included angle in degrees of a V-bit, or of a flat conical tool (stored as its half);
    /// of a tapered ball nose the angle of each side from the axis, as it is stored.
    pub angle: Option<f64>,
    /// The radius of a flat conical tool's flat tip: none makes it a plain V-bit.
    pub flat_radius: Option<f64>,
    /// The radius of a tapered ball nose's ball, or of the rounded corners of a radiused end mill
    /// or a bowl bit, or the one a roundover bit leaves; None for any other shaped cutter.
    pub tip_radius: Option<f64>,
}

impl Tool {
    /// How many millimetres one of the tool's length units is, when the unit is known.
    pub fn length_mm(&self) -> Option<f64> {
        match self.length_unit {
            INCH => Some(25.4),
            MM => Some(1.0),
            _ => None,
        }
    }
    /// How many mm/min one of the tool's feed units is, when the unit is known.
    pub fn rate_mm_min(&self) -> Option<f64> {
        match self.rate_unit {
            INCH_PER_MINUTE => Some(25.4),
            MM_PER_MINUTE => Some(1.0),
            _ => None,
        }
    }
}

/// What a file gave: its tools, and why the reading stopped early if it did.
#[derive(Debug, Default, PartialEq)]
pub struct Database {
    pub tools: Vec<Tool>,
    pub stopped: Option<String>,
}

pub const INCH: u32 = 0;
pub const MM: u32 = 1;
// the same cutter saved both ways holds 10.8 under code 4 and 274.32 under code 1
pub const MM_PER_MINUTE: u32 = 1;
pub const INCH_PER_MINUTE: u32 = 4;

/// The tool records whose layout is known.
pub const CLASSES: [&str; 8] =
    ["SlotDrillTool", "BallnoseTool", "VBitTool", "RadiusedSlotDrillTool", "RadiusedConicalTool", "FlatConicalTool", "RaisedPanelCoveTool", "RoundoverTool"];

const PREFIX: &str = "tpmDB_";

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len()).ok_or("the file ends in the middle of a record")?;
        let part = &self.bytes[self.at..end];
        self.at = end;
        Ok(part)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f64(&mut self) -> Result<f64, String> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(f64::from_le_bytes(a))
    }
    fn text(&mut self) -> Result<String, String> {
        if self.take(3)? != [0xff, 0xfe, 0xff] {
            return Err("a text field does not start as expected".into());
        }
        let mut n = self.u8()? as usize;
        if n == 0xff {
            n = self.u16()? as usize;
            if n == 0xffff {
                return Err("a text field is longer than this reader handles".into());
            }
        }
        let b = self.take(n * 2)?;
        let units: Vec<u16> = b.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Ok(String::from_utf16_lossy(&units))
    }
}

/// Reads a tool database. `Err` when the bytes are not one at all; a file that starts well
/// and then holds something unknown gives the tools before it and says where it stopped.
pub fn parse(bytes: &[u8]) -> Result<Database, String> {
    let mut r = Reader { bytes, at: 0 };
    let count = r.u16().map_err(|_| "the file is empty".to_string())?;
    // index 0 is unused; a class's name where a class took the index, None for an object
    let mut map: Vec<Option<String>> = vec![None];
    let mut db = Database::default();
    let mut groups: Vec<String> = Vec::new();
    for i in 0..count {
        let class = match class_of(&mut r, &mut map) {
            Ok(c) => c,
            Err(e) if i == 0 => return Err(format!("this is not a CarveCo tool database: {e}")),
            Err(e) => {
                db.stopped = Some(e);
                break;
            }
        };
        let Some(kind) = class.strip_prefix(PREFIX) else {
            if i == 0 {
                return Err(format!("this is not a CarveCo tool database: it starts with `{class}`"));
            }
            db.stopped = Some(format!("an unknown record `{class}`"));
            break;
        };
        let read = match kind {
            "GroupStart" => group(&mut r).map(|name| groups.push(name)),
            "GroupEnd" => r.u8().map(|_| {
                groups.pop();
            }),
            _ => tool(&mut r, kind, &groups).map(|t| db.tools.push(t)),
        };
        if let Err(e) = read {
            db.stopped = Some(e);
            break;
        }
    }
    Ok(db)
}

fn class_of(r: &mut Reader, map: &mut Vec<Option<String>>) -> Result<String, String> {
    let tag = r.u16()?;
    let name = if tag == 0xffff {
        let _schema = r.u16()?;
        let n = r.u16()? as usize;
        let name = String::from_utf8_lossy(r.take(n)?).into_owned();
        map.push(Some(name.clone()));
        name
    } else if tag & 0x8000 != 0 {
        let index = (tag & 0x7fff) as usize;
        map.get(index).cloned().flatten().ok_or("a record refers to a class the file has not named")?
    } else {
        return Err("a record does not start with a class".into());
    };
    map.push(None);
    Ok(name)
}

fn group(r: &mut Reader) -> Result<String, String> {
    let _version = r.u8()?;
    let name = r.text()?;
    let _description = r.text()?;
    let _unknown = r.u32()?;
    Ok(name)
}

fn tool(r: &mut Reader, kind: &str, groups: &[String]) -> Result<Tool, String> {
    if !CLASSES.contains(&kind) {
        return Err(format!("a tool type this reader does not know, `{kind}`"));
    }
    let version = r.u8()?;
    if version != 5 {
        return Err(format!("a tool saved in a layout this reader does not know (version {version})"));
    }
    let _unknown = r.u32()?;
    let name = r.text()?;
    let length_unit = r.u32()?;
    let diameter = r.f64()?;
    let stepdown = r.f64()?;
    let notes = r.text()?;
    let stepover = r.f64()?;
    let rpm = r.f64()?;
    let feed = r.f64()?;
    let plunge = r.f64()?;
    let rate_unit = r.u32()?;
    // a byte that is 3 in every tool met, six numbers that hold a shaped cutter's sizes
    // (none for the plain types), two words, the radius, more unknown bytes
    r.take(1)?;
    let mut shape = [0.0; 6];
    for s in shape.iter_mut() {
        *s = r.f64()?;
    }
    r.take(8)?;
    let _radius = r.f64()?;
    r.take(13)?;
    let (mut angle, mut flat_radius, mut tip_radius) = (None, None, None);
    match kind {
        "VBitTool" => angle = Some(r.f64()?),
        "RadiusedSlotDrillTool" => {
            tip_radius = Some(r.f64()?);
        }
        "RadiusedConicalTool" => {
            angle = Some(r.f64()?);
            r.u8()?;
            tip_radius = Some(r.f64()?);
        }
        "FlatConicalTool" => {
            angle = Some(r.f64()? * 2.0);
            r.u8()?;
            flat_radius = Some(r.f64()?);
        }
        "RaisedPanelCoveTool" | "RoundoverTool" => {
            r.u8()?;
            // A bowl or core box bit's first number is its corners' radius, its third the width they
            // are on, all of the tool's; the others are 0. One that says more is another shape.
            let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
            // A roundover bit has its radius alone.
            let width = if kind == "RaisedPanelCoveTool" { diameter } else { 0.0 };
            if near(shape[2], width) && [1, 3, 4, 5].iter().all(|i| near(shape[*i], 0.0)) {
                tip_radius = Some(shape[0]);
            }
        }
        _ => {}
    }
    Ok(Tool { class: kind.to_string(), name: name.trim().to_string(), notes, groups: groups.to_vec(), diameter, stepdown, stepover, rpm, feed, plunge, length_unit, rate_unit, angle, flat_radius, tip_radius })
}

/// Writes files in the layout `parse` reads, for tests here and in `camjob`: made-up tools,
/// so no maker's own database has to be kept in the repository.
#[cfg(test)]
pub mod sample {
    pub struct File {
        pub bytes: Vec<u8>,
        classes: Vec<(String, u16)>,
        next: u16,
        count: u16,
        /// The layout version written into each tool: 5 is the one known.
        pub version: u8,
    }

    impl File {
        pub fn new() -> File {
            File { bytes: vec![0, 0], classes: Vec::new(), next: 1, count: 0, version: 5 }
        }
        fn class(&mut self, name: &str) {
            let name = format!("tpmDB_{name}");
            match self.classes.iter().find(|(n, _)| *n == name) {
                Some((_, index)) => self.bytes.extend((0x8000 | index).to_le_bytes()),
                None => {
                    self.bytes.extend([0xff, 0xff, 1, 0]);
                    self.bytes.extend((name.len() as u16).to_le_bytes());
                    self.bytes.extend(name.as_bytes());
                    self.classes.push((name, self.next));
                    self.next += 1;
                }
            }
            self.next += 1;
            self.count += 1;
            self.bytes[..2].copy_from_slice(&self.count.to_le_bytes());
        }
        fn text(&mut self, text: &str) {
            let units: Vec<u16> = text.encode_utf16().collect();
            self.bytes.extend([0xff, 0xfe, 0xff]);
            if units.len() < 255 {
                self.bytes.push(units.len() as u8);
            } else {
                self.bytes.push(0xff);
                self.bytes.extend((units.len() as u16).to_le_bytes());
            }
            for u in units {
                self.bytes.extend(u.to_le_bytes());
            }
        }
        pub fn group(&mut self, name: &str) -> &mut File {
            self.class("GroupStart");
            self.bytes.push(2);
            self.text(name);
            self.text("made up for a test");
            self.bytes.extend(0x20u32.to_le_bytes());
            self
        }
        pub fn end(&mut self) -> &mut File {
            self.class("GroupEnd");
            self.bytes.push(1);
            self
        }
        /// `numbers`: diameter, stepdown, stepover, rpm, feed, plunge. `units`: of the feeds,
        /// then of the lengths. `tail`: what follows the common part (a V-bit's angle; a
        /// radiused tool's radius; a conical tool's half angle and its tip's radius); of a bowl
        /// or a roundover bit, its radius, which is kept elsewhere.
        pub fn tool(&mut self, class: &str, name: &str, notes: &str, numbers: [f64; 6], units: (u32, u32), tail: &[f64]) -> &mut File {
            self.class(class);
            self.bytes.push(self.version);
            self.bytes.extend(1u32.to_le_bytes());
            self.text(name);
            self.bytes.extend(units.1.to_le_bytes());
            self.bytes.extend(numbers[0].to_le_bytes());
            self.bytes.extend(numbers[1].to_le_bytes());
            self.text(notes);
            for n in &numbers[2..] {
                self.bytes.extend(n.to_le_bytes());
            }
            self.bytes.extend(units.0.to_le_bytes());
            self.bytes.push(3);
            // a bowl bit's shape: its corners' radius, 0, the width they are on; a roundover bit's: its radius
            let first = tail.first().copied().unwrap_or(0.0);
            let shape = match class {
                "RaisedPanelCoveTool" => [first, 0.0, numbers[0]],
                "RoundoverTool" => [first, 0.0, 0.0],
                _ => [0.0; 3],
            };
            for n in shape {
                self.bytes.extend(n.to_le_bytes());
            }
            self.bytes.extend([0u8; 32]);
            self.bytes.extend((numbers[0] / 2.0).to_le_bytes());
            self.bytes.extend([0u8; 12]);
            self.bytes.push(1);
            for (i, n) in tail.iter().enumerate().filter(|_| class != "RaisedPanelCoveTool" && class != "RoundoverTool") {
                if i == 1 {
                    self.bytes.push(1);
                }
                self.bytes.extend(n.to_le_bytes());
            }
            if class == "RaisedPanelCoveTool" || class == "RoundoverTool" {
                self.bytes.push(1);
            }
            self
        }
    }

    /// A group with one tool or two of each type the files met held, in inches and inches a minute.
    pub fn five() -> Vec<u8> {
        let mut f = File::new();
        f.group("Test bits")
            .tool("SlotDrillTool", "1/4\" test end mill", "a note", [0.25, 0.125, 0.1, 12000.0, 100.0, 75.0], (4, 0), &[])
            .tool("SlotDrillTool", "1/8\" test end mill", "", [0.125, 0.0625, 0.05, 15000.0, 85.0, 55.0], (4, 0), &[])
            .tool("RadiusedConicalTool", "test tapered ball nose", "", [0.25, 0.032, 0.01, 14000.0, 150.0, 75.0], (4, 0), &[5.0, 0.0625])
            .tool("BallnoseTool", "1/4\" test ball nose", "", [0.25, 0.125, 0.025, 17000.0, 100.0, 55.0], (4, 0), &[])
            .tool("VBitTool", "60 degree test V", &"long ".repeat(60), [0.375, 0.1, 0.09375, 14000.0, 85.0, 40.0], (4, 0), &[60.0])
            .tool("RadiusedSlotDrillTool", "test bowl bit", "", [0.5, 0.1, 0.09, 17000.0, 120.0, 60.0], (4, 0), &[0.1875])
            .tool("RaisedPanelCoveTool", "3/4\" test bowl and tray bit", "", [0.75, 0.125, 0.15, 18000.0, 100.0, 40.0], (4, 0), &[0.25])
            .tool("RoundoverTool", "test roundover bit", "", [0.5, 0.25, 0.06, 18000.0, 60.0, 20.0], (4, 0), &[0.25])
            .tool("FlatConicalTool", "test engraving bit", "", [0.25, 0.125, 0.025, 18000.0, 360.0, 120.0], (4, 0), &[30.0, 0.01])
            .end();
        f.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_each_known_tool_type_to_the_end_of_the_file() {
        let db = parse(&sample::five()).unwrap();
        assert_eq!(db.stopped, None);
        let classes: Vec<&str> = db.tools.iter().map(|t| t.class.as_str()).collect();
        assert_eq!(classes, ["SlotDrillTool", "SlotDrillTool", "RadiusedConicalTool", "BallnoseTool", "VBitTool", "RadiusedSlotDrillTool", "RaisedPanelCoveTool", "RoundoverTool", "FlatConicalTool"]);
        let t = &db.tools[0];
        assert_eq!((t.name.as_str(), t.notes.as_str()), ("1/4\" test end mill", "a note"));
        assert_eq!((t.diameter, t.stepdown, t.stepover, t.rpm, t.feed, t.plunge), (0.25, 0.125, 0.1, 12000.0, 100.0, 75.0));
        assert_eq!((t.length_unit, t.rate_unit), (INCH, INCH_PER_MINUTE));
        assert_eq!(t.groups, ["Test bits"]);
        assert_eq!(t.angle, None);
        // a note of 255 characters or more has a longer length field
        assert_eq!(db.tools[4].notes.len(), 300);
        assert_eq!(db.tools[4].angle, Some(60.0));
        // the tools after the ones with extra fields are still read in step
        assert_eq!((db.tools[5].diameter, db.tools[5].tip_radius), (0.5, Some(0.1875)));
        assert_eq!((db.tools[6].diameter, db.tools[6].tip_radius), (0.75, Some(0.25)));
        assert_eq!((db.tools[7].diameter, db.tools[7].tip_radius), (0.5, Some(0.25)));
    }

    #[test]
    fn groups_nest_and_close() {
        let mut f = sample::File::new();
        f.group("Outer").group("Inner").tool("SlotDrillTool", "a", "", [0.25; 6], (4, 0), &[]).end().tool("SlotDrillTool", "b", "", [0.25; 6], (4, 0), &[]).end();
        let db = parse(&f.bytes).unwrap();
        assert_eq!(db.tools[0].groups, ["Outer", "Inner"]);
        assert_eq!(db.tools[1].groups, ["Outer"]);
    }

    #[test]
    fn refuses_what_is_not_a_tool_database() {
        assert!(parse(b"").unwrap_err().contains("empty"));
        assert!(parse(b"G21\nG90\nM3 S18000\n").unwrap_err().contains("not a CarveCo tool database"));
        assert!(parse(b"SQLite format 3\0").unwrap_err().contains("not a CarveCo tool database"));
    }

    #[test]
    fn keeps_the_tools_before_something_unknown() {
        let mut f = sample::File::new();
        f.group("G").tool("SlotDrillTool", "known", "", [0.25; 6], (4, 0), &[]).tool("OgeeTool", "unknown", "", [0.25; 6], (4, 0), &[]).end();
        let db = parse(&f.bytes).unwrap();
        assert_eq!(db.tools.len(), 1);
        assert!(db.stopped.unwrap().contains("OgeeTool"));

        let mut f = sample::File::new();
        f.group("G").tool("SlotDrillTool", "known", "", [0.25; 6], (4, 0), &[]);
        let cut = &f.bytes[..f.bytes.len() - 20];
        let db = parse(cut).unwrap();
        assert_eq!(db.tools.len(), 0);
        assert!(db.stopped.unwrap().contains("ends in the middle"));
    }

    #[test]
    fn stops_at_a_layout_version_it_does_not_know() {
        let mut f = sample::File::new();
        f.version = 4;
        f.group("G").tool("VBitTool", "old", "", [0.25; 6], (4, 0), &[60.0]).end();
        let db = parse(&f.bytes).unwrap();
        assert!(db.tools.is_empty());
        assert!(db.stopped.unwrap().contains("version 4"));
    }

    #[test]
    fn tools_come_into_the_library_in_millimetres_under_free_numbers() {
        use crate::camjob::{left_out_text, library_with_carveco};
        use serde_json::json;
        let db = parse(&sample::five()).unwrap();
        assert_eq!((db.tools[2].angle, db.tools[2].tip_radius), (Some(5.0), Some(0.0625)));
        let library = json!([{"number": 1, "name": "mine", "kind": "end mill", "diameter": 6.0}, {"number": 3, "name": "also mine", "kind": "end mill", "diameter": 3.0}]);
        let got = library_with_carveco(&library, &db, "", &[]).unwrap();
        assert_eq!(got.added, [2, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(got.matched, 9);
        let all = &got.library;
        let tool = |n: i64| all.as_array().unwrap().iter().find(|t| t["number"] == n).unwrap().clone();
        let t = tool(2);
        assert_eq!(t["name"], "1/4\" test end mill");
        assert_eq!(t["kind"], "end mill");
        assert_eq!(t["diameter"], 6.35);
        assert_eq!(t["stepdown"], 3.175);
        assert_eq!(t["stepover"], 0.4);
        assert_eq!(t["rpm"], 12000);
        assert_eq!(t["feed"], 2540.0);
        assert_eq!(t["plunge"], 1905.0);
        // a tapered one: its stepover is a share of its ball, 0.125 in across
        let t = tool(5);
        assert_eq!((t["kind"].as_str(), t["diameter"].as_f64(), t["tip_radius"].as_f64(), t["taper"].as_f64()), (Some("tapered ball nose"), Some(6.35), Some(1.588), Some(5.0)));
        assert_eq!(t["stepover"], 0.08);
        assert_eq!(tool(6)["kind"], "ball nose");
        assert!(tool(6)["tip_radius"].is_null());
        // 0.025 in a pass on a 0.25 in ball nose is a tenth of the diameter
        assert_eq!(tool(6)["stepover"], 0.1);
        let v = tool(7);
        assert_eq!((v["kind"].as_str(), v["angle"].as_f64(), v["diameter"].as_f64()), (Some("v-bit"), Some(60.0), Some(9.525)));
        // rounded corners, kept in one place for a radiused end mill and in another for a bowl bit
        for (n, d, r) in [(8, 12.7, 4.762), (9, 19.05, 6.35)] {
            let t = tool(n);
            assert_eq!((t["kind"].as_str(), t["diameter"].as_f64(), t["corner_radius"].as_f64()), (Some("bowl bit"), Some(d), Some(r)));
        }
        let t = tool(10);
        assert_eq!((t["kind"].as_str(), t["diameter"].as_f64(), t["round_radius"].as_f64()), (Some("roundover bit"), Some(12.7), Some(6.35)));
        // the user's own tools are untouched, and the list is in number order
        assert_eq!(tool(1)["name"], "mine");
        let numbers: Vec<i64> = all.as_array().unwrap().iter().map(|t| t["number"].as_i64().unwrap()).collect();
        assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(
            left_out_text(&got.left_out),
            "test engraving bit (a flat-tipped engraving bit: no such tool type here)"
        );

        // numbers the design's own tools use are not given out either
        let got = library_with_carveco(&library, &db, "end mill", &[2, 4]).unwrap();
        assert_eq!(got.added, [5, 6]);

        // picked from the list: the tools at those places in the file, and no others
        use crate::camjob::{carveco_list, library_with_carveco_picked};
        let list = carveco_list(&library, &db, "");
        assert_eq!(list.len(), 9);
        assert_eq!(list.iter().map(|l| l.index).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        let at = |name: &str| list.iter().find(|l| l.name == name).unwrap();
        let mill = at("1/4\" test end mill");
        assert_eq!((mill.what.as_str(), mill.note.as_str()), ("6.35 mm end mill", ""));
        assert_eq!((at("test tapered ball nose").what.as_str(), at("test tapered ball nose").note.as_str()), ("6.35 mm, R1.588 tapered ball nose", ""));
        assert_eq!((at("3/4\" test bowl and tray bit").what.as_str(), at("3/4\" test bowl and tray bit").note.as_str()), ("19.05 mm, R6.35 bowl bit", ""));
        assert_eq!((at("test roundover bit").what.as_str(), at("test roundover bit").note.as_str()), ("12.7 mm, R6.35 roundover bit", ""));
        assert_eq!(at("test engraving bit").note, "a flat-tipped engraving bit: no such tool type here");
        assert!(list.iter().any(|l| l.what == "9.525 mm, 60\u{b0} V-bit"), "{list:?}");
        let ball = list.iter().find(|l| l.what == "6.35 mm ball nose").unwrap();
        let got = library_with_carveco_picked(&library, &db, "", Some(&[mill.index, ball.index]), &[]).unwrap();
        assert_eq!((got.added.as_slice(), got.matched), (&[2, 4][..], 2));
        let names: Vec<&str> = got.library.as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&mill.name.as_str()) && names.contains(&ball.name.as_str()) && names.len() == 4, "{names:?}");
        // words narrow the list, and what the library has by name is marked
        assert!(carveco_list(&library, &db, "ball").iter().all(|l| l.name.to_lowercase().contains("ball") || l.group.to_lowercase().contains("ball")));
        assert_eq!(carveco_list(&got.library, &db, "").iter().filter(|l| l.note == "already in the library by name").count(), 2);
        // a tool that cannot come in is left out with its reason when picked
        let got = library_with_carveco_picked(&library, &db, "", Some(&[at("test engraving bit").index]), &[]).unwrap();
        assert!(got.added.is_empty() && got.left_out.len() == 1);

        // a second import of the same file adds nothing
        let again = library_with_carveco(all, &db, "", &[]).unwrap();
        assert_eq!(&again.library, all);
        assert!(again.added.is_empty());
        assert!(left_out_text(&again.left_out).starts_with("8 tools (already in the library by name)"));
    }

    #[test]
    fn metric_tools_and_metric_feeds_come_in_as_they_are() {
        use crate::camjob::library_with_carveco;
        let mut f = sample::File::new();
        f.group("G")
            .tool("SlotDrillTool", "metric", "", [6.0, 3.0, 2.4, 18000.0, 3600.0, 900.0], (MM_PER_MINUTE, MM), &[])
            // lengths in mm with feeds in inches a minute: the two units are set apart
            .tool("BallnoseTool", "mixed", "", [3.175, 0.5, 0.3175, 18000.0, 10.8, 3.6], (INCH_PER_MINUTE, MM), &[])
            .tool("SlotDrillTool", "per second", "", [6.0, 3.0, 2.4, 18000.0, 60.0, 15.0], (0, MM), &[])
            .end();
        let got = library_with_carveco(&serde_json::json!([]), &parse(&f.bytes).unwrap(), "", &[]).unwrap();
        let t = &got.library[0];
        assert_eq!((t["diameter"].as_f64(), t["stepdown"].as_f64(), t["feed"].as_f64(), t["plunge"].as_f64()), (Some(6.0), Some(3.0), Some(3600.0), Some(900.0)));
        let t = &got.library[1];
        assert_eq!((t["diameter"].as_f64(), t["feed"].as_f64(), t["plunge"].as_f64()), (Some(3.175), Some(274.0), Some(91.0)));
        // a unit code not met yet is left out, not guessed at
        assert_eq!(got.added, [1, 2]);
        assert_eq!(got.left_out, [("in units this import does not read yet".to_string(), "per second".to_string())]);
    }

    #[test]
    fn a_cone_without_a_flat_is_a_v_bit_and_shaped_cutters_are_left_out() {
        use crate::camjob::library_with_carveco;
        let mut f = sample::File::new();
        f.group("G")
            .tool("FlatConicalTool", "sharp cone", "", [0.25, 0.125, 0.025, 18000.0, 360.0, 120.0], (4, 0), &[30.0, 0.0])
            .tool("FlatConicalTool", "flat cone", "", [0.25, 0.125, 0.025, 18000.0, 360.0, 120.0], (4, 0), &[30.0, 0.01])
            .tool("RaisedPanelCoveTool", "no sizes", "", [0.75, 0.125, 0.2, 18000.0, 180.0, 60.0], (4, 0), &[0.0])
            .tool("RaisedPanelCoveTool", "core box", "", [0.75, 0.125, 0.2, 18000.0, 180.0, 60.0], (4, 0), &[0.375])
            .tool("RoundoverTool", "round", "", [0.5, 0.25, 0.06, 18000.0, 60.0, 20.0], (4, 0), &[])
            .tool("SlotDrillTool", "after them", "", [0.25; 6], (4, 0), &[])
            .end();
        let db = parse(&f.bytes).unwrap();
        assert_eq!((db.stopped.clone(), db.tools.len()), (None, 6));
        let got = library_with_carveco(&serde_json::json!([]), &db, "", &[]).unwrap();
        assert_eq!(got.added, [1, 2, 3]);
        // a bit rounded all the way in is a ball nose
        assert_eq!((got.library[1]["name"].as_str(), got.library[1]["kind"].as_str(), got.library[1]["diameter"].as_f64()), (Some("core box"), Some("ball nose"), Some(19.05)));
        assert_eq!((got.library[0]["kind"].as_str(), got.library[0]["angle"].as_f64()), (Some("v-bit"), Some(60.0)));
        assert_eq!(got.library[2]["name"], "after them");
        assert_eq!(got.left_out.len(), 3);
    }

    #[test]
    fn words_pick_tools_by_name_and_group_and_a_catalogue_is_refused() {
        use crate::camjob::library_with_carveco;
        let mut f = sample::File::new();
        f.group("Catalogue");
        for material in ["HARDWOOD", "Softwood"] {
            f.group(material);
            for i in 0..60 {
                f.tool("SlotDrillTool", &format!("Bit W{i:03} {material}"), "", [0.25, 0.125, 0.1, 18000.0, 100.0, 50.0], (4, 0), &[]);
            }
            f.end();
        }
        f.end();
        let db = parse(&f.bytes).unwrap();
        let empty = serde_json::json!([]);
        let e = library_with_carveco(&empty, &db, "", &[]).unwrap_err();
        assert!(e.contains("120 tools would come in and there is room for 99"), "{e}");
        assert!(e.contains("Catalogue, HARDWOOD, Softwood"), "{e}");
        // a group's name, in any case
        let got = library_with_carveco(&empty, &db, "hardwood", &[]).unwrap();
        assert_eq!((got.matched, got.added.len()), (60, 60));
        // every word must be there: a name's part and a group
        let got = library_with_carveco(&empty, &db, "w007 softwood", &[]).unwrap();
        assert_eq!(got.added, [1]);
        assert_eq!(got.library[0]["name"], "Bit W007 Softwood");
        let got = library_with_carveco(&empty, &db, "no such thing", &[]).unwrap();
        assert_eq!((got.matched, got.added.len()), (0, 0));
    }

    /// `ROUTER_CAM_WRITE_SAMPLE=/path/to/file.tdb cargo test writes_the_sample` writes the made-up
    /// file the plugin's own test cases read (router-cam/tests/carveco/test-bits.tdb).
    #[test]
    fn writes_the_sample_when_asked() {
        if let Ok(path) = std::env::var("ROUTER_CAM_WRITE_SAMPLE") {
            std::fs::write(path, sample::five()).unwrap();
        }
    }

    /// `ROUTER_CAM_TDB=/path/to/file.tdb ROUTER_CAM_ONLY="words" cargo test a_real_file -- --nocapture`
    /// prints what a real file gives.
    #[test]
    fn a_real_file_when_one_is_named() {
        let Ok(path) = std::env::var("ROUTER_CAM_TDB") else { return };
        let db = parse(&std::fs::read(path).unwrap()).unwrap();
        println!("read {} tools, stopped: {:?}", db.tools.len(), db.stopped);
        match crate::camjob::library_with_carveco(&serde_json::json!([]), &db, &std::env::var("ROUTER_CAM_ONLY").unwrap_or_default(), &[]) {
            Ok(got) => println!("matched {} added {:?}\nleft out: {}\n{:#}", got.matched, got.added, crate::camjob::left_out_text(&got.left_out), got.library),
            Err(e) => println!("refused: {e}"),
        }
    }
}
