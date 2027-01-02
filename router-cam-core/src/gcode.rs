//! Write operations as a G-code program for the Redline controller.
//!
//! The shape follows RealTime CNC's own Vectric post-processor for the
//! controller ("RealtimeCNC V2 (mm)", https://realtimecnc.com/postp/):
//!
//!   %                      start and end marker
//!   G17 G21 G90
//!   G53 G0 Z0              full retract, machine coordinates
//!   T1                     the tool, then M6 on a line of its own: firmware
//!   M6                     1.3.10 and later ignores "T1 M6" on one line
//!   G0 Z<safe>
//!   M3 S18000
//!   ...                    G0 / G1 moves
//!   M5, T2, M6, G0 Z<safe>, M3 S...   at a tool change
//!   M5 ... M2, %           at the end
//!
//! Lines end CR LF as that post's do. Level runs of short straight moves that
//! lie on a circle are written as arcs, G2 (clockwise) and G3, with the centre
//! as I and J measured from the arc's start, as that post writes them; `arcs:
//! false` in the Setup keeps everything as G1. No canned cycles or dwell. The controller stops for M6 only when "Manual" tool
//! change is switched on in its tool settings; otherwise it carries on cutting
//! with the old tool, which is why a job can be written as one file per tool.

use std::fmt::Write;

use crate::path::{Kind, Move, Segment, CLEARANCE};
use crate::sim::Taper;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub number: i64,
    pub name: String,
    pub diameter: f64,
    pub rpm: i64,
    pub feed: f64,
    pub plunge: f64,
    /// A V-bit's whole angle in degrees; None for an end mill.
    pub v_angle: Option<f64>,
    /// A ball nose: a rounded end of the tool's own radius.
    pub ball: bool,
    /// A tapered ball nose: the ball is this one, and a cone runs up from it to `diameter`.
    pub taper: Option<Taper>,
    /// A bowl bit's corner radius: it is flat in the middle and rounded up to `diameter`. 0 for any other tool.
    pub corner: f64,
    /// The radius a roundover bit leaves on an edge, at the rim of its flat tip. 0 for any other tool.
    pub round: f64,
}

#[derive(Clone)]
pub struct Op {
    pub name: String,
    /// What kind of cut it is, for people: "pocket, 6 mm deep".
    pub detail: String,
    pub tool: ToolSpec,
    pub segments: Vec<Segment>,
}

pub struct Setup {
    pub title: String,
    pub safe_z: f64,
    pub notes: Vec<String>,
    /// Write G2/G3 where the path is an arc.
    pub arcs: bool,
    /// Added to every X, Y and Z as it is written: the moves are in the sketch's
    /// coordinates with Z0 on the top of the stock, the program in the job's
    /// (its X0 Y0 may be a corner of the stock, its Z0 the machine bed).
    pub offset: [f64; 3],
    /// The comment saying where the program's zero is.
    pub datum: String,
    /// Written for a machine that changes and measures its tools itself: after each
    /// change the tool goes fully up, then sideways to the work, then down.
    pub atc: bool,
}

/// The usual zero: the sketch's origin, on top of the stock.
pub const DATUM: &str = "Z0 = top of stock. Units: mm";

pub struct Program {
    pub text: String,
    pub cut_mm: f64,
    pub rapid_mm: f64,
    /// Rough running time: cutting at the programmed feeds, rapids at 8 m/min.
    pub minutes: f64,
    pub tool_changes: usize,
    /// How many lines and bytes its text has.
    pub lines: usize,
    pub bytes: usize,
}

const RAPID_RATE: f64 = 8000.0;

fn num(v: f64) -> Decimal {
    Decimal(v, 3)
}

fn num4(v: f64) -> Decimal {
    Decimal(v, 4)
}

/// A number written with this many decimals, as `{:.3}` writes it, except that nothing at all
/// is "0". A big job has millions, and working with whole numbers is much quicker.
pub(crate) struct Decimal(pub f64, pub usize);

impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (v, places) = (self.0, self.1);
        let unit = 10u64.pow(places as u32);
        let x = v.abs() * unit as f64;
        // (right on the border between two numbers, or too big: left to the slow way)
        if !(x < 1e12) || (x.fract() - 0.5).abs() < 1e-3 {
            let s = format!("{v:.places$}");
            return f.write_str(if s.parse::<f64>() == Ok(0.0) { "0" } else { &s });
        }
        let mut n = x.round() as u64;
        if n == 0 {
            return f.write_str("0");
        }
        // the digits from the last to the first
        let (mut text, mut at) = ([b'0'; 24], 24);
        for k in 0.. {
            if k == places {
                at -= 1;
                text[at] = b'.';
            }
            if k > places && n == 0 {
                break;
            }
            at -= 1;
            text[at] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        if v < 0.0 {
            at -= 1;
            text[at] = b'-';
        }
        f.write_str(std::str::from_utf8(&text[at..]).unwrap_or("0"))
    }
}

fn clean(s: &str) -> String {
    s.replace('(', "[").replace(')', "]")
}

/// The longest comment line, in bytes with its brackets. grblHAL refuses a line of more than 256,
/// and every line after it.
const COMMENT_MAX: usize = 120;

/// `text` as comment lines of at most `COMMENT_MAX` bytes, broken at spaces where there are any.
fn comment_lines(text: &str) -> Vec<String> {
    let text = clean(text);
    let max = COMMENT_MAX - 2;
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        // a space just after the last byte that fits is a break too
        let at = if rest[end..].starts_with(' ') { end } else { rest[..end].rfind(' ').filter(|&i| !rest[..i].trim().is_empty()).unwrap_or(end) };
        out.push(format!("({})", rest[..at].trim_end()));
        rest = rest[at..].trim_start();
    }
    if out.is_empty() || !rest.is_empty() {
        out.push(format!("({rest})"));
    }
    out
}

/// How far an arc may stray from the straight moves it replaces: at their ends,
/// and at the middle of each. The paths are flattened to 0.005 mm, so a true
/// arc passes both; a polygon that only happens to have its corners on a circle
/// fails the second.
const ARC_AT_POINT: f64 = 0.006;
const ARC_AT_MIDDLE: f64 = 0.011;
const ARC_MAX_SWEEP: f64 = 3.0; // radians: under half a turn, so the centre's side is never in doubt
const ARC_MIN_MOVES: usize = 3;

struct Arc {
    r: f64,
    ccw: bool,
    sweep: f64,
}

/// The circle through the first, middle and last of `pts`, if every point and
/// every straight move between them lies on it.
fn fit_arc(pts: &[[f64; 2]]) -> Option<Arc> {
    let (a, b, c) = (pts[0], pts[pts.len() / 2], pts[pts.len() - 1]);
    let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let sq = |p: [f64; 2]| p[0] * p[0] + p[1] * p[1];
    let cx = (sq(a) * (b[1] - c[1]) + sq(b) * (c[1] - a[1]) + sq(c) * (a[1] - b[1])) / d;
    let cy = (sq(a) * (c[0] - b[0]) + sq(b) * (a[0] - c[0]) + sq(c) * (b[0] - a[0])) / d;
    let r = (a[0] - cx).hypot(a[1] - cy);
    if !(0.2..=5000.0).contains(&r) {
        return None;
    }
    let mut sweep = 0.0;
    let mut turn = 0.0;
    for w in pts.windows(2) {
        let (p, q) = (w[0], w[1]);
        if ((q[0] - cx).hypot(q[1] - cy) - r).abs() > ARC_AT_POINT {
            return None;
        }
        let half = (q[0] - p[0]).hypot(q[1] - p[1]) / 2.0;
        if half < 1e-9 || half >= r || r - (r * r - half * half).sqrt() > ARC_AT_MIDDLE {
            return None;
        }
        let cross = (p[0] - cx) * (q[1] - cy) - (p[1] - cy) * (q[0] - cx);
        if cross * turn < 0.0 {
            return None; // doubles back
        }
        turn = cross;
        sweep += 2.0 * (half / r).asin();
    }
    (sweep <= ARC_MAX_SWEEP).then_some(Arc { r, ccw: turn > 0.0, sweep })
}

