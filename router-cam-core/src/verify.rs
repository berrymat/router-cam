//! Check a finished G-code program by reading its text back, independently of
//! the code that wrote it. Returns the problems found; none means it passed.
//!
//!  - only codes this tool is meant to write appear
//!  - the spindle is on and a feed rate is set before the first cut
//!  - sideways rapids happen only at or above the safe height
//!  - a rapid goes down into the stock only where an earlier cut already went deeper
//!  - no move goes deeper than the stock thickness plus the allowed overcut
//!  - every cut stays within the stock outline plus a margin
//!  - the program stops the spindle and ends
//!  - with a machine's travel given: the program's moves, rapids included, span
//!    no more than that travel in X, Y and Z (where the stock sits on the table
//!    is not known here, so this is "can it fit", not "does it fit where clamped")
//!
//! Heights are judged from the top of the stock: `top` is the Z of that top in
//! the program (0 when Z is zeroed on the stock, the thickness when on the bed).

const EPS: f64 = 0.003;
// M9 (coolant off) is never written here; Onefinity's own files end with it
const ALLOWED: [&str; 15] = ["G0", "G1", "G2", "G3", "G17", "G20", "G21", "G53", "G90", "M2", "M3", "M5", "M6", "M9", "M30"];

#[derive(Debug, Clone)]
pub struct Limits {
    pub safe_z: f64,
    pub thickness: f64,
    pub max_overcut: f64,
    /// min x, min y, max x, max y of the stock
    pub bounds: [f64; 4],
    pub margin: f64,
    /// Z of the top of the stock in the program's coordinates.
    pub top: f64,
    /// The machine's travel in X, Y and Z, when it is to be checked.
    pub travel: Option<[f64; 3]>,
}

/// Split a line into (letter, number) words, dropping (comments).
fn words(raw: &str) -> Vec<(char, f64)> {
    let mut text = String::new();
    let mut depth = 0;
    for c in raw.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            c if depth == 0 && !c.is_whitespace() => text.push(c.to_ascii_uppercase()),
            _ => {}
        }
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_alphabetic() {
            let letter = chars[i];
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.' || chars[j] == '-') {
                j += 1;
            }
            let value: String = chars[i + 1..j].iter().collect();
            out.push((letter, value.parse::<f64>().unwrap_or(f64::NAN)));
            i = j;
        } else {
            out.push(('?', f64::NAN));
            i += 1;
        }
    }
    out
}

pub fn verify(text: &str, lim: &Limits) -> Vec<String> {
    verify_spanning(text, lim, &mut NOWHERE.clone())
}

/// The least and most of every X, Y and Z some programs move to.
pub type Span = [[f64; 2]; 3];
/// The span of no program yet.
pub const NOWHERE: Span = [[f64::INFINITY, f64::NEG_INFINITY]; 3];

