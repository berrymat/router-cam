//! Material-removal simulation: the stock as a grid of heights seen from above, lowered
//! under each tool's real shape along every cutting move, in the order the job cuts.
//!
//! A height grid is all a 3-axis machine can make of a board, so nothing else is needed.
//! The simulation works from the same moves the G-code is written from. It gives the
//! board as cut (for a picture), how much wood comes off, and one more safety check:
//! a rapid move that would go down into wood no earlier cut has cleared.
//!
//! Heights are measured from the top of the stock as it starts: zero or negative.

use crate::gcode::Op;
use crate::path::Kind;

/// A tapered ball nose: a ball with a cone running up from it to the tool's full diameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Taper {
    /// The ball's radius, mm.
    pub tip: f64,
    /// How far the cone's side leans from the tool's axis, degrees (half its whole angle).
    pub side: f64,
}

impl Taper {
    /// How far from the axis, and how high above the tip, the ball runs on into the cone.
    pub fn join(self) -> (f64, f64) {
        let a = self.side.to_radians();
        (self.tip * a.cos(), self.tip * (1.0 - a.sin()))
    }
    pub fn end(self) -> End {
        let (out, up) = self.join();
        End::Tapered { tip: self.tip, out, up, run: self.side.to_radians().tan() }
    }
    /// How long the ball and the cone are together on a tool of radius `r`.
    pub fn length(self, r: f64) -> f64 {
        let (out, up) = self.join();
        up + (r - out).max(0.0) / self.side.to_radians().tan()
    }
}

/// The end of a tool: how high its surface is above the tip, by distance from the axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Flat,
    Ball,
    /// A V-bit, by the tangent of half its angle.
    Vee(f64),
    /// A ball of radius `tip`, then a cone from `out` from the axis and `up` above the tip,
    /// widening by `run` for each mm up (see `Taper::end`).
    Tapered { tip: f64, out: f64, up: f64, run: f64 },
    /// A bowl bit: flat out to `flat` from the axis, then curving up by the radius `round`.
    Bowl { flat: f64, round: f64 },
    /// A roundover bit: flat out to `tip` from the axis, then hollow, a quarter of a circle of
    /// radius `round` that starts straight up and ends level: it leaves an edge of that radius.
    Over { tip: f64, round: f64 },
}

impl End {
    pub fn of(op: &Op) -> End {
        match (op.tool.v_angle, op.tool.taper) {
            (Some(a), _) => End::Vee((a.to_radians() / 2.0).tan()),
            (_, Some(t)) => t.end(),
            _ if op.tool.ball => End::Ball,
            _ if op.tool.round > 0.0 => End::Over { tip: op.tool.diameter / 2.0 - op.tool.round, round: op.tool.round },
            _ if op.tool.corner > 0.0 => End::Bowl { flat: op.tool.diameter / 2.0 - op.tool.corner, round: op.tool.corner },
            _ => End::Flat,
        }
    }

    /// Height of the tool's surface above its tip at distance `rho` from the axis (`rho <= r`).
    pub fn lift(self, rho2: f64, r: f64) -> f64 {
        match self {
            End::Flat => 0.0,
            End::Ball => r - (r * r - rho2).max(0.0).sqrt(),
            End::Vee(t) => rho2.sqrt() / t,
            End::Tapered { tip, out, .. } if rho2 <= out * out => tip - (tip * tip - rho2).sqrt(),
            End::Tapered { out, up, run, .. } => up + (rho2.sqrt() - out) / run,
            End::Over { tip, .. } if rho2 <= tip * tip => 0.0,
            End::Over { tip, round } => (round * round - (tip + round - rho2.sqrt()).max(0.0).powi(2)).max(0.0).sqrt(),
            End::Bowl { flat, .. } if rho2 <= flat * flat => 0.0,
            End::Bowl { flat, round } => round - (round * round - (rho2.sqrt() - flat).powi(2)).max(0.0).sqrt(),
        }
    }

    /// The radius within which a tool with its tip `depth` below the stock's top can be
    /// below that top: the part of it that can cut.
    pub fn reach(self, depth: f64, r: f64) -> f64 {
        if depth <= 0.0 {
            return 0.0;
        }
        match self {
            End::Flat => r,
            End::Ball if depth >= r => r,
            End::Ball => (r * r - (r - depth) * (r - depth)).sqrt(),
            End::Vee(t) => (depth * t).min(r),
            End::Tapered { tip, up, .. } if depth <= up => (tip * tip - (tip - depth) * (tip - depth)).sqrt().min(r),
            End::Tapered { out, up, run, .. } => (out + (depth - up) * run).min(r),
            End::Over { round, .. } if depth >= round => r,
            End::Over { tip, round } => tip + round - (round * round - depth * depth).sqrt(),
            End::Bowl { round, .. } if depth >= round => r,
            End::Bowl { flat, round } => flat + (round * round - (round - depth) * (round - depth)).sqrt(),
        }
    }
}