struct Writer {
    out: String,
    /// Keep the text, or only count it?
    keep: bool,
    lines: usize,
    bytes: usize,
    offset: [f64; 3],
    pos: [Option<f64>; 3],
    feed: Option<f64>,
    cut_mm: f64,
    rapid_mm: f64,
    minutes: f64,
}

impl Writer {
    fn comment(&mut self, text: &str) {
        for l in comment_lines(text) {
            self.line(&l);
        }
    }

    fn line(&mut self, s: &str) {
        self.lines += 1;
        self.bytes += s.len() + 2;
        if self.keep {
            self.out.push_str(s);
            self.out.push_str("\r\n");
        }
    }

    fn go(&mut self, g: &str, x: Option<f64>, y: Option<f64>, z: Option<f64>, feed: Option<f64>) {
        let target = [x.or(self.pos[0]), y.or(self.pos[1]), z.or(self.pos[2])];
        let mut words = String::from(g);
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            if let Some(t) = target[i] {
                if self.pos[i].map_or(true, |p| (t - p).abs() > 1e-9) {
                    let _ = write!(words, " {axis}{}", num(t + self.offset[i]));
                }
            }
        }
        if words.len() == g.len() {
            return;
        }
        if let Some(f) = feed {
            if self.feed != Some(f) {
                let _ = write!(words, " F{f:.0}");
                self.feed = Some(f);
            }
        }
        if let ([Some(a), Some(b), Some(c)], [Some(d), Some(e), Some(f)]) = (self.pos, target) {
            let len = ((d - a).powi(2) + (e - b).powi(2) + (f - c).powi(2)).sqrt();
            if g == "G0" {
                self.rapid_mm += len;
                self.minutes += len / RAPID_RATE;
            } else {
                self.cut_mm += len;
                self.minutes += len / self.feed.unwrap_or(1.0).max(1.0);
            }
        }
        self.pos = target;
        self.line(&words);
    }

    /// An arc from where the tool is to (x, y) at the same height. The centre is
    /// worked out again from the rounded ends, so both are the same distance
    /// from it to the last digit written.
    fn arc(&mut self, arc: &Arc, x: f64, y: f64, feed: f64) {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        let (sx, sy) = (round(self.pos[0].unwrap() + self.offset[0]), round(self.pos[1].unwrap() + self.offset[1]));
        let (ex, ey) = (round(x + self.offset[0]), round(y + self.offset[1]));
        let (dx, dy) = (ex - sx, ey - sy);
        let chord = dx.hypot(dy);
        let h = (arc.r * arc.r - chord * chord / 4.0).max(0.0).sqrt();
        // the centre is to the left of the way along a counter-clockwise arc
        let side = if arc.ccw { 1.0 } else { -1.0 };
        let (cx, cy) = ((sx + ex) / 2.0 - side * dy / chord * h, (sy + ey) / 2.0 + side * dx / chord * h);
        let mut words = format!("{} X{} Y{} I{} J{}", if arc.ccw { "G3" } else { "G2" }, num(ex), num(ey), num4(cx - sx), num4(cy - sy));
        if self.feed != Some(feed) {
            let _ = write!(words, " F{feed:.0}");
            self.feed = Some(feed);
        }
        let len = arc.r * arc.sweep;
        self.cut_mm += len;
        self.minutes += len / feed.max(1.0);
        self.pos[0] = Some(x);
        self.pos[1] = Some(y);
        self.line(&words);
    }

    fn retract_full(&mut self) {
        self.line("G53 G0 Z0");
        self.pos[2] = None; // machine coordinates: height above the work unknown
    }
}

/// The most bytes a G-code file may have: the host writes files of at most 1 MiB.
pub const MAX_FILE: usize = 1_000_000;

/// `ops` as programs of about `1 / n` of their moves each, to be run one after the other with
/// the same tool and zeros. A long cut is ended where a part is full. The next part comes down
/// at cutting speed where that one stopped, which the tool has cut already, and goes on.
pub fn split(ops: &[Op], n: usize) -> Vec<Vec<Op>> {
    let mut out = Vec::new();
    split_each(ops, n, |part| out.push(part));
    out
}

