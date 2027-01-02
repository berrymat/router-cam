# Router CAM in detail

How the plugin works, operation by operation, and what was checked. To get started, read the
[user guide](guide/user-guide.md). Scripts named here as `tests/check_*.py` belong to a separate
checker written in Python, which is not in this repository.

A Rust plugin for SolidCraft that writes G-code for the Onefinity Gen 2 Elite
(Redline controller): `router-cam`, the **CNC job** panel. A job is kept in the design
(stock, tools, an ordered list of operations) and every program is read back
through a safety checker before anything is written.

Install it with **Settings > Plugins > Install plugin…** and `dist/router-cam.zip`;
that dialog is where its G-code folder is chosen and approved.

From 0.26.1 the ribbon's **CAM** button is a drop-down again: Show the CAM panel,
Check the job, Show the toolpath, Write G-code. On SolidCraft 0.62.0 or newer each
runs at once. The plugin needs SolidCraft 0.73.0 or newer (`min_host_version`): only
from there on can Stitch leave a closed surface, which keeps the board out of Extrude. (The quick
check after a change needs 0.66.0, for `control.usage`.)

## From sccam CAM to Router CAM

Up to 0.50 the plugin was called sccam CAM and its id was `sccam-cam`. SolidCraft keeps a
plugin's data under its id and lets a plugin read only its own, so Router CAM does not see
the jobs, the tool library or the G-code folder of the old one:

- **Jobs in designs**: `./migrate-design.sh OUT_DIR design.sc...` writes a copy of each design
  with its job carried over (the `import-job` entry). The designs themselves are not changed.
- **Tool library**: open a migrated design and press **Save to library** in the Tools tab; that
  saves the tools in that design, not ones that were only in the old library.
- **G-code folder**: chosen again when Router CAM is installed.

## The CAM panel (`router-cam`)

The job is saved inside the design (`storage.get {"plugin": "router-cam"}` shows it),
so it is undoable and travels with the `.sc` file.

- **Stock** (the job setup): the stock's thickness and, optionally, its length and width;
  where X0 Y0 and Z0 are; the machine; cut into the spoilboard, safe height, the G-code
  file's name. See *Job setup* below.
- **Tools**: number, type (end mill, V-bit with its angle, ball nose, tapered or not, bowl bit or roundover bit), diameter, speed,
  feeds, depth per pass, pocket stepover. Double-click a tool to change it.
- **Operations**, cut from the top of the table down. **Profile**, **Pocket**,
  **Drill**, **V-carve** and the others below each open a form. Shapes are clicked in the
  model, or every shape of a kind is taken (outlines, round holes, optionally of one
  diameter, or the other inner shapes). Tools are chosen by name, seldom-used fields are
  folded under Advanced, and the form previews the toolpath as orange walls (not for a relief
  or Parts from bodies): SolidCraft 0.76 draws a plugin preview's bodies but not its
  sketches. A pick is stored as its curves, place and size (`picked`), so it is found again
  after the sketch changes. Double-click to change an operation; **Up**, **Down**,
  **Remove** act on the selected row. A script gives tools by number (`tool`), and with an
  operation's `id` only what is to change: the rest keeps its stored value.
- **Face** flattens the top of the whole stock (or a spoilboard): back-and-forth lines a
  stepover apart, along X or Y, in passes of the tool's depth per pass, with an optional
  lap round the edge after each pass. It needs no sketch, only the stock's size (or other
  operations whose drawing gives it). See *Facing* below.
- **Chamfer** breaks the edge of outlines, holes or inner shapes with a V-bit, to a width
  seen from above. **Engrave** cuts a line of a set depth along the sketch's open lines
  and arcs (those that close no shape), or along a shape's edge. See *Chamfer and
  engraving* below.
- **V-carve** needs a V-bit. It carves shapes and sketch text to their drawn
  edges, deeper where they are wide and up to the surface in the corners
  (`vcarve.rs` says how). A shape too wide for the bit or the depth limit is cut
  along its edge only, with a warning, unless the operation names a **flat
  clearing tool**: that end mill then clears the flat middle first, to the same
  depth, keeping clear of the sloped edge the V-bit cuts afterwards. The floor's
  corners keep a fillet the size of the end mill.
- A **Pocket** can name a thinner **rest tool** that finishes its corners and narrow
  places (see Rest machining for pockets).
- **Inlay** carves a V-carve inlay: the **pocket** in the board, and the **plug** that
  fills it, cut as a mirror image from a board of its own. See *V-carve inlays* below.
- **Relief** carves the upper surface of a 3D body with a ball nose: roughing in depth
  levels, then one finishing pass that follows the surface. See *3D relief carving* below.
- **Parts from bodies** (`parts`) makes the operations for flat panel bodies: each body's
  exact faces and edges (`model.faces`, `model.edges`) are laid flat (`router-cam-core/src/panel.rs`)
  into an outline, cuts through and recesses; pockets, drillings and a tabbed cut-out are added
  whose sketch is `body:<name>` (or `body:<name>@<depth>` for recesses, `body:<name>@<depth> from
  below` for those in the panel's other face). A panel with recesses in both faces lies with the
  face most of them are in up (a tie: the face up in the model; a rebate, which cuts into the lower
  face the outline is read from, must be up, so the panel is turned over for one, and refused with
  rebates in both); the other face's recesses, and the panel's cut-out, are cut from the bottom
  (`face`), the mouths of those recesses are not taken for cuts through, and a hole through one's
  floor is found in the upper face. The bodies are read
  again at every build and placed in a row along X, or in rows on the sheet when the stock has a size; panels the sheet has
  no room for go on further sheets, each built as a job of its own (`camjob::sheet_jobs`) with its own
  files (`name-sheet1.nc`, ...). Slots and recesses are cut the Stock form's
  fit clearance wider on every side, and a rectangular one as wide as the body is thick takes
  the stock's thickness; square notches in the outline (cross-laps, finger joints) are fitted the same
  way, tabs keep their size. The entry took the place of `add-tool` (the host allows 32): **Add tool**
  in the ribbon is now the `tool` form itself, where number 0 means the next free number.
- **Show path** draws the tool's way in the model as a 3D sketch `Toolpath`:
  cuts orange, rapid moves blue, one straight ink stroke per move.
- **Save tools**, **From library** and **Forget tool** keep a set of tools in the user's own
  settings (`user-storage`), shared between designs; a design with no job starts
  with them.
- **The machine** is kept there too: every Stock form applied stores its machine settings
  (`camjob::MACHINE_KEYS`), and a design with no job starts with them. Kept settings this version
  refuses are ignored. Scripts that run `setup` store them as well: give a script that must not
  touch the user's a `SOLIDCRAFT_SETTINGS_DIR` of its own, as `make-test-design.sh` does.
- **A change is checked at once** (`quick_build`): every entry that changes the job answers with
  `check`: `passed`, `not passed` or `not checked`. The check must never cost the change itself, so
  it gives up after 3 s or a quarter of the run's fuel (`control.usage`, read between shapes,
  operations and lines of G-code through `camjob::stop_when`), and a job with a relief is left out.
  So is one that `readable` turns down, because a reply over 1 MiB, or a 257th call to the app, ends
  the run and the change with it: a sketch of more than 700 curves or a guessed 900 kB (`sketch_bytes`:
  a spline is one curve however many points it has), more than 60 panels, or more to read than the
  calls the run has left.
  Check, Show path and Write G-code always run to the end.
