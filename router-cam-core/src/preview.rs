//! A picture of a job as SVG: the drawn outlines, what each operation cuts
//! (as wide as the tool, darker where deeper), rapid moves, the origin, and a
//! list of the operations. It is drawn from the same moves the G-code is
//! written from, so a look at it before a run shows what the machine will do.

use crate::gcode::{Decimal, Op};
use crate::path::Kind;
use std::fmt::Write;
use crate::sim::End;

const COLOURS: [&str; 8] = ["#1971c2", "#e8590c", "#2f9e44", "#9c36b5", "#c2255c", "#0c8599", "#e67700", "#5f3dc4"];

pub struct Scene<'a> {
    pub title: &'a str,
    pub ops: &'a [Op],
    /// The sketches' outlines, as closed rings.
    pub outlines: &'a [Vec<[f64; 2]>],
    pub thickness: f64,
    /// Lines for under the title: stock, time and so on.
    pub facts: &'a [String],
    pub warnings: &'a [String],
    /// Where the program's X0 Y0 is, in the sketch's coordinates.
    pub origin: [f64; 2],
    /// The stock seen from above, when its size was given: min x, min y, max x, max y.
    pub stock: Option<[f64; 4]>,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The most bytes a picture may have: the host writes files of at most 1 MiB.
pub const MAX_BYTES: usize = 1_000_000;

/// The least distance between a path's points in the picture, px, where the picture is small enough.
const FINEST: f64 = 0.3;

/// The picture, drawn as finely as fits in `MAX_BYTES`: a big job's cuts are drawn with
/// fewer points (first nearer than 0.3 px left out, then 0.6, and so on), and from then on in
/// longer stretches of one shade: a detailed relief goes up and down at nearly every move.
pub fn svg(scene: &Scene) -> String {
    let mut gap = FINEST;
    loop {
        // (past a gap wider than any picture nothing is left to leave out)
        if let Some(s) = svg_at(scene, gap, gap > 10_000.0) {
            return s;
        }
        gap *= 2.0;
    }
}

/// `x,y` pairs for a path's points, leaving out those within `gap` of the last one kept and
/// those along a straight stretch (never the last).
fn thin(pts: impl Iterator<Item = (f64, f64)>, gap: f64) -> String {
    let mut out = String::new();
    let mut put = |p: (f64, f64)| {
        if !out.is_empty() {
            out.push(' ');
        }
        let _ = write!(out, "{},{}", Decimal(p.0, 1), Decimal(p.1, 1));
    };
    let mut pts = pts.peekable();
    let Some(mut kept) = pts.next() else { return out };
    put(kept);
    // the way of the straight stretch since `kept` (a unit vector), and how far along it goes
    let mut way: Option<(f64, f64, f64)> = None;
    while let Some(p) = pts.next() {
        let from = |k: (f64, f64)| (p.0 - k.0, p.1 - k.1);
        if let Some((ux, uy, gone)) = way {
            let (dx, dy) = from(kept);
            let along = dx * ux + dy * uy;
            if along >= gone && (dx * uy - dy * ux).abs() < 0.1 {
                way = Some((ux, uy, along));
                if pts.peek().is_none() {
                    put(p);
                }
                continue;
            }
            // it turned: the stretch ended at the point before
            kept = (kept.0 + ux * gone, kept.1 + uy * gone);
            put(kept);
            way = None;
        }
        let (dx, dy) = from(kept);
        let d = dx.hypot(dy);
        if pts.peek().is_none() {
            put(p);
        } else if d >= gap {
            way = Some((dx / d, dy / d, d));
        }
    }
    out
}