/// `split`, giving each part in turn to `done`: a big job's parts need not all be held at once.
pub fn split_each(ops: &[Op], n: usize, mut done: impl FnMut(Vec<Op>)) {
    let total: usize = ops.iter().flat_map(|o| &o.segments).map(|s| s.moves.len()).sum();
    let full = total.div_ceil(n.max(1)).max(2);
    // (a part that carries on a cut begins with a move of its own: room for those, or the last
    // few moves of a big job would need a part to themselves)
    let full = full + n.min(full / 100);
    let mut part: Vec<Op> = Vec::new();
    let (mut moves, mut at): (usize, Option<Move>) = (0, None);
    for op in ops {
        let empty = || Op { name: op.name.clone(), detail: op.detail.clone(), tool: op.tool.clone(), segments: Vec::new() };
        let mut now = empty();
        for seg in &op.segments {
            // what is left of the cut: a move to start from, when it needs one, and the rest
            let (mut head, mut rest, mut link, mut approach_z) = (None, &seg.moves[..], seg.link, seg.approach_z);
            let cut = |head: Option<Move>, moves: &[Move], link: bool, approach_z: f64| {
                let mut all = Vec::with_capacity(moves.len() + 1);
                all.extend(head);
                all.extend_from_slice(moves);
                Segment { approach_z, moves: all, link }
            };
            loop {
                if moves >= full {
                    if !now.segments.is_empty() {
                        part.push(std::mem::replace(&mut now, empty()));
                    }
                    if !part.is_empty() {
                        done(std::mem::take(&mut part));
                    }
                    moves = 0;
                    // a cut that carries on at depth from the one before starts where that one ended
                    if let (true, Some(p)) = (link, at) {
                        head = Some(Move { kind: Kind::Plunge, ..p });
                        (link, approach_z) = (false, CLEARANCE);
                    }
                }
                let room = full - moves;
                let begun = usize::from(head.is_some());
                // a stretch of one move is not worth a part of its own
                if begun + rest.len() <= room + 1 {
                    break;
                }
                let (first, tail) = rest.split_at(room - begun);
                now.segments.push(cut(head.take(), first, link, approach_z));
                at = now.segments.last().and_then(|s| s.moves.last()).copied();
                moves += room;
                (rest, link, approach_z) = (tail, true, CLEARANCE);
            }
            moves += usize::from(head.is_some()) + rest.len();
            at = rest.last().copied().or(head).or(at);
            now.segments.push(cut(head, rest, link, approach_z));
        }
        if !now.segments.is_empty() {
            part.push(now);
        }
    }
    if !part.is_empty() {
        done(part);
    }
}

/// Every place the tool goes working through `ops`, in order, as lines in
/// space: the moves `emit` writes, without the full retracts (those are in
/// machine coordinates). Each stretch is either cutting (false) or a rapid
/// move above the work (true), and starts where the one before it ended.
/// Points within `tol` of the straight line between their neighbours are left
/// out, so a curve drawn as many short moves stays light. Where that still leaves
/// over `most` points, more are left out, the least telling first.
pub fn trace(ops: &[Op], safe_z: f64, tol: f64, most: usize) -> Vec<(bool, Vec<[f64; 3]>)> {
    let mut out: Vec<(bool, Vec<[f64; 3]>)> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    // the points since the last one kept, that one first
    let mut held: Vec<[f64; 3]> = Vec::new();
    let mut push = |at: &mut Option<[f64; 3]>, p: [f64; 3], rapid: bool| {
        let Some(q) = *at else {
            *at = Some(p);
            return;
        };
        if dist3(q, p) <= 1e-3 {
            return;
        }
        *at = Some(p);
        if out.last().map_or(true, |(r, _)| *r != rapid) {
            if let Some((_, pts)) = out.last_mut() {
                pts.push(q);
            }
            out.push((rapid, vec![q]));
            held.clear();
            held.push(q);
        }
        if held.len() > 1 && (held.len() > 64 || held[1..].iter().any(|k| off_line(*k, held[0], p) > tol)) {
            out.last_mut().unwrap().1.push(q);
            held.clear();
            held.push(q);
        }
        held.push(p);
    };
    for op in ops {
        for seg in &op.segments {
            let first = seg.moves[0];
            if !seg.link {
                if let Some([x, y, z]) = at {
                    if z < safe_z {
                        push(&mut at, [x, y, safe_z], true);
                    }
                }
                push(&mut at, [first.x, first.y, safe_z], true);
                push(&mut at, [first.x, first.y, seg.approach_z.min(safe_z).max(first.z)], true);
            }
            for m in &seg.moves {
                push(&mut at, [m.x, m.y, m.z], m.kind == Kind::Rapid);
            }
        }
        if let Some([x, y, _]) = at {
            push(&mut at, [x, y, safe_z], true);
        }
    }
    if let (Some((_, pts)), Some(p)) = (out.last_mut(), at) {
        pts.push(p);
    }
    let mut tol = tol;
    while out.iter().map(|(_, pts)| pts.len()).sum::<usize>() > most.max(4 * out.len()) && tol < 50.0 {
        tol *= 2.0;
        for (_, pts) in &mut out {
            *pts = thin(pts, tol);
        }
    }
    out
}