pub struct Stock {
    pub x0: f64,
    pub y0: f64,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    /// The height of the wood over the middle of each cell, row by row from `y0` up.
    pub h: Vec<f32>,
    pub thickness: f64,
}

/// A rapid move that goes down into wood.
#[derive(Debug, Clone)]
pub struct Crash {
    pub op: String,
    pub at: [f64; 3],
    /// How far below the wood's surface the tool would be.
    pub into: f64,
}

pub struct Simulated {
    pub stock: Stock,
    /// Wood taken off, in cubic centimetres.
    pub removed_cm3: f64,
    /// The lowest the wood is cut to below the stock's top, at most its thickness.
    pub deepest: f64,
    /// The area cut right through, in square centimetres.
    pub through_cm2: f64,
    pub crashes: Vec<Crash>,
}

impl Stock {
    /// Uncut stock over `rect` (min x, min y, max x, max y), on a grid of at most about
    /// `max_cells` cells and no finer than 0.1 mm.
    pub fn new(rect: [f64; 4], thickness: f64, max_cells: usize) -> Stock {
        let (w, d) = ((rect[2] - rect[0]).max(1.0), (rect[3] - rect[1]).max(1.0));
        let cell = (w * d / max_cells as f64).sqrt().max(0.1);
        let (nx, ny) = (((w / cell).ceil() as usize).max(1), ((d / cell).ceil() as usize).max(1));
        Stock { x0: rect[0], y0: rect[1], cell, nx, ny, h: vec![0.0; nx * ny], thickness }
    }

    fn span(&self, lo: f64, hi: f64, origin: f64, n: usize) -> Option<(usize, usize)> {
        // the cells whose middles lie in [lo, hi]
        let a = ((lo - origin) / self.cell - 0.5).ceil().max(0.0);
        let b = ((hi - origin) / self.cell - 0.5).floor().min(n as f64 - 1.0);
        (a <= b).then_some((a as usize, b as usize))
    }

    /// Lower the wood under a tool moved in a straight line from `p` to `q` (tip positions).
    pub fn sweep(&mut self, end: End, r: f64, p: [f64; 3], q: [f64; 3]) {
        let reach = end.reach(-p[2].min(q[2]), r);
        if reach <= 0.0 {
            return;
        }
        let (Some((i0, i1)), Some((j0, j1))) = (
            self.span(p[0].min(q[0]) - reach, p[0].max(q[0]) + reach, self.x0, self.nx),
            self.span(p[1].min(q[1]) - reach, p[1].max(q[1]) + reach, self.y0, self.ny),
        ) else {
            return;
        };
        let (dx, dy, dz) = (q[0] - p[0], q[1] - p[1], q[2] - p[2]);
        let l2 = dx * dx + dy * dy;
        let r2 = reach * reach;
        // how closely the lowest point of a sloping pass is looked for: a twentieth of a cell's height error at 45 degrees
        let (len, fine) = (l2.sqrt(), (self.cell / 4.0).max(0.01));
        let lowest = p[2].min(q[2]);
        for j in j0..=j1 {
            let cy = self.y0 + (j as f64 + 0.5) * self.cell;
            for i in i0..=i1 {
                let cx = self.x0 + (i as f64 + 0.5) * self.cell;
                let (ex, ey) = (cx - p[0], cy - p[1]);
                let at = &mut self.h[j * self.nx + i];
                // Already cut lower than the tool gets here, even at its lowest and right beside
                // this cell? So it is for most cells where passes lie close together.
                let clear = |off2: f64| lowest as f32 >= *at || (end != End::Flat && (lowest + end.lift(off2, r)) as f32 >= *at);
                // the stretch of the move, t0 to t1, during which this cell is under the tool
                // (`tm`: where along the move the tool is nearest to it)
                let mut tm = 0.0;
                let (t0, t1) = if l2 < 1e-12 {
                    let off2 = ex * ex + ey * ey;
                    if off2 > r2 || clear(off2) {
                        continue;
                    }
                    (0.0, 1.0)
                } else {
                    tm = (ex * dx + ey * dy) / l2;
                    let off2 = ex * ex + ey * ey - tm * tm * l2;
                    if off2 > r2 || clear(off2.max(0.0)) {
                        continue;
                    }
                    let half = ((r2 - off2) / l2).sqrt();
                    let (a, b) = ((tm - half).max(0.0), (tm + half).min(1.0));
                    if a > b {
                        continue;
                    }
                    (a, b)
                };
                let under = |t: f64| {
                    let (fx, fy) = (ex - t * dx, ey - t * dy);
                    p[2] + t * dz + end.lift(fx * fx + fy * fy, r)
                };
                let low = if end == End::Flat {
                    under(t0).min(under(t1))
                } else if l2 < 1e-12 {
                    under(if dz < 0.0 { 1.0 } else { 0.0 })
                } else if (t1 - t0) * len <= fine {
                    // a short stretch: its ends and its middle say enough
                    under(t0).min(under(t1)).min(under((t0 + t1) / 2.0))
                } else {
                    // the tool's surface over this cell falls, then rises, as the tool passes:
                    // narrow down on the lowest by thirds
                    let (mut a, mut b) = (t0, t1);
                    for _ in 0..24 {
                        let (m1, m2) = (a + (b - a) / 3.0, b - (b - a) / 3.0);
                        if under(m1) < under(m2) {
                            b = m2;
                        } else {
                            a = m1;
                        }
                        if (b - a) * len < fine {
                            break;
                        }
                    }
                    under((a + b) / 2.0).min(under(t0)).min(under(t1))
                };
                // a roundover bit's side starts out straight up: near its tip a hair's breadth counts
                let low = if let End::Over { .. } = end { low.min(under(tm.clamp(t0, t1))) } else { low };
                if (low as f32) < *at {
                    *at = low as f32;
                }
            }
        }
    }

