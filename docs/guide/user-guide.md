# Making a sign: from a SolidCraft sketch to G-code

This guide walks through one small job from start to finish: a 300 × 100 mm
plaque with the word WORKSHOP V-carved into it, cut out of an 18 mm board on an
Onefinity Gen 2 Elite (Redline controller).

You draw the sign in SolidCraft, describe how to cut it with the **CAM** menu
and panel, check it, and write the G-code files.

The finished example is [workshop-sign.sc](workshop-sign.sc). The steps and the
screenshots are from SolidCraft 0.63 with version 0.37.3 of the plugin, when it was
still called sccam CAM: the panel's heading now reads Router CAM. Since 0.52 the Stock
form folds its less used fields away and the **Operations** tab has more buttons than
the pictures show. It needs SolidCraft 0.66 or newer.
[steps/](steps/) holds the example part-way through: drawn only, and with its
stock and tools set.

> Nothing in this guide has been run on the machine yet. Treat the last
> section 11, "At the machine", as a plan to check against Onefinity's own
> instructions, and make the first run a cut in the air.

## Contents

1. [Before you start](#1-before-you-start)
2. [Draw the sign](#2-draw-the-sign)
3. [Open the CAM panel](#3-open-the-cam-panel)
4. [Describe the stock](#4-describe-the-stock)
5. [Add the tools](#5-add-the-tools)
6. [Add the operations](#6-add-the-operations)
7. [Check the job](#7-check-the-job)
8. [Look at the toolpath](#8-look-at-the-toolpath)
9. [Write the G-code](#9-write-the-g-code)
10. [The other operations](#10-the-other-operations)
11. [At the machine](#11-at-the-machine)
12. [Using a drawing made elsewhere](#12-using-a-drawing-made-elsewhere)
13. [When something goes wrong](#13-when-something-goes-wrong)

## 1. Before you start

The plugin is installed once, through SolidCraft's own installer:

1. Open **Preferences** (the gear at the top right), go to **Plugins** and
   choose **Install plugin…**.
2. Pick `router-cam.zip` from the latest release, or the one `build.sh` makes.
3. The installer asks for a folder for the plugin's files. Choose the folder
   your G-code should go to. The plugin can write there and nowhere else.

Install a newer version the same way; the installer offers the folder you chose
last time. Up to 0.50 the plugin was called sccam CAM, which SolidCraft takes for
another plugin: remove that one, choose the folder again, and see *From sccam CAM
to Router CAM* in [the details](../details.md) for designs that already hold a job.

## 2. Draw the sign

A sign is one sketch: a closed outline for the plaque, with the lettering drawn
inside it.

1. Start a new design and choose **New Sketch** on the Model tab. SolidCraft
   asks for a plane: pick the horizontal one (XY), so the sketch lies flat like
   the board on the machine.
2. Draw a rectangle from the origin to 300, 100. **Put the lower-left corner on
   the origin**: unless you choose otherwise in the Stock form, the sketch's
   origin is where X0 Y0 will be on the machine.
3. Add the text WORKSHOP, 30 mm high, inside the rectangle. Keep it clear of the
   outline; lettering that touches or crosses the outline cannot be cut.
4. Finish the sketch and name it (here, `Sign`).

![The finished sketch: a rectangle with the lettering inside it](img/01-sign-drawn.jpg)

What the plugin understands in a sketch:

- **Outlines**: closed shapes that stand alone, such as the plaque's edge.
- **Inner shapes**: closed shapes drawn inside an outline, such as letters.
- **Round holes**: circles drawn inside an outline.

## 3. Open the CAM panel

Press **CAM** in the Plugins group, at the right-hand end of the Model tab. The
button is on the Model tab only. It opens a menu with everything that starts
something: the stock, a new tool, a new operation, the check and the G-code.

![The CAM menu at the end of the Model tab](img/02-ribbon.jpg)

Choose **Show the CAM panel**. The panel opens at the side, and comes back this
way if you close it. **Do this, or press Refresh in the panel, whenever you open
a design**: the panel is empty until you do. A design with no job yet gets a
starting one: an 18 mm board and one 6 mm end mill, or the tools in your library, with
[your machine](#your-machine-in-the-next-design) as you last set it.

![The panel after Refresh on a new design](img/03-panel-new.jpg)

The row of buttons at the top of the panel repeats the menu's most used
commands: **Refresh**, **Stock**, **Check**, **Show path** and **Write G-code**.
Under it are three tabs:

- **Job**: the stock and, after a check, the results and any warnings.
- **Operations**: what is cut, in order from the top down.
- **Tools**: the cutters the operations use.

## 4. Describe the stock

Press **Stock** in the panel, or choose **CAM › Stock and machine**.

![The Stock setup form](img/04-stock-form.jpg)

For this sign, set the **G-code file name** and leave the rest as it is. The fields most
jobs need are at the top; click **Heights and G-code**, **Cutting both sides** or **Parts
from bodies** to unfold the others.

| Field | What to enter |
|---|---|
| Stock thickness | Measure the board; do not trust the label. A cut through goes this deep, and in [parts made from bodies](#parts-from-bodies) a slot that takes a panel's edge is cut this wide. |
| Fit clearance | Only for parts made from bodies: the gap left on each side of a panel in a slot, a recess or a notch in an edge. 0.1 mm is the default; sketches you draw are always cut as drawn. |
| Stock length (X), Stock width (Y) | Leave both at 0: the stock is taken to be as big as the drawing. With a size, a cut that leaves the stock is refused. |
| Stock position | Where a stock of a given size lies in the sketch: `centred on the drawing`, or `corner at the sketch origin`. The drawing is what the job cuts; until it has a cut, the design's first sketch. It makes no difference with length and width 0. |
| X0 Y0 is at | Where you zero X and Y on the machine. `sketch origin` is the default; the others are a corner or the centre of the stock. |
| Z0 is at | Where you zero Z: `top of the stock` (the default) or `machine bed`. With the bed, a cut through ends at the bed whatever the stock's real thickness. |
| Turn over, Alignment pins tool, Pin holes into the spoilboard | Only for a job that cuts both sides of the board; see [Cutting both sides of a board](#cutting-both-sides-of-a-board). |
| Cut into spoilboard | How far a cut-through goes past the bottom, so the part comes free. 0.3 mm is the default. |
| Safe height | How high the tool travels between cuts. It must clear your clamps. |
| Machine | Choose your Gen 2 Elite: `Woodworker` (838 x 838 mm), `Journeyman` (1244 x 838 mm) or `Foreman` (1244 x 1247 mm), all with 160 mm of Z; or `Custom size` with your machine's travel. A program that moves further than the machine can is then refused. `None` checks nothing. |
| G-code file name | The base name for the files, here `workshop.nc`. |
| One G-code file per tool | On: each tool gets its own file, to run after fitting that tool and zeroing Z. Off: one file with the tool changes in it. |
| Automatic tool changer (ATC) | Leave off for a machine where you change bits by hand. See below. |
| Write arcs (G2/G3) | Leave on. Curves are written as arcs, which makes shorter files. |

Press **Apply**.

### The stock in the model

Press **Apply** in the Stock form and the board appears in the model as a see-through body
named **CAM stock**, so that you can see whether it is big enough and how your part sits on
it. It has the size and position the form gives; with length and width 0 it is as big as the
drawing. Its top is the face the cuts start from: the sketch's level, or for a relief the
model's highest point. A part drawn *up* from its sketch therefore stands on the board, and
one drawn down from it lies in the board.

- A small red cone, the body **CAM zero**, stands on the board with its tip at **X0 Y0**, like
  a bit brought down to it. Changing where X0 Y0 is moves the cone, not the board.
- With **Preview** on in the Stock form, the board and the cone move as you change the form.
- A job that only faces the board has no drawing to be centred on: the board then lies with its
  corner at the sketch's origin.
- It follows the job: change the stock or an operation and it is put right. After a change to
  the *drawing*, press **Show path**. A job with a very big sketch also needs **Show path**.
- They are two steps each in the history, and the plugin never cuts them, also if you rename them.
- Both are closed surfaces, not solids, so **Extrude, Cut, Join and Hole leave them alone**: a part
  you model on or in the board becomes a body of its own. Combine and the Surface tools still
  change the board if you pick it there.
- In a design from before 0.54 the board was a solid. The next change to the job, or **Show path**,
  turns it into a surface; if a part was already joined to it or cut into it, a note says so.
- Extrude **Cut** with nothing but the board in the design answers that CAM stock is a surface body:
  there is no part to cut yet.
- Hide them before you export or print the design. They stay hidden.
- A job that needs several sheets shows the first one.
- To be rid of it, switch off **Show the stock in the model** in the Stock form. If you only
  delete it, the next change draws it again.

### Your machine in the next design

What you **Apply** about the machine is kept for your next new design: **Machine** and its
travel, **X0 Y0 is at**, **Z0 is at**, **Safe height**, **Cut into spoilboard**, **One
G-code file per tool**, **Automatic tool changer**, **Write arcs** and **Show the stock in the model**. The last design you
set is the one that counts, and a design that already has a job keeps its own. The board
itself, its fit clearance and the file name always start afresh, so check the thickness
each time, above all with Z0 on the machine bed.

### With an automatic tool changer

Turn **Automatic tool changer (ATC)** on for a machine that changes its tools
itself and measures each on a tool setter. The job is then always written as one
file, and Z is zeroed once for the whole job. The file lists the tools it needs:
their numbers must be the ones in the controller's tool table. The rest of this
guide follows the hand-change route, with one file per tool.

## 5. Add the tools

The sign needs two cutters: a V-bit for the lettering and an end mill to cut the
plaque out. The end mill is already there as tool 1.

Choose **CAM › Add tool**.

![The Add tool form](img/05-add-tool-form.jpg)

For the V-bit:

1. Leave **Tool number** at 0: the tool takes the next free number, here 2.
2. Set **Type** to `v-bit`. An angle field appears: enter the bit's full angle,
   here 60.
3. Set **Diameter** to the bit's widest diameter, here 12.7 mm.
4. Give it a **Name** you will recognise in the G-code, such as
   `60 degree V-bit`.
5. Press **Apply**.

The spindle speed, feeds and depth per pass start from sensible values for the
tool's type and size (they follow the figures in Onefinity's own example files).
Change them to suit your wood and cutters, or choose a **Material (starting
feeds)** to have them filled in for softwood, hardwood, plywood, MDF or acrylic.
Those are starting points only: try them on scrap. If you give a thin end mill a
feed well above the usual for its size, the check warns you.

**Type** can also be `bowl bit`, for trays and bowls, `roundover bit`, for round
edges, or `ball nose` or
`tapered ball nose`, both for relief carving.
A tapered one has a small ball at its tip and widens towards the shank, so it
carves fine detail without being as weak as a thin straight bit. It asks for:

- **Diameter**: the widest, usually the shank's, such as 6.35 mm for a 1/4 in
  shank.
- **Ball tip radius**: the R in the bit's name. R0.5 is a ball 1 mm across. If
  the maker gives the tip's diameter, enter half of it.
- **Taper of each side**: in degrees, as makers give it, often 2 to 6.

A tapered bit's feeds go by the ball, not the shank: about 400 mm/min for R0.5 and 850 for
R1. The form starts with the numbers for a 6 mm end mill, so change them, or
choose a material to have them filled in.

A `bowl bit` (also sold as a bowl and tray bit) is flat in the middle with
rounded corners, and asks for its **Corner radius**: 6.35 mm on a common 3/4 in
bit with 1/4 in corners. An end mill with rounded corners is entered the same
way. A bit that is round all the way, often called a core box bit, is a
`ball nose`.

A `roundover bit` asks for its **Roundover radius**, the radius it leaves on an
edge. Its diameter is that of the widest part that cuts, at least twice the
radius. It must be a bit that can plunge, sold as a point or plunge roundover:
the usual router-table kind has a guide bearing on its tip, which would run into
the wood.

Open the panel's **Tools** tab to see both.

![Both tools listed on the Tools tab](img/06-tools.jpg)

To change a tool later, double-click its row.

### Keeping your tools for the next design

Your cutters do not change from job to job, so set them up once:

- **Save to library** copies this design's tools into your tool library, which is
  kept with your SolidCraft settings and not in any design. A tool replaces the
  library's tool with the same number; the library's other tools stay.
- A design with no job yet starts with the library's tools in place of the
  single 6 mm end mill.
- **From library** opens a short form; press **Run** with it left empty to add the
  library's tools to a design that already has a job. Tool numbers the design
  already has are left as they are.

The Tools table's **Library** column says where each tool stands: `saved` when
the library holds it exactly as it is here, `differs` when the library's tool of
that number has other settings, and `no` when it is not in the library.

After changing a feed or adding a cutter, press **Save to library** again to update
the library.

To take a tool out of the library, select it in the Tools table and press
**Forget**. The design keeps its own copy; use **Remove** for that. If
the tool is only in the library, press **From library** first to bring it in.
Each of these buttons reports the tool numbers the library then holds.

### Bringing tools in from CarveCo

If you have a CarveCo tool database (a `.tdb` file, your own or a bit maker's),
its tools can go into the library without retyping:

1. Copy the `.tdb` file into your G-code folder.
2. Press **From library** and type the file's name in **CarveCo file**.
3. Press **Run**. The file's tools are listed in a **CarveCo tools** panel
   as a tree, under the groups the file has them in, each with its size and
   type. Nothing has come in yet. Double-click a group to open or close it;
   a list of more than 30 tools starts with its groups closed.
4. Click each tool you want; click it again to undo that. Click a group to
   take every tool in it that can come in, also those in the groups inside
   it. A tool you selected stays selected when you close its group.
5. Press **Add selected**. Those tools go into your library and, with the rest
   of the library's tools, into this design. The list stays open, so you can
   add more; the **Note** column now marks the ones the library has.

A maker's catalogue can hold hundreds of tools. To shorten the list, fill in
**Only CarveCo tools matching** with words from the names or groups of the
ones you own, such as `hardwood 1/4` or a part number, before you press
**Run**. Every word must match.

To take every matching tool at once without choosing, turn **Choose from a
list** off. This suits a small file of your own tools.

The **Note** column says why a tool cannot come in: its type is one the plugin
does not have, or the library already has a tool of that name.

End mills, ball noses (tapered ones too), bowl bits, roundover bits and V-bits come in, in mm and mm/min whether the file has
them in inches or millimetres, each under the lowest tool number that neither the
library nor this design uses yet: change a number with **Edit tool** to match your machine's
tool table. The result lists what was left out and why:
flat-tipped engraving bits and other shaped cutters (the plugin has no such tool types), and tools already in the
library by name. Notes and groups are not kept. Check the feeds against your own
machine before cutting: they are the maker's numbers, not yours.

The library holds tools 1 to 99, so an import that would bring in more than
there is room for is refused whole, with the file's group names to pick from.
A catalogue often has the same cutter once per material under one name. The
list shows each under its group, so select the one for your material; the
library takes one tool of a name. With **Choose from a list** off, the first
one that matches comes in, so name the material among the words.

The plugin needs permission to read the G-code folder for this; approve it when
the plugin is installed or updated, or in Preferences › Plugins.

## 6. Add the operations

Operations are cut in the order listed. Cut the lettering first and the outline
last, so the board is still held firmly while the detail is carved.

### The lettering

Choose **CAM › Add V-carve**. The orange walls in the model are the toolpath: each
hangs from the board's face down to where the bit's tip goes. They follow every change
you make in the form, and nothing is added until you press **Apply**.

![The Add V-carve form with its preview](img/07-vcarve-form.jpg)

| Field | What to enter |
|---|---|
| Shapes | Click the shapes to carve in the model. One click on lettering takes the whole text, a second click drops it; hold **Shift** for a single letter. Leave it empty here. |
| Or carve every | Used when nothing is picked. `Shape inside an outline` carves all the lettering here, and any added later. Use `Shape standing alone` when the letters are in a sketch of their own. |
| V-bit | The design's V-bits, by name. |
| Deepest cut | The most the bit may go down. Narrow strokes are cut shallower; this only limits the widest ones. The line under it says how wide a shape the bit can carve at that depth. |
| Wide places | What to do where a shape is wider than that. `V-bit only` cuts along its edge and leaves the middle standing. `Flat bottom` clears the middle with an end mill first; choose it under **Clear the middle with**. |

**Advanced** holds what a sign seldom needs: the start below the top (for carving into
the floor of a pocket cut earlier), a thinner end mill for the corners the first one
cannot reach, the face to carve, the operation's name, and the sketch.

Picked shapes are remembered when the sketch changes: a letter that is moved, resized or
reworded is found again by its curves, or by its place and size. If one cannot be found,
**Check** says so; double-click the operation and pick again. When you double-click an
operation to change it, **Preview** starts off: tick it to see the path.

Press **Apply**.

### The cut-out

Choose **CAM › Add profile cut**.

![The Add profile cut form](img/08-profile-form.jpg)

| Field | What to enter |
|---|---|
| Shapes | Click the shapes to cut in the model, or leave it empty and choose a kind of shape below. Leave it empty here. |
| Or cut every | `Outline` cuts round the plaque. |
| End mill | The end mill, by name. |
| Cut through the stock | On, to cut the plaque free. Turn it off to give a depth instead. |
| Side | `Auto` cuts outside an outline and inside a hole, so the part comes out the drawn size. |
| Holding tabs | Small bridges left uncut so the plaque does not come loose and catch the cutter. Four is the default for an outline. |

**Advanced** has the width and height of the tabs, and **Inside corners**: leave it at
`As cut`. `Dogbone` and `T-bone` run the tool into sharp inside corners, so a
square-cornered part will fit.

Press **Apply**. Both operations are now listed on the panel's **Operations**
tab.

![Both operations listed on the Operations tab](img/08b-operations.jpg)

To change an operation, double-click its row, or click it and press **Edit**. **Up** and
**Down** reorder the selected one, and **Remove** deletes it. **Duplicate** puts a copy
right after it and opens the copy's form, for the same cut with another depth or tool;
until you change it, the copy cuts the same thing again.

**Profile**, **Pocket**, **Drill**, **V-carve** and **From bodies** at the top of the tab open
the same forms as the CAM menu, which has the other cuts too. A form opened there starts
with **Preview** off: tick it to see the path.

The other kinds of operation are added from the CAM menu in the same way: **Add
pocket** clears an inner shape to a flat floor, and **Add drilling** drills
round holes. [Section 10](#10-the-other-operations) describes each of them.

## 7. Check the job

Press **Check** in the panel. The plugin works out every tool movement, writes the G-code in
memory and inspects it.

![The panel after a passed check](img/09-checked.jpg)

The **Job** tab now shows:

- **Safety check**: `passed`, or what is wrong. The check refuses a program that
  would move fast into the wood, cut deeper than the stock allows, or leave the
  drawn area.
- **Cutting**: the length of the cuts, an estimate of the time, and the number
  of operations.
- **Simulated**: how much wood the job removes and the deepest it cuts, from
  replaying the G-code against the stock.
- **G-code**: the files that will be written, in the order to run them.
- **Zero**: where X0 Y0 and Z0 are, here `sketch origin, top of stock`.
- **Machine**: the machine whose travel was checked, or `none (travel not
  checked)`.

The Warnings table under it lists anything worth a second look that does not stop the
job, such as a shape too wide for the V-bit, or a tool that is fitted twice
because of the order of the operations.

Nothing has been written to disk yet.

**After a change.** When you change the stock, a tool or an operation, the job is checked
again by itself and the **Job** tab shows the new result. A job with a relief, with a
sketch of more than 700 curves or of splines with thousands of points, with very many parts
from bodies, or that takes more than a few seconds, is not: the tab then says "not checked as it is now: press
Check". It says so too when you have just opened a design. The plugin is not told when
you change the *drawing* or a body, so press **Check** after that. **Write G-code** always
checks the job as it is before it writes anything.

## 8. Look at the toolpath

Press **Show path**. The plugin draws the tool's way through the whole job in
SolidCraft's own view, as a 3D sketch named `Toolpath`. Cuts are orange; the
fast moves between them, up at the safe height, are thinner and blue. Orbit the
view to see the depths.

![The toolpath drawn in the model: cuts orange, rapid moves blue](img/11-toolpath.jpg)

[workshop-sign-toolpath.sc](workshop-sign-toolpath.sc) is the example with its
path drawn.

Look for three things: the path starts from the origin you expect, the cuts stay
on the board, and nothing is cut that you meant to keep.

A long job, such as a relief, is drawn with fewer points than the machine follows:
SolidCraft draws at most 20,000 lines in a sketch. The G-code itself is not
simplified.

Press **Show path** again after changing the job: the sketch is drawn afresh.
Hide it with its eye in the Browser, or delete it; it is only a drawing and the
G-code does not depend on it.

## 9. Write the G-code

Press **Write G-code**. The files go to the folder you chose when you installed
the plugin, together with two pictures of the job.

For this sign there are two files:

| File | Tool | What it cuts |
|---|---|---|
| `workshop-1-T2.nc` | Tool 2, the 60° V-bit | The lettering |
| `workshop-2-T1.nc` | Tool 1, the 6 mm end mill | The cut-out |

The number after the name is the order to run them; `T2` and `T1` say which tool
to fit. Each file is a complete program that starts by lifting the spindle and
ends by stopping it and lifting again.

### The picture

`workshop.svg` is written beside the G-code as a record of the job; open it in a
browser or in Preview. It shows what the path in the model does not: how wide
each cut is.

![The job picture: what will be cut, and where](img/10-picture.png)

- Each operation has its own colour, listed underneath.
- A cut is drawn as wide as the tool, and darker where it is deeper.
- The lighter gaps in the cut-out are the holding tabs.
- Dashed grey lines are fast moves above the board.
- Dots mark where each cut starts.
- The red mark is **X0 Y0**: the point on the board you set as zero on the
  machine.

`workshop-cut.png` is the second picture: the board as it should look when the
job is done, with the carved lettering shaded and the cut-out and its tabs
shown.

Save the design. The job (stock, tools and operations) is stored in it, so the
panel shows it again next time after **Refresh**.

## 10. The other operations

The sign needed only a V-carve and a profile cut. The CAM menu adds seven other
kinds of operation, and [Parts from bodies](#parts-from-bodies) makes the
operations for a project of flat panels modelled in 3D. Each opens a form like the two above: tools are
chosen by name, with the first suitable one filled in, the orange walls show the
toolpath as you change things, and **Apply** adds a row to the **Operations** tab.

Where a form has **Shapes**, click shapes in the model, or leave it empty and choose
a kind of shape in the field under it. **Advanced** always has **Cut from** (the face
to cut), and mostly **Name** and **Sketch**. **Check** then says what each operation
will do.

| Operation | What it cuts | Tool |
|---|---|---|
| [Pocket](#pocket) | The inside of a shape, down to a flat floor | End mill, or a bowl bit for a rounded edge to the floor |
| [Drilling](#drilling) | Round holes of the tool's own diameter | End mill |
| [Facing](#facing) | A layer off the whole top of the stock | End mill or surfacing bit |
| [Chamfer](#chamfer) | A sloped or rounded edge round a shape | V-bit, or a roundover bit for a round edge |
| [Engraving](#engraving) | A thin line or a groove along what is drawn | V-bit, end mill, ball nose or bowl bit |
| [V-carve inlay](#v-carve-inlay) | A pocket and the plug that fills it | V-bit and an end mill |
| [Relief](#relief) | The 3D surface of a body | Ball nose, tapered or not |

None of these has been cut on a machine yet either.

### Pocket

Choose **CAM › Add pocket** to clear the inside of a shape to a flat floor: a
recess for a hinge, a tray, a letter sunk square-sided into the board.

![The Add pocket form](img/op-pocket.jpg)

| Field | What to enter |
|---|---|
| Shapes | The shapes to clear, clicked in the model. |
| Or clear every | `Shape inside an outline`, or `Round hole` for holes wider than the tool. |
| Tool | An end mill, or a bowl bit for a tray. It must fit inside the shape. |
| Cut through the stock | Off for a recess. On cuts the whole shape away. |
| Depth | How deep the floor is, when not cutting through. |
| Finish its corners with | A thinner end mill that goes round afterwards and cuts only the corners and narrow places the first tool could not reach. After a bowl bit, choose a thinner bowl bit with the same corner radius. |
| Inside corners (Advanced) | Leave at `As cut`. `Dogbone` and `T-bone` run the tool into sharp corners so a square-cornered part will go in. |

With `Round hole`, a field **Only holes of diameter** appears: 0 cuts every
circle in the sketch, and a size cuts only the circles of that diameter.

**Trays and bowls.** Give the pocket a `bowl bit` and it cuts the whole tray: a
flat floor that curves up into the wall. The opening is the size you drew, also
when the tray is shallower than the bit's corner radius. The passes are set
closer together than your stepover where the bit's flat middle needs it, so the
floor comes out flat. Then cut the tray out with a profile and an end mill.

- A bowl bit needs a depth: it cannot cut clean through.
- Inside corners come out as round as the bit, and wider than with an end mill.
  Draw the tray with rounded corners at least that big to get exactly what you
  drew.
- Bowl bits cut only as high as their cutting edges, often 12 to 16 mm. The
  plugin does not know that length, so keep the depth within it.

### Drilling

Choose **CAM › Add drilling** for round holes the same size as the tool: screw
holes, dowel holes, shelf pins. Draw each hole as a circle inside the outline.
The tool plunges straight down at each circle's centre, so **the hole comes out
the tool's diameter, whatever size the circle is drawn**.

![The Add drilling form](img/op-drill.jpg)

| Field | What to enter |
|---|---|
| Holes | The circles to drill, clicked in the model. |
| Or every hole of diameter | Used when none is picked. 0 drills every circle in the sketch. Enter a size to drill only the circles of that diameter, and add another drilling for the next size. |
| End mill | An end mill of the hole's diameter. |
| Cut through the stock | On for a hole right through. Turn it off to give a depth. |

If a circle is drawn another size than the tool, Check warns "a hole drawn
8.00 mm will be drilled 6 mm". For a hole wider than the tool, use a
[pocket](#pocket) of the `Round hole`: it is cut to the drawn
size.

### Facing

Choose **CAM › Add facing** to take a thin layer off the whole top of the stock,
to flatten a board or to clean up a spoilboard. It needs no sketch.

![The Add facing form](img/op-facing.jpg)

| Field | What to enter |
|---|---|
| End mill | An end mill, or better a wide surfacing bit. |
| Take off | How much comes off the top. More than the tool's depth per pass is taken in several passes. |
| Lines run | `Along X` or `Along Y`. |
| Finish with a lap round the edge | Leave on when the faced area is part of a bigger board, such as a spoilboard: it leaves a clean edge. |
| Stepover (Advanced) | How far the tool moves sideways between lines, as a fraction of its diameter. |

Three things to know:

- **Put the facing first.** Operations after it are cut from the new surface,
  so their depths are measured from there.
- **Leave room at the edges.** The tool's centre runs to the edge of the stock,
  so the cut reaches half the tool's width past it on every side. Keep clamps
  clear.
- **Zero Z again after it** when the next operation uses another tool. With one
  file per tool, the files after the facing say "zero Z on the faced surface",
  and Check warns you of it.

To flatten a spoilboard, use a design with no sketch: in the Stock form enter
the area's length and width, choose your machine so the area is checked against
its travel, and add one facing.

### Chamfer

Choose **CAM › Add chamfer** to break a sharp edge: with a small slope, cut with
a V-bit, or round, cut with a roundover bit.

![The Add chamfer form](img/op-chamfer.jpg)

| Field | What to enter |
|---|---|
| Shapes | The shapes whose edge is cut, clicked in the model. |
| Or the edge of every | `Outline` for the outside of the part, `Round hole` or `Shape inside an outline` for edges inside it. |
| Tool | A V-bit, or a roundover bit. |
| Chamfer width | How far in from the edge the slope reaches, seen from above. The depth follows from the bit's angle: a 90° bit cuts as deep as wide. |
| Side | `Auto` puts the tip outside an outline and inside a hole. |
| Tip outside the edge (Advanced) | Leave at 0.5 mm. The very tip of a V-bit cuts poorly, so it runs this far off the edge. |

Put the chamfer **before** the profile that cuts the part out, while the part is
still held by the board. A chamfer wider than the bit can reach is refused, with
the bit width it would need.

**Round edges.** With a roundover bit the edge is rounded by the bit's own
radius, and **Chamfer width** and **Tip outside the edge** are not used. The bit
goes as deep as its radius, with the rim of its tip on the drawn line.

- For the rim of a tray, put it after the pocket, click the tray, and use a radius smaller than the tray's depth, or the bit's tip
  scrapes the floor. Draw the tray with rounded corners, at least as round as the
  bit that cuts it: in sharp ones the roundover bit reaches further in and leaves a
  small ledge. Check warns about that.
- The top of the stock must be where the job says it is: a board that is 0.3 mm
  thicker comes out with a small step at the top of the curve. Use
  [Facing](#facing) first if the board is uneven.

### Engraving

Choose **CAM › Add engraving** to cut a thin line exactly along what is drawn:
a border line, a centre line, a scoring mark. The tool's centre follows the
line; nothing is offset.

![The Add engraving form](img/op-engrave.jpg)

| Field | What to enter |
|---|---|
| Lines and shapes | Click single lines and arcs in the model, or closed shapes to run along their edge. |
| Or along every | `Line that closes no shape` follows every line and arc in the sketch that belongs to no closed shape. The others run along the edge of those shapes. |
| Tool | A V-bit for a fine line, an end mill for a groove of its own width, or a ball nose or bowl bit for a rounded groove, such as the juice groove of a cutting board. |
| Depth | How deep the line is. With a V-bit, deeper is also wider: the form says how wide the line comes out. |

Lettering made with the sketch's text tool cannot be engraved along its middle:
SolidCraft gives the plugin its outlines only. Use a V-carve for text.

### V-carve inlay

An inlay is two pieces with matching sloped walls: a **pocket** carved into the
board, and a **plug** in a contrasting wood that is glued into it face down and
then sawn or planed flush. Choose **CAM › Add V-carve inlay** once for each
piece. Both take the same shapes, the same V-bit and the same three depths.

![The Add V-carve inlay form](img/op-inlay.jpg)

| Field | What to enter |
|---|---|
| Part | `Pocket, in the board`, or `Plug that fills it`. |
| Shapes | The shapes to inlay, clicked in the model. |
| Or inlay every | `Shape inside an outline`, `Round hole`, or `Shape standing alone`. |
| V-bit | The V-bit, by name. |
| Clear the floor with | An end mill that clears the flat floor. `None` works only when every shape is thin enough for the V-bit alone; a 1/8 in (3.175 mm) one suits most lettering. |
| Pocket depth | How deep the pocket's flat floor is. |
| Plug goes in by | How far the plug enters the pocket. It must be less than the pocket depth; the form says how much gap that leaves under the plug for glue. |
| Plug stands clear by | The gap left between the two boards, where the plug is sawn off. |
| Finish its corners with (Advanced) | A thinner end mill for the corners of the floor. |

The plug form also has **Plug border**: how far the plug's board is cleared
round the shapes.

The plug is a job of its own, because it is cut from another board:

1. Add the pocket inlay to the design, check it and write its G-code.
2. Save a copy of the design with **Save As**.
3. In the copy, remove the operations and add one inlay with **Part** set to
   `Plug that fills it` and the same depths. Set the Stock form to the plug's board.
4. Check it and write its G-code. The plug's path is mirrored left to right,
   because the plug goes in face down.

An inlay with a flat clearing tool counts as two operations in the Job tab and
is written as two files: the end mill clears the floor, then the V-bit cuts the
sloped walls.

A job that mixes a plug with other operations is refused. The check also
refuses an inlay whose plug could not seat, and names the clearing tool size
that would work. The fit depends on the bit's real angle: a bit one degree off
leaves a visible gap.

### Relief

Choose **CAM › Add relief** to carve the upper surface of a 3D body: a dished
tray, a contoured sign, a model imported as a mesh. It needs a body in the
design, not a sketch, and a tool of type `ball nose` or
`tapered ball nose`.

![The Add relief form](img/op-relief.jpg)

| Field | What to enter |
|---|---|
| Body | Click the body to carve. Left empty, the design's first body is carved. Its highest point is the top of the stock. |
| Keep to | `Nothing` carves the whole model. Choose a sketch and the carving keeps to its closed shapes. |
| At the boundary the tool stays | `inside the line`: nothing is cut beyond it. `on the line`: the carving is complete up to the line, and the tool cuts half its width beyond. |
| Carve with | A ball nose, tapered or not; a plain one is filled in before a tapered one. An end mill works but leaves steps on slopes. |
| Rough out with | An end mill that takes most of the wood off first, in levels. `The same tool` lets the carving tool rough for itself. |
| Stepover | The spacing of the finishing lines, as a fraction of the tool's diameter (of a tapered ball nose, its ball's). Smaller leaves lower ridges and takes longer; Check shows the ridge height. |
| Lines run | `Along X` or `Along Y`. |
| Deepest cut | 0 carves down to the model's widest point. A depth carves to that depth: anything of the model lower is left as a flat floor, and round the model the carving goes on down to it, below the widest point if need be. |
| Left on by roughing (Advanced) | How much the roughing leaves for the finishing pass to take off. |
| Cut from (Advanced) | `top`, or `bottom` to carve the model's underside after turning the board over; see [Cutting both sides of a board](#cutting-both-sides-of-a-board). |
| Read big meshes in full (Advanced) | For a downloaded model of more than 16,384 triangles, in a SolidCraft that can hand it over; see below. Off otherwise. |

A relief takes too long to work out for a live preview. After **Apply**, **Show path**
draws the path on the body itself, starting from its highest
point. The tool stays over the model: at the model's edge a ball nose reaches
only as far down a slope as its own roundness lets it, so the lowest part of a
rounded shoulder is left for a profile cut.

On a board bigger than the model, the carving takes in a margin round it: the
wider tool's width and 1 mm more on each side, carved to the floor, so the
model stands on a flat floor with room for the tools beside it. Where the
board's edge is nearer than that, the carving goes to the edge. A boundary
sketch replaces the margin.

The stock must be at least as thick as the model is tall, or the job is
refused. Only what a tool coming straight down can reach is carved: undercuts
and the sides of upright walls are left as the tool's shape leaves them.

**Using a tapered ball nose.** It reaches into narrow valleys and corners where a
thicker ball cannot go, and takes much longer: the lines are closer together and
the feed is slower. Rough with an end mill first, always. Check warns when the
roughing leaves wood for the thin tip to cut deep in one pass; rough with a
thinner tool then.

**Large carvings.** Models up to about 600 x 600 mm (24 x 24 in) are worked out. The larger the
model, the coarser the grid its surface is followed on. The finish keeps to within about
0.02 mm of the surface on slopes up to 70 degrees whatever the grid; a coarser grid leaves
more wood where a steep side meets the floor, and on sharp points and ridges. Check says
how fine the grid is, about:

| Model | Grid |
|---|---|
| 200 x 150 mm | 0.2 mm |
| 300 x 300 mm | 0.3 mm |
| 400 x 400 mm | 0.4 mm |
| 600 x 600 mm | 0.6 mm |

A bit with a ball finer than the grid gains little, so there is no point in an R0.25
tip on a 300 mm carving; one whose radius is less than the grid is refused. The
first Check after installing a new version of the plugin is slower than the ones
after it.

**A downloaded model (STL, OBJ or 3MF).** Bring it in with SolidCraft's
**Insert mesh**, lying flat with the side to carve facing up, and scale it to
the size you want. The version of SolidCraft decides how detailed it may be:

- SolidCraft hands a plugin at most 16,384 triangles at a time, and most
  carving models have many more. Check then says how many the model has. Use
  **Reduce Mesh** with a triangle count of 16000, and name the lighter copy as
  the relief's body.
- A change to SolidCraft that hands big meshes over in several goes is under
  review (pull request 30616). Once your version has it, switch on **Read big
  meshes in full** in the relief instead: models of up to 1.5 million triangles
  are then read whole. In a version without it, Check stops with "unknown field
  `first`": switch it off again.

**Big carvings come in parts.** SolidCraft lets a plugin write files of at most
1 MiB, and a fine carving needs more. The G-code is then written as
`name-part1.nc`, `name-part2.nc` and so on. Run them in order with the same bit,
without moving the board or zeroing again: each begins exactly where the one
before it stopped.

### Parts from bodies

A plywood project is modelled as flat panels that lock together: a base with a
slot, an upright with a tab that goes into it. **Parts from bodies** cuts such
panels without a sketch for each. It reads each body's exact faces and edges,
lays the panel flat and makes its operations.

1. Enter the sheet's measured thickness and the fit clearance in **Stock**.
2. Choose **CAM › Parts from bodies**, or press **From bodies** on the
   **Operations** tab.
3. Pick the panels in the model. With none picked, every body shown is taken.
4. Press **Apply**.

| Field | What to enter |
|---|---|
| Panels | The bodies to cut. Each must be a flat panel (see below). |
| End mill | The first one in the job is filled in. |
| Holding tabs on each cut-out, Tab width, Tab height | As for a [profile cut](#the-cut-out). |
| Inside corners | `Dogbone` is the default, so that a square tab goes into its slot. It is used only where a panel has sharp inside corners. |

Each panel gets these rows on the **Operations** tab, named after its body:

| Row | What it cuts |
|---|---|
| `Base: recess 6 mm deep` | A pocket for each depth of recess (a housing, a rebate, a blind hole). Recesses in the panel's other face end in "from below" and are cut from the bottom. |
| `Base: slots` | Slots and other openings, cut through as pockets so that no loose piece comes free. |
| `Base: 10 mm holes` | Round holes through the panel, a row for each diameter. A hole the tool's own size is drilled; a smaller one is left out and the panel says so. |
| `Base: cut out` | The outline, cut through with holding tabs. |

You can change, reorder or remove these rows like any others. Their **Sketch**
is the body: `body:Base`, or `body:Base@6` for its recesses 6 mm deep
(`body:Base@6 from below` for those in its other face).

Each panel lies with its longest straight edge along X. With no stock size
given, the panels are placed side by side in one row along X, in the order
they were added, the first with its lower left corner at X0 Y0.

Give the stock its **Length** and **Width** and the panels are laid out on
that sheet instead: in rows along X, starting a little in from the lower left
corner, with room for the tool between them. The largest panel is placed
first. A panel goes into the first row that still has room for it, otherwise
it starts a new row above. Set **Stock
position** to *corner at the sketch origin* so that the sheet's corner is the
layout's corner. A panel that the sheet has no room for as it lies is tried a
quarter turn round before it goes to another sheet; **Check** lists the
panels that were turned, so that you can mind the grain. Panels are not
fitted into each other's gaps.

**More than one sheet.** When the panels need more than the stock's size, the
rest go on a second sheet of the same size, then a third, and so on. This is
how a job larger than the machine's bed is cut: give the stock the size of the
piece you clamp down, no larger than the bed.

- **Check** lists the sheets, which bodies are cut from each, and each
  sheet's own cutting time and warnings.
- **Write G-code** writes a file for each sheet: `chair-sheet1.nc`,
  `chair-sheet2.nc`, each with its own pictures. Every sheet is cut at the
  same place on the machine, so zero each new sheet the way you zeroed the
  first.
- **Show path** draws the sheets side by side along X so that you can see
  them all; that is only the drawing.
- Operations on sketches you drew, and relief carvings, stay with the first
  sheet.

A panel that is too large for the stock even by itself stops the job, and
**Check** names it.

The job reads the bodies again at every **Check**, **Show path** and
**Write G-code**, so a change to the model is followed. After a change that
adds or removes a slot or a recess, run **Parts from bodies** again for that
body: its rows are made afresh.

**What is a flat panel.** Two flat faces a sheet's thickness apart, and every
other face square to them. The panel is cut with the face most of its
recesses are in facing up (with as many in each face, the face that is up in
the model). Recesses in the other face are cut from the bottom, with the sheet
turned over, and the panel is then cut out from the bottom too, last; see
*Cutting both sides of a board* below. For that, give the sheet's length and
width in **Stock**, and X0 Y0 on a corner of it or alignment pins. Only one
face may have recesses that run out at the panel's edge (rebates): that face
is cut from the top. Corners rounded in the plane of the sheet are fine, drawn
as arcs or made with **Fillet**. A body with a chamfered or rounded-over edge, a sloping
side or a sculpted face is left out, and the panel says which face is the
reason. Edges must be straight lines or arcs of circles.

**How the fit works.** A slot or recess is cut wider than modelled by the fit
clearance on every side. A rectangular one that is as wide as the body is
thick takes another panel's edge, so it is cut as wide as the stock's measured
thickness plus the clearance, not the modelled thickness.

A notch in the outline is fitted the same way. A notch is a square-cornered
bay in an edge, with two walls and a floor: the gap of a cross-lap, or the
gaps between the fingers of a finger joint. Its walls and its floor are cut the
clearance further into the panel, and a notch as wide as the body is thick is
cut as wide as the stock's measured thickness plus the clearance.

A tab keeps its modelled size: the slot it goes into already has the
clearance. In a finger joint both panels have notches, so each joint face gets
the clearance twice; halve **Fit clearance** for a job of finger joints if
that is too loose. Round holes and the rest of the outline are cut as
modelled.

Where a recess runs out at the panel's edge, the tool stops at the edge and can
leave a little wood in the corners there. The panel warns of it; look at
those corners in **Show path**.

### Cutting both sides of a board

A shelf with a recess under it as well as on top, a sign lettered on both
faces, or a 3D carving that is round all over (a bead, a coffee bean, a
two-faced medallion) is cut from the top, then the board is turned over and
cut again from what was its underside. **Parts from bodies** sets this up by
itself for a panel with recesses in both faces.

Every operation except an inlay has a **Cut from** field: `top`, the default,
or `bottom`. Draw everything as the design is seen from above, as usual: the
plugin mirrors the bottom's drawing and models to match the board turned over.
A relief cut from the bottom carves the model's underside, with the model lying
in the board as it does for the top: its top at the board's top.

Then set how the board goes over, in **Stock**:

| Field | What to enter |
|---|---|
| Turn over | `left to right`: the left edge goes to the right, turning about a line along Y through the stock's middle. `front to back`: the front edge goes to the back. |
| Alignment pins tool | 0 for none. Or the number of an end mill as wide as your dowels (a 1/4 in bit for 1/4 in dowels): see below. |
| Pin holes into the spoilboard | How far the alignment holes go below the board. 10 mm is the default. |

The stock's **length and width** must be given: the two sides are lined up by
the board's edges, or by pins between them. A job that cuts both sides without
them is refused.

There are two ways to find the same place again on the board turned over:

- **By its edges.** Set **X0 Y0 is at** to a corner or the centre of the stock.
  After turning the board over, zero X and Y again on that corner of the board
  as it now lies. The board must be cut square and exactly to the size given.
- **With alignment pins.** Before anything else on the top, the plugin drills two
  holes with the pins tool, through the board and into the spoilboard, on the
  line the board turns over about, one each side of the drawing. Leave room for
  them: the stock must reach at least the pin's width plus 6 mm beyond the
  drawing at both ends of that line. After the top is cut, fit dowels in the
  holes and turn the board over onto them. X0 Y0 stays where it was. This works
  whatever the board's edges are like.

**What is written.** Each side has its own files: `name-top-…` and
`name-bottom-…`, each starting with what to do. Check and Write show the two
sides one after the other. **Show path** draws the bottom's cuts on the
underside of the design, where they are.

**At the machine.**

1. Clamp the board, set X0 Y0 and Z0 as usual, and run the `-top` files. With
   pins, the first file drills their holes: keep the clamps where they are until
   it has.
2. Turn the board over as **Turn over** says, onto the dowels if you use pins.
3. With pins, leave X0 Y0 alone. Without, zero X and Y again on the same corner of
   the board as it now lies.
4. Zero Z on the new top and run the `-bottom` files.

**Carving a model from both sides.** Add two reliefs of the same body, one cut
from the top and one from the bottom. With no **Deepest cut**, each carves down
to the model's widest point as seen from its side. Set them so that a thin web
is left between the two floors, holding the model in the board: for a ball
40 mm across in a 45 mm board, 22 mm from each side leaves 1 mm (45 − 22 − 22).
A model with straight sides, such as a puck, needs them set: its widest point
seen from the top is the top of its side, and from the bottom the bottom of it. Check works the web out:
it warns when the two sides would meet, so that the model comes loose while the
bottom is cut, and when the web is more than 3 mm thick. Either way it says what
to set. Saw or sand the web and the band round the model's widest point away
afterwards. The model must be no taller than the board.

The bottom's cuts are checked against a fresh board: the simulation does not
know what the top took off.

## 11. At the machine

This section has not been tested on a machine. Follow Onefinity's own
instructions for the controller; these are the points that come from how the
files are written.

These steps are for changing bits by hand, with one file per tool. With the
automatic tool changer turned on in the Stock form there is one file, the
machine changes the tools, and Z is zeroed once; that route is not written up
here yet.

1. **Fix the board** flat and firm, with clamps clear of the cuts shown in the
   picture.
2. **Set X0 Y0** at the point the picture marks in red: here, the plaque's
   lower-left corner. The cut-out runs a tool's width outside the outline, so
   leave room on every side.
3. **Fit the first file's tool** and **set Z0 on the top of the board.** Every
   depth in the file is measured down from there.
4. **Run the first file.** For a first attempt, take the bit out, raise Z0 well
   above the board and watch the machine trace the job in the air. Set the
   controller's Tool Change Mode to Disabled for that: otherwise `M6` may send
   the spindle down to the tool setter to measure a bit that isn't there. The
   [test files](../../testers/README.md) go through this step by step.
5. **Change the tool, set Z0 on the top of the board again**, and run the next
   file. Leave X0 Y0 alone.
6. When the last file ends, cut the holding tabs and sand them off.

Each file names its tool with `T` and `M6` on separate lines, as the Redline
controller expects. Whether the controller stops there depends on its tool
change setting; with one file per tool you change the bit by hand between files
either way.

## 12. Using a drawing made elsewhere

A sign drawn in another program can be brought in as SVG or DXF with SolidCraft's
insert commands, and cut the same way. Two things to know:

- **Put each kind of shape in its own sketch** when the drawing is more than an
  outline with letters in it: for example `Outline` for the edge and `Artwork`
  for everything carved. Each operation names the sketch it cuts.
- **Keep a sketch under about a thousand curves.** SolidCraft hands a plugin a
  limited amount of a sketch at a time. If a sketch is too big, the check says
  so; move some of its shapes to another sketch and add an operation for that
  one.

## 13. When something goes wrong

| What you see | What to do |
|---|---|
| The panel's tables are empty | Press **Refresh**. |
| The CAM panel has gone | Choose **CAM › Show the CAM panel** on the Model tab. |
| "not checked as it is now: press Check" | Not a fault: the job changed and takes too long to check by itself, or the design was just opened. Press **Check**. |
| "This design has no V-bit yet" | Add a tool of type `v-bit`, then add the V-carve. |
| "picked shapes can no longer be found" | The sketch changed too much to tell which shapes you picked. Double-click the operation and pick them again. |
| "the shape is not closed at curve …" | Two shapes in the sketch touch or cross, or an outline has a gap. Lettering must sit wholly inside the outline. |
| "a shape is wider than the bit can carve" | A warning, not an error: that shape is cut along its edge only. Use a wider bit, allow a deeper cut, or set **Wide places** to `Flat bottom`. |
| "sketch … has too many curves to read at once" | Split the sketch, as in section 12. |
| "a hole drawn … will be drilled …" | A warning: drilling makes a hole the tool's size. For the drawn size, remove the drilling and add a pocket of the `Round hole`. |
| "… would be bigger than the app lets a plugin write …" | Not a fault: the G-code is in several parts. Run them in order without moving or zeroing anything in between. |
| "… is a mesh of … triangles", or "model.mesh … unknown field `first`" | The model is too detailed for this version of SolidCraft to hand over. Make a lighter copy with **Reduce Mesh**, as in *Relief*. |
| "tool N is loaded more than once" | A warning: reorder the operations so each tool's cuts are together, and you change bits less often. |
| A file was not written | Files can only go to the folder chosen at install. Install the plugin again to choose another. |