- **The stock as a body** (`draw_stock`): the box `CAM stock`, made with `solid.box` and changed in place
  with `timeline.redefine`, so it stays in its place in the history and keeps its look. Its place comes from
  `camjob::board`, which shares `lay` and `datum` with the build. It is drawn after every change once the
  stock has `show_stock` (set by the first `setup`; a job from before 0.53 has none until then), and by
  Show path; Check and Write G-code leave the design as it is. A job the plugin cannot safely read after a
  change (`readable`), an open sketch or a rolled back history leaves it as it was, with a note.
  X0 Y0 is marked on it by the cone `CAM zero` (a body: a live preview shows no sketches, and lines at the
  sketch's origin would lie along the app's axes). With no operation
  yet, the first sketch stands for the drawing (`first_sketch_extents`); the build itself never does that.
  `sketch_names` leaves out the sketches the plugin draws, so a first cut never takes one of them.
  `body_names` leaves the body out, so it is neither a part nor a model. Both bodies are known by the
  step that made them (`drawn` in the job holds its id), so renaming a body or a step changes nothing.
  A second step each, `surface.stitch` with `stays_surface` (`SKINS`), makes them closed surfaces: Extrude,
  Hole and the rest join and cut solids only, whichever bodies the design has. (A component of its own is
  not enough: in a design with no other body a cut takes every body.) A solid board from before 0.54 gets
  the step at the next change, but only while `model.faces` still shows it whole: a part that was joined to
  it must not become a surface. SolidCraft before 0.73 ignores `stays_surface`, hence `min_host_version`.
  `test-stock-body.sh` tests all this.
- **Duplicate** (`duplicate-op`) copies an operation in after itself; from the panel its form opens too.
- **Write G-code** also writes a drawing of the job (`<name>.svg`, opens in a browser or
  Preview): the sketch, what each operation cuts at the tool's width (darker is
  deeper, tabs show as lighter gaps), rapid moves, where X0 Y0 is, and the list
  of operations. It is drawn from the same moves the G-code is written from.
- Every Check and Write G-code also **simulates** the job: the board is cut, move by move,
  with each tool's shape. Check shows how much wood comes off; Write G-code adds a shaded
  picture of the board as cut (`<name>-cut.png`). See *Material-removal simulation* below.
- **Check** builds the program and shows its length, time, tool changes and
  warnings, or the reason it cannot be cut. **Write G-code** does the same and
  writes the file and the drawing into the folder granted to the plugin when it was installed
  (it can write nowhere else).

Every button is an ordinary command (`router-cam.profile`, `router-cam.write`, ...),
so a script or an agent can do all of it; `make-test-design.sh` builds a job that way.

## Job setup

All of this is in the **Stock** form. A design saved before these settings existed has
none of them and is cut exactly as before: the stock is as big as the drawing, X0 Y0 is
the sketch's origin, Z0 is the top of the stock, and no machine is checked.

- **Stock length and width.** Left at 0, the stock is taken to be the drawing's own
  extents. Given, the stock lies round the middle of the drawing, or with its lower left
  corner on the sketch's origin (**Stock position**), and the safety check refuses any
  cut whose tool centre is more than the tool's radius off the stock: a cut round a part
  drawn right up to the edge is allowed, a drawing bigger than the board is not. **Show
  path** and the picture draw the stock's edge in grey.
- **X0 Y0**: the sketch's origin, a corner of the stock, or its centre. The toolpaths do
  not change, only the numbers written, and the G-code's second line says which it is.
  Show path marks the place with a red corner.
- **Z0**: the top of the stock, or the machine bed. With the bed, every height in the
  file is one stock thickness higher, so a cut through ends on the bed however thick the
  board really is; each file then says "zero Z on the machine bed".
- **Machine**: none, a Onefinity Gen 2 Elite size, or custom travel. The check adds up
  how far the program moves in X, in Y and in Z, rapid moves and the safe height included,
  and refuses a program that needs more than the machine has.