    /// How far into the wood a tool would be with its tip at `p`: zero or less when it is clear.
    /// The outermost cell's width of the tool is left out, where the grid cannot tell.
    pub fn buried(&self, end: End, r: f64, p: [f64; 3]) -> f64 {
        let reach = (end.reach(-p[2], r) - self.cell).max(0.0);
        let (Some((i0, i1)), Some((j0, j1))) = (self.span(p[0] - reach, p[0] + reach, self.x0, self.nx), self.span(p[1] - reach, p[1] + reach, self.y0, self.ny)) else {
            return 0.0;
        };
        let mut worst = 0.0f64;
        for j in j0..=j1 {
            let cy = self.y0 + (j as f64 + 0.5) * self.cell;
            for i in i0..=i1 {
                let cx = self.x0 + (i as f64 + 0.5) * self.cell;
                let rho2 = (cx - p[0]).powi(2) + (cy - p[1]).powi(2);
                if rho2 <= reach * reach {
                    worst = worst.max(self.h[j * self.nx + i] as f64 - (p[2] + end.lift(rho2, r)));
                }
            }
        }
        worst
    }
}

/// Cut `ops` in order out of a stock over `rect` (min x, min y, max x, max y).
pub fn simulate(ops: &[Op], rect: [f64; 4], thickness: f64, max_cells: usize) -> Simulated {
    let mut stock = Stock::new(rect, thickness, max_cells);
    // Coarser while the work (cells under the tool along every cut) would be too long.
    loop {
        let mut work = 0.0;
        for op in ops {
            let (end, r) = (End::of(op), op.tool.diameter / 2.0);
            for seg in &op.segments {
                for w in seg.moves.windows(2) {
                    let reach = end.reach(-w[0].z.min(w[1].z), r);
                    let len = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
                    work += (len + 2.0 * reach + stock.cell) * (2.0 * reach + stock.cell) / (stock.cell * stock.cell) * if end == End::Flat { 1.0 } else { 4.0 };
                }
            }
        }
        if work < 5.0e7 || stock.cell >= 2.0 {
            break;
        }
        let cells = stock.nx * stock.ny;
        stock = Stock::new(rect, thickness, cells / 2);
    }
    let mut crashes = Vec::new();
    for op in ops {
        let (end, r) = (End::of(op), op.tool.diameter / 2.0);
        // where the tool is; None before the operation's first cut
        let mut at: Option<[f64; 3]> = None;
        for seg in &op.segments {
            let first = seg.moves[0];
            let mut start = 0;
            if !seg.link || at.is_none() {
                // the tool comes down fast to the approach height, then cuts down to its first place
                let top = seg.approach_z.max(first.z);
                let into = stock.buried(end, r, [first.x, first.y, top]);
                if into > 0.1 {
                    crashes.push(Crash { op: op.name.clone(), at: [first.x, first.y, top], into });
                }
                stock.sweep(end, r, [first.x, first.y, top], [first.x, first.y, first.z]);
                at = Some([first.x, first.y, first.z]);
                start = 1;
            }
            for m in &seg.moves[start..] {
                let (from, to) = (at.unwrap(), [m.x, m.y, m.z]);
                if m.kind == Kind::Rapid {
                    // a rapid move inside a cut: it must stay in what is already cut
                    let mid = [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0, (from[2] + to[2]) / 2.0];
                    let into = stock.buried(end, r, to).max(stock.buried(end, r, mid));
                    if into > 0.1 {
                        crashes.push(Crash { op: op.name.clone(), at: to, into });
                    }
                } else {
                    stock.sweep(end, r, from, to);
                }
                at = Some(to);
            }
        }
    }
    let area = stock.cell * stock.cell;
    let (mut removed, mut deepest, mut through) = (0.0, 0.0f64, 0usize);
    for z in &stock.h {
        let d = (-*z as f64).min(thickness);
        removed += d * area;
        deepest = deepest.max(d);
        if d >= thickness - 1e-6 {
            through += 1;
        }
    }
    Simulated { removed_cm3: removed / 1000.0, deepest, through_cm2: through as f64 * area / 100.0, crashes, stock }
}