/// None when it would be bigger than `MAX_BYTES`, unless `anyway`.
fn svg_at(scene: &Scene, gap: f64, anyway: bool) -> Option<String> {
    // what to fit in: the outlines, every cut with its tool's width, and the origin
    let mut b = [0.0f64, 0.0, 0.0, 0.0];
    let mut grow = |x: f64, y: f64, r: f64| b = [b[0].min(x - r), b[1].min(y - r), b[2].max(x + r), b[3].max(y + r)];
    for p in scene.outlines.iter().flatten() {
        grow(p[0], p[1], 0.0);
    }
    for op in scene.ops {
        for m in op.segments.iter().flat_map(|s| &s.moves) {
            grow(m.x, m.y, op.tool.diameter / 2.0);
        }
    }
    grow(scene.origin[0], scene.origin[1], 0.0);
    if let Some(st) = scene.stock {
        grow(st[0], st[1], 0.0);
        grow(st[2], st[3], 0.0);
    }
    let pad = 6.0;
    let (w_mm, h_mm) = (b[2] - b[0] + 2.0 * pad, b[3] - b[1] + 2.0 * pad);
    let s = (1200.0 / w_mm).min(900.0 / h_mm).clamp(1.0, 40.0); // pixels per mm
    let (w, map_h) = (w_mm * s, h_mm * s);
    let header = 34.0 + 20.0 * scene.facts.len() as f64;
    let legend = 30.0 + 22.0 * (scene.ops.len() + scene.warnings.len()) as f64 + 30.0;
    let w = w.max(760.0);
    let x = |v: f64| (v - b[0] + pad) * s;
    let y = |v: f64| header + map_h - (v - b[1] + pad) * s;

    let mut o = String::new();
    let size = std::cell::Cell::new(0usize);
    let mut put = |line: String| {
        size.set(size.get() + line.len() + 1);
        o.push_str(&line);
        o.push('\n');
    };
    put(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{:.0}" font-family="Helvetica, Arial, sans-serif"><rect width="100%" height="100%" fill="#ffffff"/>"##,
        header + map_h + legend
    ));
    put(format!(r##"<text x="12" y="24" font-size="18" font-weight="bold" fill="#212529">{}</text>"##, esc(scene.title)));
    for (i, f) in scene.facts.iter().enumerate() {
        put(format!(r##"<text x="12" y="{:.0}" font-size="13" fill="#495057">{}</text>"##, 44.0 + 20.0 * i as f64, esc(f)));
    }
    put(format!(r##"<rect x="0" y="{header:.0}" width="{w:.0}" height="{map_h:.0}" fill="#f8f9fa"/>"##));

    // What each operation removes. Shallow cuts are drawn first and deeper ones over them,
    // each in a solid shade for its depth, so a place shows the deepest cut made there and
    // tabs stay visible as lighter gaps.
    for (i, op) in scene.ops.iter().enumerate() {
        let rgb = u32::from_str_radix(&COLOURS[i % COLOURS.len()][1..], 16).unwrap_or(0);
        let slope = op.tool.v_angle.map(|a| (a.to_radians() / 2.0).tan());
        // consecutive moves of one shade and width are drawn as one line
        // (shade, width, first and last of its points in `pts`)
        let mut cuts: Vec<(u32, u32, usize, usize)> = Vec::new();
        let mut pts: Vec<[f32; 2]> = Vec::new();
        for seg in &op.segments {
            let mut run: Option<(u32, u32)> = None;
            let mut drawn = 0.0; // how long the line of this shade is so far, px
            for m in seg.moves.windows(2) {
                let deep = -(m[0].z.min(m[1].z));
                if m[1].kind == Kind::Rapid || deep <= 1e-6 {
                    run = None;
                    continue;
                }
                // a V-bit cuts as wide as it is deep, a tapered ball nose a little wider deeper down, a bowl bit narrower in a shallow cut; an end mill its diameter
                let width = match slope {
                    Some(k) => 2.0 * k * -(m[0].z + m[1].z) / 2.0,
                    None if op.tool.taper.is_some() || op.tool.corner > 0.0 || op.tool.round > 0.0 => 2.0 * End::of(op).reach(deep, op.tool.diameter / 2.0),
                    None => op.tool.diameter,
                };
                let shade = ((0.25 + 0.75 * deep / scene.thickness.max(0.1)).min(1.0) * 24.0).round() as u32;
                let px = ((width * s).max(1.0) * 2.0).round() as u32; // half pixels
                if run.is_none() || (run != Some((shade, px)) && drawn >= (gap - FINEST) * 4.0) {
                    drawn = 0.0;
                    cuts.push((shade, px, pts.len(), 0));
                    pts.push([x(m[0].x) as f32, y(m[0].y) as f32]);
                    // each takes 18 bytes or more
                    if cuts.len() * 18 > MAX_BYTES && !anyway {
                        return None;
                    }
                    run = Some((shade, px));
                }
                drawn += (m[1].x - m[0].x).hypot(m[1].y - m[0].y) * s;
                pts.push([x(m[1].x) as f32, y(m[1].y) as f32]);
                cuts.last_mut().unwrap().3 = pts.len();
            }
        }
        cuts.sort_by_key(|c| (c.0, c.1));
        put(r##"<g stroke-linecap="round" stroke-linejoin="round" fill="none" opacity="0.9">"##.to_string());
        for same in cuts.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (shade, px) = (same[0].0, same[0].1);
            let t = shade as f64 / 24.0;
            let mix = |shift: u32| (255.0 - t * (255.0 - ((rgb >> shift) & 255) as f64)).round() as u32;
            let mut d = String::new();
            for c in same {
                d.push('M');
                d.push_str(&thin(pts[c.2..c.3].iter().map(|p| (f64::from(p[0]), f64::from(p[1]))), gap));
            }
            put(format!(r##"<path d="{d}" stroke="#{:02x}{:02x}{:02x}" stroke-width="{}"/>"##, mix(16), mix(8), mix(0), px as f64 / 2.0));
        }
        put("</g>".to_string());
        if size.get() > MAX_BYTES && !anyway {
            return None;
        }
    }
    if let Some(st) = scene.stock {
        put(format!(
            r##"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="none" stroke="#868e96" stroke-width="1.5"/>"##,
            x(st[0]), y(st[3]), (st[2] - st[0]) * s, (st[3] - st[1]) * s
        ));
    }
    for ring in scene.outlines {
        put(format!(r##"<polygon points="{}" fill="none" stroke="#212529" stroke-width="1.2"/>"##, thin(ring.iter().map(|p| (x(p[0]), y(p[1]))), gap)));
    }
    // the tool's path, rapids between cuts, and where each cut starts
    let mut at: Option<(f64, f64)> = None;
    for (i, op) in scene.ops.iter().enumerate() {
        let colour = COLOURS[i % COLOURS.len()];
        for seg in &op.segments {
            let first = seg.moves[0];
            if let Some((px, py)) = at {
                if !seg.link && ((px - first.x).hypot(py - first.y) > 1e-6) {
                    put(format!(
                        r##"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#868e96" stroke-width="0.7" stroke-dasharray="4 3"/>"##,
                        x(px), y(py), x(first.x), y(first.y)
                    ));
                }
            }
            if !seg.link {
                put(format!(r##"<circle cx="{:.1}" cy="{:.1}" r="2.2" fill="{colour}"/>"##, x(first.x), y(first.y)));
            }
            if seg.moves.len() > 1 {
                put(format!(r##"<polyline points="{}" fill="none" stroke="{colour}" stroke-width="0.8"/>"##, thin(seg.moves.iter().map(|m| (x(m.x), y(m.y))), gap)));
            }
            let last = seg.moves[seg.moves.len() - 1];
            at = Some((last.x, last.y));
        }
    }
    // the origin: where X0 Y0 must be set on the machine
    let (ox, oy) = (x(scene.origin[0]), y(scene.origin[1]));
    put(format!(
        r##"<circle cx="{ox:.1}" cy="{oy:.1}" r="9" fill="#ffffff" fill-opacity="0.85"/><g stroke="#c92a2a" stroke-width="2" fill="none"><circle cx="{ox:.1}" cy="{oy:.1}" r="5"/><line x1="{ox:.1}" y1="{oy:.1}" x2="{:.1}" y2="{oy:.1}"/><line x1="{ox:.1}" y1="{oy:.1}" x2="{ox:.1}" y2="{:.1}"/></g>"##,
        ox + 28.0,
        oy - 28.0
    ));
    put(format!(
        r##"<g font-size="13" font-weight="bold" fill="#c92a2a" stroke="#ffffff" stroke-width="3" paint-order="stroke"><text x="{:.1}" y="{:.1}">X</text><text x="{:.1}" y="{:.1}">Y</text><text x="{:.1}" y="{:.1}">X0 Y0</text></g>"##,
        ox + 31.0, oy + 4.0, ox - 4.0, oy - 32.0, ox + 8.0, oy + 16.0
    ));

    let mut ly = header + map_h + 24.0;
    for (i, op) in scene.ops.iter().enumerate() {
        put(format!(r##"<rect x="12" y="{:.0}" width="18" height="12" fill="{}" fill-opacity="0.7"/>"##, ly - 11.0, COLOURS[i % COLOURS.len()]));
        put(format!(
            r##"<text x="38" y="{ly:.0}" font-size="13" fill="#212529">{}. {} ({}; tool {}: {})</text>"##,
            i + 1,
            esc(&op.name),
            esc(&op.detail),
            op.tool.number,
            esc(&op.tool.name)
        ));
        ly += 22.0;
    }
    for wn in scene.warnings {
        put(format!(r##"<text x="12" y="{ly:.0}" font-size="13" fill="#c92a2a">Warning: {}</text>"##, esc(wn)));
        ly += 22.0;
    }
    put(format!(
        r##"<text x="12" y="{:.0}" font-size="12" fill="#868e96">Darker is deeper; lighter gaps in a cut-out are tabs. Dashed grey: rapid moves above the stock. Dots: where a cut starts. Black: the sketch.</text>"##,
        ly + 6.0
    ));
    put("</svg>".into());
    (anyway || o.len() <= MAX_BYTES).then_some(o)
}