Travel used for the Gen 2 Elite, X x Y x Z in mm: Woodworker 838 x 838 x 160, Journeyman
1244 x 838 x 160, Foreman 1244 x 1247 x 160. X and Y are the cutting areas on Easel's
machine page for the series (33 x 33 in, 49 x 33 in, 49 x 49.125 in:
https://www.easel.com/partners/machines/onefinity-elite-series-gen2, read 2026-12-12),
rounded down. Z is the Z-20 slider's "160mm of total travel distance" from Onefinity's
launch post (https://forum.onefinitycnc.com/t/36549), which gives the Foreman 49 in by
49-3/8 in; the smaller figure is used. Onefinity's own product page could not be read by
a script, and none of this has been measured on a machine: use **custom** once it has.

What the travel check cannot know: where on the table the stock is clamped, how long the
bit is, and how much room is under the gantry. It says whether the job can fit the
machine at all, not whether it fits where the stock happens to be. It warns (without
refusing) when the stock is bigger than the working area, and when stock thickness plus
safe height is more than the Z travel.

## Facing

- The tool's centre runs from edge to edge of the stock and no further, so the cut reaches
  one tool radius past the stock on every side and the whole top is cut. Leave that much
  room for clamps. Each pass starts with a straight plunge at the lower left corner, where
  only a quarter of the tool is over the stock.
- The lap round the edge matters when the faced area is part of a bigger board (a
  spoilboard): without it the uncut board is left with a scalloped edge.
- Operations after a facing are cut from the new surface: their depths are measured from
  it, and a cut through still ends at the same place on the bed. With one file per tool
  and Z0 on the stock, the files after the facing file say "zero Z on the faced surface"
  and are written from that surface; a warning says so. With Z0 on the bed nothing is
  zeroed again. When the facing and what follows use the same tool they share a file,
  measured from the first top.
- To flatten a spoilboard: no sketch, **Stock** set to the area's length and width with
  its thickness, Z0 on the machine bed or the top, the machine chosen so the area is
  checked against its travel, a wide surfacing bit as the tool, and one **Face** operation.

## Chamfer and engraving

- Both reuse the profile cut (`path::profile_at`): a profile runs half a tool's width
  off the edge, a chamfer runs the V-bit's tip a small distance off it, an engraving
  along a shape runs on the line itself.
- A chamfer is asked for by its **width**. The bit's tip runs **tip outside the edge**
  (0.5 mm unless changed) off the part, because the very tip of a V-bit cuts poorly, and
  the depth is (width + tip distance) / tan(half the bit's angle): a 90 degree bit, 1 mm
  wide, 0.5 mm out, cuts 1.5 mm deep. A chamfer wider than the bit can reach is refused
  with the bit width it would need.
- With a **roundover bit** (`round_radius`) a chamfer rounds the edge instead: the rim of the
  bit's flat tip (its diameter less twice the radius; none on a point roundover) runs on the
  line, the radius deep, and the width and tip distance are not used (`chamfer_cut`). It is
  the same operation because it cuts the same edges. The bit
  does nothing else, and nothing else takes it. From a CarveCo file: `RoundoverTool`.
- Chamfer before the cut-out profile, while the part is still held by the stock. Outside
  corners are rolled round, so they stay sharp in plan; inside corners keep the bit's
  own shape.
- **Engrave, open lines** follows every line and arc of the sketch that belongs to no
  closed shape, joined end to end where they meet. Deeper than one pass, the tool goes
  there and back, a pass lower each way. The width of the line is the tool's: with a
  V-bit, 2 x depth x tan(half angle); with an end mill, its diameter. The line is not
  offset, so the cut is centred on what was drawn.
- Open lines count towards the drawing's size (and so the default stock), and the
  checker holds them inside the stock like every other cut.
- Limits: the chamfer assumes the stock's top is where the job says (a board 0.3 mm
  thicker gives a chamfer 0.3 mm wider with a 90 degree bit); engraving does not follow
  an uneven surface. Sketch text is carved with V-carve, not engraved along its centre
  line: the host gives text as outlines only.

## Inside corners: dogbone and T-bone

- A round tool leaves its own radius in every sharp inside corner, so a square tab will
  not go into a slot cut as drawn. **Inside corners** on a Profile or a Pocket adds a
  relief at each such corner: the tool also runs out into the corner and straight back.
- **dogbone**: along the corner's diagonal, until the tool's edge is on the corner. Both
  walls are cut into a little (0.41 of the tool's radius past each, at a right angle).
- **t-bone**: along the longer of the corner's two edges, until the tool's edge is on the
  corner. Only the shorter wall is cut into (by the tool's radius); the longer walls, the
  ones a tab bears on in a slot, stay whole.
- Which corners: those between two straight edges that turn 30 to 150 degrees towards
  the tool. On an inside profile or a pocket, the shape's own corners; on an outside
  profile, the corners of notches; in a pocket, also the corners where islands leave a
  notch. Corners where an arc meets a line get none, nor do the many small corners of an
  imported curve.
- In a pocket the reliefs are on the pass along the wall, once per depth level. A
  corner the tool cannot get to (a slot narrower than the tool) gets none, and a
  warning says how many; so does a shape with nothing to relieve.
- Limit: the relief is not checked against other shapes. A relief closer than a tool's
  radius to a neighbouring cut joins it.

## Material presets

- The tool form's **Material (starting feeds)** fills in feed, plunge feed, depth per
  pass and spindle speed for that tool: softwood, hardwood, plywood, MDF or acrylic.
- They are **starting points**, not a cutter maker's chart. Softwood is the plugin's own
  defaults, which come from Onefinity's example Redline files (2540 mm/min, plunge 1524,
  2.54 mm per pass with a 1/4 in end mill; less for a thinner tool). The others scale
  those by rules of thumb:

  | Material | Feed | Plunge | Depth per pass | Speed | 6 mm end mill |
  |---|---|---|---|---|---|
  | softwood | x 1.0 | x 1.0 | x 1.0 | 18000 | 2500 / 1500 mm/min, 2.5 mm |
  | hardwood | x 0.7 | x 0.5 | x 0.7 | 18000 | 1750 / 750, 1.8 mm |
  | plywood | x 0.9 | x 0.7 | x 0.9 | 18000 | 2250 / 1050, 2.3 mm |
  | MDF | x 1.0 | x 0.8 | x 1.0 | 18000 | 2500 / 1200, 2.5 mm |
  | acrylic | x 0.6 | x 0.3 | x 0.5 | 12000 | 1500 / 450, 1.3 mm |

  (`camjob::material_preset`.) They assume a 2-flute cutter. None has been cut.
- The numbers are filled in when a material is chosen, replacing what the form holds,
  and again when the tool's diameter or type changes under it. In between they can be
  edited freely. "as entered" leaves the numbers alone. The material is per tool, kept
  with it in the tool library.
- Not covered: the cutter's flute count and coating, the router's real speed range (a
  trim router has a dial, not an S word), aluminium, and the feed limits of the machine.

## V-carve inlays

A V-carve inlay is two parts with matching sloped walls: a pocket, and a plug that is
glued into it face down and then sawn or planed flush. One **Inlay** operation makes
one part; both take the same shapes, the same V-bit and the same three depths.

- **Pocket depth**: how deep the pocket's flat floor is.
- **Plug goes in by** (start depth): how far the plug enters the pocket. It must be less
  than the pocket's depth; the difference is the glue gap under the plug.
- **Plug stands clear by** (flat depth): the gap left between the two boards, where the
  plug is sawn off. The plug is cut this much deeper than its start depth.

How each part is cut:

- **Pocket**: an ordinary V-carve to the pocket depth, its flat floor cleared first by
  the flat clearing tool.
- **Plug**: everything *round* the shapes is carved away inside a border (the shapes'
  extents plus **Plug border**), so the shapes are left standing. The bit's cone meets the
  drawn edge at the start depth and cuts past it above that, which makes the plug's top
  smaller than drawn by the same amount the pocket narrows going down. The passes start
  at the board's real surface. Then the whole toolpath is mirrored left to right within
  the border, because the plug goes in face down.
- The plug is **a job of its own**: a copy of the design (Save As) holding only the plug
  (and a facing of its board, if wanted). A job that mixes a plug with other operations
  is refused, since they are different boards. Set that copy's stock to the plug's board.

Checks made before anything is written:

- The V-bit must be wide enough for the cut's full depth (pocket depth, or start + flat
  depth for the plug); the message gives the width needed.
- A part with a flat floor needs a flat clearing tool.
- **Seating**: a round end mill cannot clear narrow places between shapes or the tips of
  sharp corners of the floor. Where that would leave wood standing higher than the gap
  the other part needs (the glue gap for the pocket, the flat depth for the plug), the
  job is refused, with the clearing tool size that always works (`path::left_standing`).
  A 1/8 in clearing tool and gaps of 2.5 to 3 mm suit most lettering.

How the fit was tested: both parts' toolpaths are replayed onto a height grid and the
plug is laid face down in the pocket. In the Rust test (`cam.rs`, a triangle) and in
`tests/check_inlay.py` (replays the written G-code files, independent of the Rust code;
run on the test inlay and on the workshop sign's lettering) the plug never stands where
the pocket has no room and the sloped walls meet to within the grid's error (0.2 mm
cells). No inlay has been cut.

Limits: the fit assumes both boards' tops are where Z was zeroed and that the bit's
angle is what the tool says; a bit one degree off leaves a visible gap or stops the plug
short. The plug's border is a rectangle; its edge gets a sloped wall that serves no
purpose. Shapes nested more than one deep inside a shape are not handled. There is no
allowance setting for a looser or tighter fit.

## Bowl bits

A **bowl bit** (`corner_radius`) is flat in the middle and rounded at its corners: a tray's
floor then curves up into its wall.

- Only a **Pocket** to a depth and an **Engrave** take one; anything else says why not
  (`misfit` in `camjob.rs`, which also keeps bowl bits and ball noses out of flat clearing
  and rest cuts). Engrave takes ball noses too, for juice grooves.
- The rings of a pocket lie at most as far apart as the flat middle reaches, plus what its
  corner rises in 0.01 mm, less again where the shape has corners sharper than 60 degrees
  (`floor_step`): the floor is flat to 0.01 mm however the stepover is set, but never with
  rings closer than 0.05 of the diameter. On a 1/2 in bit with 1/8 in corners that is about
  0.28 of the diameter.
- A pocket shallower than the corners are round is cut further out, so that it opens to the
  drawn line at the wood's face (`narrower`).
- A rest tool must be a bowl bit with the same corner radius.
- From a CarveCo file: `RadiusedSlotDrillTool`, and `RaisedPanelCoveTool` where its shape
  numbers are a radius and the full width. One rounded all the way in is a ball nose.

## Two-sided jobs

An operation's `face` is `top` (also when it is missing: older designs) or `bottom`. The
stock has `flip` (`left to right` about a line along Y through the stock's middle, or
`front to back`), `pin_tool` (0 for none) and `pin_depth`.

- `side_jobs` gives a job with any bottom operation as two jobs, each the whole job with
  `stock.cut_side` set and `-top` or `-bottom` in its file name. `build_with` parses every
  sketch and model of the whole job, so the stock lies the same for both, then keeps only
  its side's operations. The plugin builds one program per sheet and side, labelled
  "top", "bottom", "sheet 2, top".
- The bottom's sketch shapes (polylines turned round again after mirroring, bulges
  negated), open lines and models (Z negated too) are mirrored about the stock's middle;
  the program's X0 Y0 stays put. A relief's boundary sketch is placed by its plane and
  then mirrored. `Built.placed` maps a bottom point back into the design, up from the
  board's bottom face, for Show path.
- A relief from the bottom: `height_map`'s `above` puts the stock's surface the board's
  thickness less the model's height above the model's highest point (its underside), so
  the model lies in the board as for the top. Taller than the board: refused. With a top
  relief of the same body, the web between the two floors is worked out (the top's floor
  on a 1 mm grid) and warned about below 0.3 mm or above 3 mm.
- Since 0.46.1 a relief's Deepest cut is its floor even below the model's widest point
  (before, it could only raise the floor). A model with straight sides (a puck) has its
  widest point at the top of its side seen from above and at the bottom seen from below,
  so in 0.46.0 neither side cut the side and the web was the side's height, whatever
  Deepest cut said.
- Facing on the top makes the bottom's stock that much thinner.
- Pins: an end mill plunged (the `drill` path) to the board's thickness plus `pin_depth`,
  on the flip line, centred in the gaps between the drawing and the stock's ends; at least
  the pin's diameter plus 6 mm each, or refused. The safety check's `max_overcut` is
  `pin_depth` for that side only.
- Refused: a stock with no length and width; X0 Y0 at the sketch origin without pins; an
  inlay from the bottom.
- The bottom's simulation starts from a fresh board.

## Rest machining for pockets

A big tool clears a pocket quickly but leaves its own radius in every inside corner, and
cannot enter places narrower than itself. A Pocket's **Finish its corners with** names a thinner
end mill that afterwards cuts only what the pocket's tool could not reach.

- The pocket itself is cut exactly as without a rest tool. The rest cuts follow it as an
  operation of their own, "name: rest cuts", in their own G-code file when files are split
  by tool. The Operations table shows the rest tool with what is cut: "inside +T2".
- Where it cuts: the thin tool follows its own offset rings, but only along the stretches
  where it would meet wood the big tool left. That is inside corners, necks narrower than
  the big tool, and parts of the shape the big tool could not enter at all.
- Each stretch starts and ends in space the big tool has already cleared to full depth, so
  the thin tool plunges into air there. A part the big tool never entered is ramped into,
  as an ordinary pocket is. Stretches that lie together (one corner, one neck) are cut
  together, from the cleared side towards the wall, at each depth in the rest tool's own
  depth per pass.
- Refused: a rest tool that does not exist, is a V-bit, or is not thinner than the pocket's
  tool. A pocket the big tool cannot enter anywhere is still refused, as before: give that
  pocket the thin tool instead.
- A rest tool with nothing to cut (a round pocket) is left out, with a warning.
- Limits: corners keep the rest tool's radius. Dogbone and T-bone reliefs are still made
  by the pocket's tool. The wood the big tool left stands full depth in the corners, so
  the rest tool's first stretch in each takes a wider bite than its stepover; its depth per
  pass is what keeps that safe. 
- Tool changes: the rest cuts come straight after their pocket, while the board is still
  whole. If the pocket's tool is used again later (a cut-out), that is one more tool change,
  and a warning says so.

### On the flat floor of a V-carve or an inlay

A V-carve or an Inlay with a **flat clearing tool** takes a rest tool as well (**Finish its corners with**, under Advanced).
The flat floor of a wide shape is cleared by the clearing tool, then the rest tool cuts
what that tool left of the floor (its corners and narrow places), then the V-bit carves
the edges as before. The clearing and the carving are cut exactly as without a rest tool.

- A floor the clearing tool cannot enter at all is cleared by the rest tool alone, if it
  fits. If the clearing tool fits in none of the floors, a warning says it is not used.
- An inlay must seat: what counts is then what the rest tool leaves, so a thick clearing
  tool that was refused on its own ("leaves wood standing in narrow places") is accepted
  with a thin enough rest tool after it. The refusal names the size that always works.
- Refused: a rest tool with no flat clearing tool, or one not thinner than it.
- The floor's corners keep a fillet the size of the rest tool (a warning says so).

Checked two ways: a Rust test compares against clearing the whole pocket with the thin
tool (everything that would clear is cleared by one tool or the other, and nothing nearer
a wall than the tool's radius), and `tests/check_rest.py` does the same from the written
G-code files and the sketch, independently of the Rust code. Given the floor's inset it
checks a V-carve's or an inlay pocket's floor the same way; it cannot read a sketch with
splines. Slivers under 0.1 mm thick at the very edge of what the rest tool can reach are
reported, not failed (0.18 mm² in all on the workshop sign's lettering).

## 3D relief carving

**Relief** cuts the upper surface of a body in the design: everything a tool coming
straight down can reach. It needs no sketch.

- **What is carved.** The body named in the form (empty: the design's first visible
  body), where it lies in X and Y. The body's highest point is Z0, the top of the stock,
  so the stock must be at least as thick as the model is tall from its lowest carved
  surface to its top; otherwise the job is refused. **Deepest cut** is the carving's depth below the top:
  anything of the model lower becomes a flat floor there, and round the model the carving
  goes down to it, below the model's widest point if it is lower (0: to the widest point). Undercuts and the
  sides of vertical walls cannot be reached and are left as the tool's shape leaves them.
- **Room round the model.** With a board size set and no boundary sketch, where the board
  reaches more than a margin past the model's extents (the wider of the two tools' diameter
  and 1 mm more), the carving takes that margin in, at the floor, and both tools' edges stop at
  its line as at a boundary's (inside the line). The model then stands on a flat floor in a
  rounded-cornered pit, with both tools reaching the floor beside it. On a side where the
  board's edge is nearer, the carving goes to the edge and the tools past it, as before.
  Up to 0.48 only the model's extents were carved: a ball in a bigger board sat in a square
  pit with its corners sunk into the waste, wood standing between them along each side, and
  the roughing tool's wider edge stepping past the finish.
- **In the panel.** The **Relief** button opens the form with the first body and the
  first ball nose filled in. The Operations table shows the body where other rows show
  the sketch, "model +T1" when a roughing tool is named ("in Edge +T1" with a boundary
  sketch Edge), and "full" or the deepest cut.
  Every operation's button runs the operation's own entry (a click opens the form); there
  are no `add-*` entries any more, so 27 of the 32 a plugin may have are used.
- **Boundary sketch.** Name a sketch in the form and the carving keeps to its closed
  shapes; the rest of the model is left uncut. A shape drawn inside a shape is a hole in
  it and is left standing (shapes are counted from the outside in: carved, left, carved).
  The sketch may be on the XY plane, on the model's top, or on any plane level with them;
  one on a tilted plane is refused. **At the boundary the tool stays** *inside the line*
  (the default: the tool's edge stops at the line, so nothing is cut beyond it and the
  wall at the line has the tool's own shape) or *on the line* (the tool's centre runs to
  the line: the carving is complete up to it, and the tool cuts half its width beyond).
  The roughing tool's edge goes no further than the finishing tool's. After the
  back-and-forth passes each tool runs once along the boundary's edge (roughing: at every
  depth level), so the carving reaches the line on all sides, not only where the passes
  end on it (ramped into like every relief cut, see **Ramping in**). The Operations table shows "in SKETCH" for such a relief, and Check says how
  much of the model lies inside the boundary. A boundary that lies off the model, or a
  sketch with no closed shape, is refused. An empty field in the form keeps the boundary
  it had; type `none` to take it away. Where the roughing tool cannot follow the finishing
  tool (corners of the boundary, narrow places between the boundary and the model), a
  warning says how deep the finishing tool then cuts in one pass. The drawing's extents
  (the stock, when no size is set) do not count a boundary sketch: the model is what is cut.
  `tests/check_boundary.py DIR sketch.json OPERATION inside|on [PASS]` checks written files
  against the sketch with shapely: no tool position outside where it may be, the edge
  followed all the way round, no place inside further than a pass from a cut, and (with
  `RAMP ROUGH_RAMP` after PASS) every roughing cut along the edge ramped no steeper than
  that from its start.
- **Tools.** A new tool type, **ball nose**, for reliefs and engraved grooves (a pocket, profile or drill
  given one is refused). A flat end mill may carve too, with a warning that it leaves
  steps on slopes. A V-bit is refused.
- **Tapered ball nose** (`tip_radius`, `taper`: each side's angle from the axis, `diameter`:
  the widest, usually the shank). Stepover, ridges, ramps and starting feeds go by its ball,
  not its diameter. The carving, the simulation and the drawing take the shape from one
  place, `sim::End`; tests compare it with the lowest of the balls that fit inside the tool.
  It is tried only as wide as it can touch at the model's depth, and the search stops at the
  highest wood near by, so it costs little more than a plain ball. The grid is made coarser
  to keep within the app's time and memory (`fit_grid`): 0.17 mm for 200 x 150 mm, 0.3 mm for
  300 x 300 mm. A tip
  finer than the grid is refused. The shank above the cone is taken as no wider than
  `diameter`, and how long the flutes are is not known. CarveCo's `RadiusedConicalTool`
  comes in as this type.
- **Roughing** takes the bulk off in depth levels of the roughing tool's depth per pass,
  back and forth at that tool's own stepover, staying **Left on by roughing** (0.5 mm)
  above the surface. Each level cuts only where wood stands above it. The roughing tool
  is the **Roughing tool number** (an end mill is usual), or the carving tool itself; with
  the same tool, roughing is left out when the model is no deeper than one depth per
  pass. Roughing is an operation of its own, "name: roughing", in its own file when files
  are split by tool.
- **Finishing** is one pass over the whole model, back and forth along X or Y, the lines a
  **Stepover** apart (a tenth of the diameter by default). The tool's tip is set as low
  as it can go at each point without any part of its rounded end entering the model.
  Check shows the depth, the spacing of the lines and the height of the ridges a ball
  leaves between them on a level surface (0.015 mm for a 6 mm ball at 0.6 mm).
  Points within 0.01 mm of the straight move between their neighbours are left out, the
  distance taken both square to the move and in height at the point's own X and Y: on a
  steep side (a free-standing ball) a point close to the move can be well above or below
  it there. Up to 0.45 that put moves up to 0.06 mm into such a model, and the safety
  check refused the job.
- **How the surface is read.** The host hands the plugin the body as triangles
  (`model.mesh`, at most 16,384 of them, and a refused read ends the command). The plugin
  reads to within 0.2 mm first, then 0.1, 0.05 and 0.02 mm for as long as the last answer
  leaves room for the next. A warning names the tolerance reached when it is not 0.02 (the
  test model, a dome and a cone, is read to 0.05). A body too detailed even at 0.2 mm is
  refused by the host. The triangles are dropped onto a grid 0.1 mm apart (coarser for
  models over about 110 x 110 mm, so the grid stays at 1.2 million points; a warning says
  so), the surface's height at each point. Where an edge between triangles stands above
  the surface the points round it say (a ridge, a crease, a wall's top), the points of its
  grid square are raised just enough to reach it: all four by the excess when it is small
  (at most half a grid step), otherwise the lowest of them up to one level. A tool set
  down on a point is tried at its grid points, then across the grid squares round where it
  touches (16) and round the point near its edge that comes closest (4), at 7 x 7 points a
  square, the surface taken as running straight between the corners: a ball's side curves
  up between grid points, and on a steep slope that is more than the grid points show. On a
  sphere a ball's tip is within 0.02 mm of where it touches, above or below, up to 80
  degrees (up to 0.08 mm below past that, beside a floor); up to 0.45 the highest surface
  near each point was taken, which left slopes proud by up to about two grid steps times
  their steepness (0.34 mm at 55 degrees on a 0.1 mm grid). Setting the tool down takes
  about 2.5 times as long as then. Triangles
  cut the corners of a rounded surface by up to the reading tolerance, so the whole surface
  is taken that much higher: the carving errs on the side of leaving wood, never cutting
  into the model. A job whose working-out would run long (a thick tool at a fine stepover
  on a big model) is followed on a coarser grid, with the same warning.
- **Ramping in.** No relief cut starts with a plunge into wood. Each cut (a run of
  roughing at one level, the finishing passes, a cut along a boundary's edge) starts on
  top of the wood and goes down along its own path at a profile's ramp angle, one depth
  per pass in three tool diameters (2.5 mm in 18 mm for a 6 mm tool), never below the
  heights the path itself has. A cut starts a ramp's length along its path and ramps
  back to the beginning, then runs the whole path, so only that first stretch is gone
  over twice; a closed edge is ramped round. The ramp moves are written at the ramp feed.
  - *Roughing* ramps from the level before, which is where wood stands when a level is cut.
  - *Finishing* ramps from the wood roughing left. The plugin runs the roughing cuts on
    a board of its own (the simulation's height grid, about 0.13 mm on the test model)
    and takes, at each place along a finishing cut, the highest wood anywhere under the
    tool. The cut starts at that height and is never further below the wood under it
    than the ramp allows for the way it has gone. Where roughing has cleared down to its
    allowance the ramp is short; where the roughing tool could not go (corners of a
    boundary, a narrow place) it is as long as the wood is deep. Wood taken by earlier
    finishing passes is not counted, so the ramp is never shorter than it should be. With
    no roughing tool the wood stands at the stock's top, and the ramp starts there.
  - What it costs in cutting time, on the test jobs: the model alone 8.2 minutes (7.1
    with plunges), the boundary test job, whose finishing is in 80 separate cuts, 4.0
    (2.9 with plunges; 5.7 when finishing ramped from the stock's top, as 0.33.0 did).
  - `tests/check_ramps.py DIR OPERATION ball|flat ball|flat RAMP [ROUGH_RAMP]` checks a
    written relief without the plugin's code: it cuts a board of its own with the roughing
    moves, then follows each finishing cut and fails where the tool is further into the
    wood under it than the ramp allows (0.15 mm over, its grid's error), or where any
    cut comes straight down after its start. Roughing cuts are measured from their start.
- **Safety.** Before writing, every cutting move is tried again against the height grid
  with the tool's shape; a move that would enter the model by more than 0.03 mm refuses
  the job. The usual checks still run on the written program (rapids, stock, travel).
- **Limits.** One body per operation, cut over its whole box: there is no boundary
  sketch, so stock around the model is not cut and the model's own base plate is the
  floor. The model's top is taken as the stock's top: a model that should sit below the
  surface needs Face first, or a taller model. Roughing with a big end mill leaves more
  than the allowance where it cannot fit (inside corners of the surface); the finishing
  pass takes that in one go, so use a roughing tool no more than about twice the ball's
  diameter. No rest finishing with a smaller ball, no pencil or waterline passes.
- **Imported meshes.** The host hands a plugin at most 16384 triangles a reply. A body
  with more faces than that is read in pages (`model.mesh` with `first`), which needs
  tangency-labs/solidcraft#30616; up to 1.5 million triangles. A refused command ends a
  plugin's run, and a plugin with panels cannot ask the host what it supports (importing
  `craft:host/capabilities` passes `plugin check` and then fails to run, in 0.67.0), so
  the relief has a switch for it, "Read big meshes in full" (`big_mesh`), off until then;
  with it off the job is refused with the advice to use Reduce Mesh. Tested against a
  stand-in for that pull request in `tests/relief.rs`, not yet in a real app.
- **Big jobs.** The app gives a plugin 128 MiB and stops Check after 30 s. A relief's passes
  are held as grid points and heights, its program is counted before it is written (the whole
  of one longer than `MAX_FILE` is never held, so `Program.text` is empty then and each file
  is checked as it is made), and the path drawn in the model is cut down to 18,000 points (a
  3D sketch holds 20,000 lines). `tests/memory.rs` holds a detailed 305 mm relief to all this.
  Reliefs of 610 x 610 mm take under 50 MiB, very detailed ones of 406 mm 88 MiB.
- **Files.** The host writes files of at most 1 MiB. A program that would be bigger is split
  by its moves (`gcode::split`) into `-part1`, `-part2` and so on, each checked on its own;
  a part that carries on a cut comes down at the plunge feed where the one before stopped.

Checked two ways: Rust tests against a dome and a cone whose heights are known by formula
(the ball never enters the surface by more than 0.02 mm and stays within 0.15 mm of it;
roughing stays its allowance off), and `tests/check_relief.py`, which shoots rays at the
model in SolidCraft itself (exact geometry, not the triangles the plugin read) and replays
the written G-code over them with the tool's shape. On the test job (`relief-job.sc`: a
24 mm dome and a cone on an 80 x 52 block, 6 mm end mill roughing, 6 mm ball) the ball goes
0.001 mm into the model at worst, roughing comes no nearer than 0.53 mm, and beyond the
0.56 mm fillet a 6 mm ball must leave where the dome meets the block, at most 0.35 mm
stands (on the dome's 60 degree foot). Computing that job takes about 2.5 s of the 30 s a
plugin command is given, and a fifth of its fuel.

## Material-removal simulation

Each time a job is built (Check, Show path, Write G-code) it is also cut out of a
simulated board: a grid of heights seen from above, lowered under each tool's real shape
(flat end, ball, or V of its angle) along every cutting move, in the job's order. A
height grid is all a 3-axis machine can make of a board, so the result is what the wood
would look like, to the grid's fineness.

- **Check** adds a line, "Simulated": the wood removed in cm³, the deepest cut, and the
  area cut right through.
- **Write G-code** also writes `<name>-cut.png`: the board from above, lit from the upper
  left, wood colour darkening with depth, and dark grey where it is cut through. Tabs,
  V-carved letters, dogbones, rest cuts, a faced surface and a carved relief all show as
  cut. It opens in any picture viewer.
- **One more safety check.** A rapid move that comes down into wood no earlier cut has
  cleared (by more than 0.1 mm, with the tool's shape) refuses the job, like any other
  failed check. The G-code checker already refuses a rapid below the top where no cut
  passed; this one also knows how wide the cleared place is and which tool comes down.
- **The board.** The stock from Job setup. With no size given it is the drawing and a
  tool's width round it, so the edge of the picture is not the edge of the real board.
- **The grid** is 0.1 mm at the finest and at most about 900,000 cells, so a 300 x 150 mm
  board is simulated at 0.22 mm and a 1244 x 838 mm bed at about 1.1 mm. It is made
  coarser again for a job with very long cutting. Detail finer than a cell (the very tip
  of a V-carved corner) is not shown. The picture shows a pixel for each cell and stays under
  1 MiB, the most a plugin may write in one file.
- **Limits.** It simulates the moves the G-code is written from, not the written file read
  back, and takes the tool as its cutting end only: a holder or a shank rubbing a deep
  wall is not seen, nor is a cut deeper than the flutes are long. It shows nothing in the
  3D view: a plugin cannot draw there, and cannot insert a picture or a mesh from the
  folder it writes to. Nothing is compared with the drawing: a cut through a neighbouring
  shape shows in the picture but is not refused.

Checked two ways: Rust tests against shapes with known answers (a slot's volume, a ball's
and a V-bit's own profile, a sloping cut against the same cut in 3000 small steps, a
rapid into uncut wood), and a second simulator written separately in
Python (not in this repository) that reads the written G-code files, sets the tool down every quarter millimetre,
and compares wood removed, deepest cut and area cut through with the plugin's figures.
The two grids differ, so the figures agree to about a cell's width on each slot: within
3 % on every design tried, and so the plugin's figures are good to a few per cent, no more. Two
of the plugin's pictures are kept as examples: `sim-workshop-cut.png` and `sim-relief-cut.png`.

## Automatic tool changer (ATC)

**Stock** has a switch, "Automatic tool changer (ATC)", for a machine that changes its
tools itself and measures each one on a tool setter (the Redline with Onefinity's Easy
ATC, Tool Change Mode "Easy ATC", controller software 1.5.14 or later). It is off by
default. With it on:

- The job is always one file, whatever "One G-code file per tool" says.
- Z is zeroed once for the whole job. The file's first lines say so, and on which
  surface: `(For a tool changer with a tool setter. Zero Z once, on the stock, with a
  tool the machine has measured)`. Onefinity's order is: measure the tool on the setter,
  then set Z zero.
- The file lists the tools it needs, `(  T2 = 1/8 in end mill, 3.175 mm)`. `T2` picks
  whatever the controller's tool table calls tool 2, so the numbers in the plugin's tool
  library have to be the numbers in that table.
- Each change is written as RealTime CNC's own post writes it: `M5`, `G53 G0 Z0`, `T2`,
  `M6` on its own line, then `M3 S<rpm>`. No `G43` (the controller applies the measured
  length itself) and no `M0` (a pause stops the changer from carrying on).
- After `M6` the tool goes fully up (`G53 G0 Z0`), then sideways to the work, then down.
  Without the switch the file follows the vendor's post and moves to the safe height
  straight after `M6`; nothing published says where a tool changer leaves the tool, and
  that move could come down over the magazine.

In every single file, with or without the switch, the X and Y of the first move after a
tool change are both written, even where the tool is going back to where the last one
stopped, and the checker refuses a program that cuts after `M6` before going to an X Y
position.

Checked: Rust tests on the order of lines round each change; the Python checker on four
jobs written this way (plate, faced sign, workshop sign, welcome sign); RTS-X 1.7.15
read all four with nothing dropped and the same path as ours. Not checked: any of it on
a machine or a controller. Not known: where the machine stands after a change, what it
does when the file's first tool is already in the spindle, and what it does for a tool
that is not in the magazine (one user reports a prompt to fit it by hand). The time
estimate does not count changing and measuring. Onefinity's first ATC release did not
support dust covers.

## Read by RTS-X, the Redline's own program

RealTime CNC's RTS-X (what the Onefinity Redline screen runs) also runs on a Mac with no controller
attached: "Bypass Controller", then FILES and OPEN. It parses the file and draws it but cannot run it.
Each load leaves its parse in the temporary folder; a copy was kept per load
and compared with our own reading of the same file.

With RTS-X 1.7.15 and all 43 files the test designs write at 0.34.0 (19 jobs, 47 to 16,696 lines):

- every file was called valid, with no message; every line that is not a comment was kept unchanged
  (`%`, comments in brackets, `T2` and `M6` on their own lines, `G53 G0 Z0`, `G2`/`G3` with `I J`);
- its path passes through the end of every one of our moves, in order, with nothing left over;
- it splits each arc into chords that sag at most 0.002 mm, and every chord end lies on our arc
  (radius, sweep and height on helical ramps) to within 0.0001 mm; path extents equal ours;
- its time is 1.1 times the time at the written feeds, with nothing for rapids. Per job that is 0.86 to
  1.10 times the panel's figure (which charges rapids and nothing extra), so the two agree on scale.

What this does not show: nothing ran. There is no controller, so acceleration, soft limits, the tool
change, the spindle and probing are untested; RTS-X draws `G53 G0 Z0` as if machine zero were the work
zero; and it accepted every file, so it says nothing about what it would refuse. RTS-X itself crashed
twice while redrawing after many loads in quick succession (each time after the parse had finished, in
Qt's painting of a label and of the progress bar); the file open at the first crash loaded again alone.

## Building

```bash
./build.sh                       # native tests, wasm build, plugin check, plugin tests, dist/router-cam.zip
./make-test-design.sh            # rebuild the stored-job test designs in router-cam/tests (build.sh runs it)
./write-design.sh OUT design.sc  # write a design's G-code into OUT without the app (scratch HOME and plugins folder)
./migrate-design.sh OUT design.sc # copy designs made with sccam-cam, with their jobs carried over
```

- `router-cam/` is the package (manifest, built component, test cases).
- `router-cam-core/` is the CAM code, a plain library: `sketch.rs` reads `sketch.inspect`,
  `path.rs` and `vcarve.rs` make toolpaths, `gcode.rs` writes the program, `verify.rs` checks it,
  `preview.rs` draws the picture, `camjob.rs` is the stored job (change it, build it).
  `wit/plugin.wit` is SolidCraft 0.60.2's interface file (craft:plugin@0.2.0) with `control.usage` from 0.66.0.
- `router-cam-src/` is the panel's glue only: storage, panel rows, forms, the file write.
  The panel layout lives once, in `router-cam/plugin.json`; the code reads it from there.

A separate checker written in Python, not in this repository, reads the G-code of the example
designs as well, and is what "the Python checker" means above.

The G-code follows RealTime CNC's own post-processor; nothing of
it is copied. See *Not confirmed against the machine* in the README for what is unconfirmed. By default a job with more than one tool is written
as one file per tool (`plate-1-T1.nc`, `plate-2-T2.nc`, ...), each to be run after
fitting that tool and zeroing Z; **Stock** has the switch for a single file with tool
changes inside, which needs Manual tool change switched on at the controller, and one
for a machine with a tool changer (see "Automatic tool changer (ATC)" above).
Arcs (G2/G3) are written for round parts of a path and can be switched off in **Stock**. Each V-carved middle line is cut once: where the path would run back along a cut already made, the tool lifts and carries on where it is new. No toolpath drawing
inside the app's window (plugins cannot draw in the viewport yet).

## Notes on the plugin system (SolidCraft 0.60.2 to 0.61.0)

- `sketch.inspect` gives a plugin exact lines, arcs and circles plus nested
  profiles (outline and holes), so no DXF step and no flattened input.
- `cavalier_contours` (arc-preserving offsets) compiles to
  wasm32-unknown-unknown and works inside the sandbox.
- `wit-bindgen` 0.41 cannot parse the interface file; 0.64 can.
- A plugin is one kind: all exporters or all commands. An earlier one-shot
  exporter (File > Export) was dropped once the panel did everything it did.
- A folder is approved only in the app's Install dialog. Installing from the
  command line without `approve` leaves the plugin with no folder.
- A panel's tables share its width evenly between columns and do not wrap text,
  so the panel keeps columns few and wraps warnings itself.
- There is no viewport capability yet, so **Show path** draws the toolpath as a
  sketch. A panel's layout has no padding or alignment options either: the host
  insets tables further than text and toolbars.