/// The cut board as a PNG picture seen from above, lit from the upper left: wood colour
/// that darkens with depth, slopes shaded, and what is cut right through in dark grey.
/// At most `max_pixels` pixels: where the grid has more cells, each pixel shows the lowest
/// of a square of them.
pub fn picture(s: &Stock, max_pixels: usize) -> Vec<u8> {
    let mut k = 1;
    while ((s.nx + k - 1) / k) * ((s.ny + k - 1) / k) > max_pixels {
        k += 1;
    }
    let (w, h) = ((s.nx + k - 1) / k, (s.ny + k - 1) / k);
    // heights of the picture's own cells: the lowest of the stock's cells in each
    let mut z = vec![0.0f32; w * h];
    for j in 0..s.ny {
        for i in 0..s.nx {
            let at = &mut z[(j / k) * w + i / k];
            *at = at.min(s.h[j * s.nx + i]);
        }
    }
    let px = s.cell * k as f64;
    let thick = s.thickness.max(0.1);
    // palette: 0 is cut through; 1..=255 are 15 depth tints by 17 shades
    let mut palette = vec![[52u8, 58, 64]];
    for tint in 0..15 {
        let t = tint as f64 / 14.0;
        let wood = [222.0 - 70.0 * t, 184.0 - 74.0 * t, 135.0 - 62.0 * t];
        for shade in 0..17 {
            let f = 0.55 + 0.6 * shade as f64 / 16.0;
            palette.push([(wood[0] * f).min(255.0) as u8, (wood[1] * f).min(255.0) as u8, (wood[2] * f).min(255.0) as u8]);
        }
    }
    let mut rows = Vec::with_capacity((w + 1) * h);
    for row in 0..h {
        let j = h - 1 - row; // the picture's top row is the stock's far edge
        rows.push(0u8);
        for i in 0..w {
            let here = z[j * w + i] as f64;
            if -here >= thick - 1e-6 {
                rows.push(0);
                continue;
            }
            let at = |ii: usize, jj: usize| (z[jj * w + ii] as f64).max(-thick);
            let gx = (at((i + 1).min(w - 1), j) - at(i.saturating_sub(1), j)) / (2.0 * px);
            let gy = (at(i, (j + 1).min(h - 1)) - at(i, j.saturating_sub(1))) / (2.0 * px);
            // light from the upper left, a little above the board
            let light = ((-gx * -0.5 + -gy * 0.5 + 0.7) / (gx * gx + gy * gy + 1.0).sqrt() / 0.9899).clamp(0.0, 1.4);
            let shade = ((light - 0.3) / 1.1 * 16.0).round().clamp(0.0, 16.0) as usize;
            let tint = ((-here / thick) * 14.0).round().clamp(0.0, 14.0) as usize;
            rows.push((1 + tint * 17 + shade) as u8);
        }
    }
    png(w as u32, h as u32, &palette, &rows)
}

/// An 8-bit PNG with a palette; `rows` is each row's filter byte (0) and then its pixels.
/// The pixels are stored as they are, not packed: nothing here needs a compressor.
fn png(w: u32, h: u32, palette: &[[u8; 3]], rows: &[u8]) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for b in data {
            c ^= *b as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut head = Vec::new();
    head.extend(w.to_be_bytes());
    head.extend(h.to_be_bytes());
    head.extend([8, 3, 0, 0, 0]); // 8 bits, palette, no interlace
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"PLTE", &palette.iter().flatten().copied().collect::<Vec<u8>>());
    // zlib: stored blocks of at most 65535 bytes, then the Adler-32 of the data
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = rows.chunks(65535).collect();
    for (n, b) in blocks.iter().enumerate() {
        z.push(if n + 1 == blocks.len() { 1 } else { 0 });
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(*b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for v in rows {
        a = (a + *v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}