/// `raw` without the points that leaving out moves the line less than `tol`.
fn thin(raw: &[[f64; 3]], tol: f64) -> Vec<[f64; 3]> {
    if raw.len() < 3 {
        return raw.to_vec();
    }
    let mut out = vec![raw[0]];
    let mut from = 0;
    for i in 2..raw.len() {
        let strays = i - from > 64 || (from + 1..i).any(|k| off_line(raw[k], raw[from], raw[i]) > tol);
        if strays {
            from = i - 1;
            out.push(raw[from]);
        }
    }
    out.push(raw[raw.len() - 1]);
    out
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// How far `p` is from the straight piece `a` to `b`.
fn off_line(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let t = if len2 > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1] + (p[2] - a[2]) * d[2]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    dist3(p, [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t])
}

pub fn emit(ops: &[Op], s: &Setup) -> Program {
    written(ops, s, true)
}

/// `emit` without its text, which for a big job is tens of megabytes: how long it is, and the rest.
pub fn measure(ops: &[Op], s: &Setup) -> Program {
    written(ops, s, false)
}

fn written(ops: &[Op], s: &Setup, keep: bool) -> Program {
    let mut w = Writer { out: String::new(), keep, lines: 0, bytes: 0, offset: s.offset, pos: [None; 3], feed: None, cut_mm: 0.0, rapid_mm: 0.0, minutes: 0.0 };
    w.line("%");
    w.comment(&s.title);
    w.comment(&s.datum);
    for n in &s.notes {
        w.comment(n);
    }
    w.line("G17 G21 G90");
    w.retract_full();
    let mut current: Option<&ToolSpec> = None;
    let mut tool_changes = 0;
    for op in ops {
        if op.segments.is_empty() {
            continue;
        }
        let t = &op.tool;
        if current != Some(t) {
            if current.is_some() {
                w.line("M5");
                w.retract_full();
                tool_changes += 1;
            }
            w.comment(&format!("Tool {}: {}, {} mm", t.number, t.name, num(t.diameter)));
            w.line(&format!("T{}", t.number));
            w.line("M6");
            // the machine has been to its tool change place: the way back is written in full
            w.pos[0] = None;
            w.pos[1] = None;
            if s.atc {
                // where a tool changer leaves the tool is not documented: stay fully up until over the work
                w.retract_full();
            } else {
                w.go("G0", None, None, Some(s.safe_z), None);
            }
            w.line(&format!("M3 S{}", t.rpm));
            current = Some(t);
            w.feed = None;
        }
        w.comment(&format!("Operation: {}", op.name));
        for seg in &op.segments {
            let first = seg.moves[0];
            if !seg.link {
                if w.pos[2].map_or(false, |z| z < s.safe_z) {
                    w.go("G0", None, None, Some(s.safe_z), None);
                }
                w.go("G0", Some(first.x), Some(first.y), None, None); // after a full retract: sideways first
                w.go("G0", None, None, Some(seg.approach_z.min(s.safe_z).max(first.z)), None);
            }
            let mut i = 0;
            while i < seg.moves.len() {
                let m = &seg.moves[i];
                // a level run of feed moves from here that lies on one circle becomes an arc
                if let (true, Kind::Feed, [Some(px), Some(py), Some(pz)]) = (s.arcs, m.kind, w.pos) {
                    let run = seg.moves[i..].iter().take_while(|n| n.kind == Kind::Feed && (n.z - pz).abs() < 1e-9).count();
                    if run >= ARC_MIN_MOVES {
                        let mut pts = vec![[px, py]];
                        pts.extend(seg.moves[i..i + ARC_MIN_MOVES].iter().map(|n| [n.x, n.y]));
                        if let Some(mut best) = fit_arc(&pts) {
                            while pts.len() <= run {
                                let n = &seg.moves[i + pts.len() - 1];
                                pts.push([n.x, n.y]);
                                match fit_arc(&pts) {
                                    Some(a) => best = a,
                                    None => {
                                        pts.pop();
                                        break;
                                    }
                                }
                            }
                            let end = pts[pts.len() - 1];
                            w.arc(&best, end[0], end[1], t.feed);
                            i += pts.len() - 1;
                            continue;
                        }
                    }
                }
                i += 1;
                match m.kind {
                    Kind::Rapid => w.go("G0", Some(m.x), Some(m.y), Some(m.z), None),
                    Kind::Feed => w.go("G1", Some(m.x), Some(m.y), Some(m.z), Some(t.feed)),
                    Kind::Plunge => w.go("G1", Some(m.x), Some(m.y), Some(m.z), Some(t.plunge)),
                    Kind::Ramp => w.go("G1", Some(m.x), Some(m.y), Some(m.z), Some(t.feed.min(t.plunge.max(t.feed / 2.0)))),
                }
            }
        }
        w.go("G0", None, None, Some(s.safe_z), None);
    }
    w.line("M5");
    w.retract_full();
    w.line("M2");
    w.line("%");
    Program { text: w.out, cut_mm: w.cut_mm, rapid_mm: w.rapid_mm, minutes: w.minutes, tool_changes, lines: w.lines, bytes: w.bytes }
}