/// `verify` for one of several programs run after each other from the same zero: `span` is how
/// far the ones before went, and is grown by this one. Together they must fit the machine.
pub fn verify_spanning(text: &str, lim: &Limits, span: &mut Span) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    let mut k = 1.0; // file units to mm
    let (mut x, mut y, mut z): (Option<f64>, Option<f64>, Option<f64>) = (None, None, None);
    let mut modal = "";
    let mut spindle = false;
    let mut feed: Option<f64> = None;
    let mut ended = false;
    // (a big program has hundreds of thousands: 32 bits are to a few hundred-thousandths of a mm)
    let mut cuts: Vec<[f32; 5]> = Vec::with_capacity(text.len() / 32); // x0, y0, x1, y1, depth cleared
    let mut lowest: f64 = 0.0;
    let mut outside = 0usize; // cutting moves off the stock: the first is reported, the rest counted
    let [xmin, ymin, xmax, ymax] = lim.bounds;
    // (Z in `span` is measured from the stock's top)
    let mut reach = |axis: usize, v: f64| span[axis] = [span[axis][0].min(v), span[axis][1].max(v)];

    let cut_depth_at = |cuts: &Vec<[f32; 5]>, px: f64, py: f64| -> f64 {
        let mut best = f64::INFINITY;
        for c in cuts {
            let c = c.map(f64::from);
            let (dx, dy) = (c[2] - c[0], c[3] - c[1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 == 0.0 { 0.0 } else { (((px - c[0]) * dx + (py - c[1]) * dy) / l2).clamp(0.0, 1.0) };
            if (px - (c[0] + t * dx)).hypot(py - (c[1] + t * dy)) < 0.02 {
                best = best.min(c[4]);
            }
        }
        best
    };

    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        // the longest stage of a job of many cuts; a check given up on has not passed
        if n % 16 == 0 && crate::camjob::stopping() {
            return vec![crate::camjob::STOPPED.to_string()];
        }
        if raw.trim() == "%" {
            continue; // the start and end marker
        }
        let ws = words(raw);
        if ws.is_empty() {
            continue;
        }
        if ended {
            problems.push(format!("line {n}: code after the end of the program"));
            break;
        }
        let codes: Vec<String> = ws
            .iter()
            .filter(|(l, _)| *l == 'G' || *l == 'M')
            .map(|(l, v)| if v.fract() == 0.0 { format!("{l}{}", *v as i64) } else { format!("{l}{v}") })
            .collect();
        let has = |c: &str| codes.iter().any(|x| x == c);
        let bad: Vec<&String> = codes.iter().filter(|c| !ALLOWED.contains(&c.as_str())).collect();
        if !bad.is_empty() || ws.iter().any(|(l, v)| !"GMXYZFSTIJ".contains(*l) || v.is_nan()) {
            problems.push(format!("line {n}: unexpected code in `{}`", raw.trim()));
        }
        let val = |l: char| ws.iter().find(|(c, _)| *c == l).map(|(_, v)| *v);
        if has("G20") {
            k = 25.4;
        }
        if has("G21") {
            k = 1.0;
        }
        if has("M3") {
            spindle = true;
        }
        if has("M5") {
            spindle = false;
        }
        if has("M6") {
            // a tool change takes the machine away: where it stands afterwards is not known
            (x, y, z) = (None, None, None);
        }
        if has("M6") && ws.iter().any(|(l, _)| *l == 'T') {
            problems.push(format!("line {n}: T and M6 on one line; the Redline controller needs them on separate lines"));
        }
        if has("M2") || has("M30") {
            ended = true;
            if spindle {
                problems.push(format!("line {n}: program ends with the spindle running"));
            }
            continue;
        }
        if let Some(f) = val('F') {
            feed = Some(f * k);
        }
        if has("G53") {
            if val('Z') != Some(0.0) || val('X').is_some() || val('Y').is_some() {
                problems.push(format!("line {n}: G53 used for something other than a full Z retract"));
            }
            z = None;
            continue;
        }
        if has("G0") {
            modal = "G0";
        }
        if has("G1") {
            modal = "G1";
        }
        if has("G2") {
            modal = "G2";
        }
        if has("G3") {
            modal = "G3";
        }
        if val('X').is_none() && val('Y').is_none() && val('Z').is_none() {
            continue;
        }
        let nx = val('X').map(|v| v * k).or(x);
        let ny = val('Y').map(|v| v * k).or(y);
        let nz = val('Z').map(|v| v * k - lim.top).or(z);
        for (axis, v) in [nx, ny, nz].into_iter().enumerate() {
            if let Some(v) = v {
                reach(axis, v);
            }
        }
        let moved_xy = nx != x || ny != y;

        match modal {
            "G0" => {
                if moved_xy && z.map_or(false, |z| z < lim.safe_z - EPS) {
                    problems.push(format!("line {n}: sideways rapid at Z{:.3}, below safe height {}", z.unwrap() + lim.top, lim.safe_z + lim.top));
                }
                if moved_xy && nz.map_or(false, |z| z < lim.safe_z - EPS) {
                    problems.push(format!("line {n}: rapid moves sideways and down together"));
                }
                if let Some(tz) = nz {
                    if tz < -EPS && !moved_xy {
                        match (nx, ny) {
                            (Some(px), Some(py)) => {
                                if cut_depth_at(&cuts, px, py) > tz - EPS {
                                    problems.push(format!("line {n}: rapid down to Z{:.3} where nothing has been cut that deep", tz + lim.top));
                                }
                            }
                            _ => problems.push(format!("line {n}: rapid into the stock before any XY position")),
                        }
                    }
                }
            }
            "G1" => {
                if !spindle {
                    problems.push(format!("line {n}: cutting move with the spindle off"));
                }
                if feed.map_or(true, |f| f <= 0.0) {
                    problems.push(format!("line {n}: cutting move with no feed rate"));
                }
                match (nx, ny, nz) {
                    (Some(ex), Some(ey), Some(ez)) => {
                        let zs = z.unwrap_or(ez);
                        let (sx, sy) = (x.unwrap_or(ex), y.unwrap_or(ey));
                        // a straight plunge clears down to its bottom; a sloped move
                        // only counts as clearing to its shallow end
                        let vertical = sx == ex && sy == ey;
                        cuts.push([sx, sy, ex, ey, if vertical { zs.min(ez) } else { zs.max(ez) }].map(|v| v as f32));
                        if zs.min(ez) < 0.0 {
                            for (px, py) in [(sx, sy), (ex, ey)] {
                                let m = lim.margin;
                                if !(xmin - m <= px && px <= xmax + m && ymin - m <= py && py <= ymax + m) {
                                    if outside == 0 {
                                        problems.push(format!("line {n}: cut at X{px:.2} Y{py:.2} is outside the stock"));
                                    }
                                    outside += 1;
                                    break;
                                }
                            }
                        }
                    }
                    _ => problems.push(format!("line {n}: cutting move before X, Y and Z are all known")),
                }
            }
            "G2" | "G3" => {
                if !spindle {
                    problems.push(format!("line {n}: cutting move with the spindle off"));
                }
                if feed.map_or(true, |f| f <= 0.0) {
                    problems.push(format!("line {n}: cutting move with no feed rate"));
                }
                match (x, y, z, nx, ny, nz) {
                    (Some(sx), Some(sy), Some(zs), Some(ex), Some(ey), Some(ez)) => {
                        let (cx, cy) = (sx + val('I').unwrap_or(0.0) * k, sy + val('J').unwrap_or(0.0) * k);
                        let (r0, r1) = ((sx - cx).hypot(sy - cy), (ex - cx).hypot(ey - cy));
                        if zs != ez {
                            problems.push(format!("line {n}: arc with a Z move"));
                        } else if val('I').is_none() && val('J').is_none() {
                            problems.push(format!("line {n}: arc with no centre (I, J)"));
                        } else if r0 < 0.05 || (r0 - r1).abs() > 0.005 {
                            problems.push(format!("line {n}: arc end is not on its circle (radius {r0:.3} at the start, {r1:.3} at the end)"));
                        } else if !moved_xy {
                            problems.push(format!("line {n}: arc that ends where it starts"));
                        } else {
                            // walk the arc in short straight steps and check each as a cut
                            let (a0, a1) = ((sy - cy).atan2(sx - cx), (ey - cy).atan2(ex - cx));
                            let turn = std::f64::consts::TAU;
                            let sweep = if modal == "G3" { (a1 - a0).rem_euclid(turn) } else { -(a0 - a1).rem_euclid(turn) };
                            let steps = (sweep.abs() / (2.0 * (1.0 - (0.01 / r0).min(1.0)).acos()).max(0.01)).ceil().max(1.0) as usize;
                            let m = lim.margin;
                            let (mut px, mut py) = (sx, sy);
                            for i in 1..=steps {
                                let a = a0 + sweep * i as f64 / steps as f64;
                                let (qx, qy) = if i == steps { (ex, ey) } else { (cx + r0 * a.cos(), cy + r0 * a.sin()) };
                                cuts.push([px, py, qx, qy, zs].map(|v| v as f32));
                                reach(0, qx);
                                reach(1, qy);
                                if zs < 0.0 && !(xmin - m <= qx && qx <= xmax + m && ymin - m <= qy && qy <= ymax + m) {
                                    if outside == 0 {
                                        problems.push(format!("line {n}: cut at X{qx:.2} Y{qy:.2} is outside the stock"));
                                    }
                                    outside += 1;
                                    break;
                                }
                                (px, py) = (qx, qy);
                            }
                        }
                    }
                    _ => problems.push(format!("line {n}: cutting move before X, Y and Z are all known")),
                }
            }
            _ => problems.push(format!("line {n}: move with no G0 or G1 in effect")),
        }

        if let Some(v) = nz {
            lowest = lowest.min(v);
        }
        (x, y, z) = (nx, ny, nz);
        if problems.len() > 25 {
            problems.push("stopped after 25 problems".into());
            break;
        }
    }

    if lowest < -(lim.thickness + lim.max_overcut) - EPS {
        problems.push(format!(
            "deepest move Z{:.3} is below the stock ({} mm) by more than the {} mm allowed",
            lowest + lim.top,
            lim.thickness,
            lim.max_overcut
        ));
    }
    if outside > 1 {
        problems.push(format!("{outside} cutting moves in all are outside the stock"));
    }
    if !ended {
        problems.push("program has no M2 end".into());
    }
    if let Some(travel) = lim.travel {
        for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
            let need = span[axis][1] - span[axis][0];
            if need.is_finite() && need > travel[axis] + EPS {
                problems.push(format!(
                    "the program moves over {need:.1} mm in {name} ({} to {}), more than the machine's {} mm of travel",
                    fmt(span[axis][0] + if axis == 2 { lim.top } else { 0.0 }),
                    fmt(span[axis][1] + if axis == 2 { lim.top } else { 0.0 }),
                    fmt(travel[axis])
                ));
            }
        }
    }
    problems
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(String::from).unwrap_or(s)
}