#[cfg(test)]
mod tests {
    use super::{comment_lines, Decimal, COMMENT_MAX};

    #[test]
    fn long_comments_are_split() {
        assert_eq!(comment_lines("a (b) c"), ["(a [b] c)"]);
        assert_eq!(comment_lines("  T1 = 6 mm"), ["(  T1 = 6 mm)"]);
        assert_eq!(comment_lines(""), ["()"]);
        let fits = "x".repeat(COMMENT_MAX - 2);
        assert_eq!(comment_lines(&fits), [format!("({fits})")]);
        let words = "turn the board over, ".repeat(30).trim().to_string();
        // no spaces, and characters of more than one byte
        for text in [words.as_str(), &"y".repeat(1000), &"é½".repeat(300), &format!("  {}", "z".repeat(300))] {
            let lines = comment_lines(text);
            assert!(lines.len() > 1);
            assert!(lines.iter().all(|l| l.len() <= COMMENT_MAX && l.starts_with('(') && l.ends_with(')') && l.len() > 2));
            let bare = |t: &str| t.split_whitespace().collect::<String>();
            assert_eq!(bare(&lines.iter().map(|l| &l[1..l.len() - 1]).collect::<Vec<_>>().join(" ")), bare(text));
        }
        assert!(comment_lines(&words).iter().all(|l| l[1..l.len() - 1].split(' ').all(|w| ["turn", "the", "board", "over,"].contains(&w))));
    }

    #[test]
    fn numbers_are_written_as_format_writes_them() {
        let mut v = 0.000_013;
        let mut all = vec![0.0, -0.0, 0.0005, 0.0015, 0.0025, -0.0004, 0.001, -1.0, 12.5, 1234.5675, 0.05, 0.15, 0.25, 999.9995, 2e12];
        while v < 5000.0 {
            all.extend([v, -v]);
            v *= 1.0007;
        }
        for v in all {
            for places in [1, 3, 4] {
                let slow = format!("{v:.places$}");
                let want = if slow.parse::<f64>() == Ok(0.0) { "0".to_string() } else { slow };
                assert_eq!(Decimal(v, places).to_string(), want, "{v:e}");
            }
        }
    }
}
