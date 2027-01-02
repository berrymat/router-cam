#!/bin/sh
# Rebuild the test designs that hold a stored CAM job, by running the plugin's own entries:
#   router-cam/tests/plate-job.sc  two end mills and an unused V-bit; drill, pocket, tabbed bore, cut out
#   router-cam/tests/whole-job.sc  the plate job set to write one file with its tool changes inside
#   router-cam/tests/atc-job.sc    the plate job for a machine with a tool changer: one file, though "one file per tool" is still on
#   router-cam/tests/sign-job.sc   "Bo" lettering V-carved with a 60 degree bit, then cut out
#   router-cam/tests/panel-job.sc  the plate's rectangle V-carved 3 mm deep, its flat middle cleared by the end mill
#   router-cam/tests/setup-job.sc  the plate job on a 220 x 140 board: X0 Y0 on its lower left corner, Z0 on the bed, a Woodworker
#   router-cam/tests/facing-job.sc  the sign on a 140 x 60 board: 1 mm faced off, lettering V-carved, cut out (three files)
#   router-cam/tests/spoilboard-job.sc  no drawing: a 600 x 400 area faced 0.5 mm with a 25.4 mm surfacing bit, Z0 on the bed
#   router-cam/tests/facing-unsized-job.sc  facing alone with no stock size given: cannot be built
#   router-cam/tests/lines-job.sc  a 120 x 40 tag: lines and an arc engraved with a V-bit, the edge chamfered 1 mm, cut out
#   router-cam/tests/joint-job.sc  a 100 x 60 board with a notch and a 40 x 12 slot: the slot pocketed with dogbone corners, the board cut out with T-bones in the notch
#   router-cam/tests/rest-job.sc  the joint board: the slot pocketed with the 6 mm tool, its corners finished by a 1/8 in rest tool, then cut out
#   router-cam/tests/vrest-job.sc  the plate's panel V-carved: flat clearing with the 6 mm tool, its corners finished by a 1/8 in rest tool
#   router-cam/tests/inlay-rest-job.sc  the inlay pocket with the 6 mm tool clearing its floor and the 1/8 in tool as rest tool
#   router-cam/tests/relief.sc, relief-job.sc  an 80 x 52 x 12 block with a dome and a cone on it, no sketch; the job roughs it with the 6 mm end mill and carves it with a 6 mm ball nose
#   router-cam/tests/relief-edge-job.sc  the same block with a sketch "Edge" (two circles and a rectangle); the relief keeps to it
#   router-cam/tests/relief-tapered-job.sc  the same block carved with an R1 tapered ball nose after the 6 mm end mill
#   router-cam/tests/tray-job.sc  a 160 x 100 tray: a rectangle and a round recess pocketed 10 mm deep with a 1/2 in bowl bit, then cut out
#   router-cam/tests/rounded-job.sc  the tray with its two recesses' rims and its outside edge rounded over, R3.175
#   router-cam/tests/no-body-job.sc  a relief in the plate design, which has no body: cannot be built
#   router-cam/tests/bead.sc, bead-job.sc  a ball 40 mm across, carved from both sides of a 45 mm board 140 x 100 (22 mm from each side), turned over left to right onto alignment pins; a 1 mm web holds it
#   router-cam/tests/door.sc, door-job.sc  two bodies: Door (200 x 120 x 18: in its top a 30 x 60 recess 6 deep and a round one
#                                 16 across, 3 deep; a 10 mm hole through; underneath a 60 x 20 groove 5 deep with a 6 mm hole
#                                 through its floor, and a round recess 20 across, 4 deep) and Frame (a rebate along an edge of
#                                 each face: not a panel that can be cut); the job is Parts from bodies on a 240 x 160 sheet, X0 Y0
#                                 on its lower left corner: the Door's underside recesses and its cut out from the bottom
#   router-cam/tests/inlay-pocket-job.sc, inlay-plug-job.sc  a triangle and a square with a round hole as a V-carve inlay: the pocket, and its plug on a board of its own
#   router-cam/tests/no-plug-mix-job.sc  the plug with a cut-out profile in the same job: cannot be built
#   router-cam/tests/no-lines-job.sc  an engraving along open lines in a sketch that has none: cannot be built
#   router-cam/tests/panels.sc, panels-job.sc  four bodies, no sketch: Base (200 x 120 x 18 lying flat: a slot and a round hole through it, a recess 6 mm deep),
#                                 Upright (80 x 100 x 18 standing in the slot, with its tab), Shelf (150 x 80 x 18, rounded corners, a rebate underneath)
#                                 and Block (a cube with a rounded-over edge: not a panel); the job is Parts from bodies for all of them
#   router-cam/tests/panels-sheets-job.sc  the same job on a 300 x 200 stock: the Base on one sheet, the Upright and the Shelf on a second
#   router-cam/tests/small-machine-job.sc  the plate job for a machine with 150 mm of X travel: refused
#   router-cam/tests/small-stock-job.sc    the plate job on a 150 x 100 board: refused
# Run after ./build.sh when the stored job's shape changes. Uses a throwaway plugins folder.
set -e
cd "$(dirname "$0")"
T=$(mktemp -d)
P="$T/plugins/router-cam"
mkdir -p "$P"
cp router-cam/plugin.json router-cam/router-cam.wasm "$P/"
A=$(solidcraft-cli --plugins-dir "$T/plugins" exec plugin.inspect "{\"path\": \"$P\"}" | python3 -c "import json,sys; print(json.load(sys.stdin)['approval'])")
python3 - "$P" "$A" "$T" <<'PY'
import json, sys
path, approval, out = sys.argv[1:]
def run(entry, params):
    return {"command": "plugin.run", "params": {"path": path, "approval": approval, "entry": entry, "params": params}}
vbit = ("tool", {"number": 3, "kind": "v-bit", "angle": 60, "diameter": 12.7, "feed": 1000, "plunge": 400, "stepdown": 2})
plate = [
    ("tool", {"number": 2, "name": "1/8 in end mill", "diameter": 3.175, "feed": 1200, "plunge": 400, "stepdown": 1.5}),
    vbit,
    ("drill", {"name": "corner holes", "diameter": 6}),
    ("pocket", {"name": "pocket", "depth": 6}),
    ("profile", {"name": "bore", "shapes": "round holes", "diameter": 30, "tool": 2, "tabs": 3, "tab_width": 4}),
    ("profile", {"name": "cut out"}),
    ("setup", {"file": "plate.nc"}),
]
sign_sketch = [
    {"command": "sketch.create", "params": {"plane": "XY", "name": "Sign"}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [0, 0], "p1": [120, 40]}},
    {"command": "sketch.text", "params": {"text": "Bo", "at": [10, 8], "height": 24}},
    {"command": "sketch.finish", "params": {}},
]
sign = [vbit, ("vcarve", {"name": "letters", "tool": 3, "depth": 5}), ("profile", {"name": "cut out"}), ("setup", {"file": "sign.nc"})]
panel = [vbit, ("vcarve", {"name": "panel", "tool": 3, "depth": 3, "clear_tool": 1}), ("setup", {"file": "panel.nc"})]
json.dump([run(e, p) for e, p in panel], open(out + "/panel.json", "w"))
json.dump([run(e, p) for e, p in plate], open(out + "/plate.json", "w"))
json.dump([run(e, p) for e, p in plate] + [run("setup", {"file": "whole.ngc", "split_tools": False})], open(out + "/whole.json", "w"))
json.dump([run(e, p) for e, p in plate] + [run("setup", {"file": "atc.nc", "atc": True})], open(out + "/atc.json", "w"))
more = {
    "setup": {"file": "setup.nc", "length": 220, "width": 140, "origin": "lower left", "z_zero": "machine bed", "machine": "Onefinity Woodworker"},
    "small-machine": {"file": "small.nc", "machine": "custom", "travel_x": 150, "travel_y": 500, "travel_z": 160},
    "small-stock": {"file": "small.nc", "length": 150, "width": 100},
}
for name, setup in more.items():
    json.dump([run(e, p) for e, p in plate] + [run("setup", setup)], open(f"{out}/{name}.json", "w"))
json.dump(sign_sketch + [run(e, p) for e, p in sign], open(out + "/sign.json", "w"))
faced = [("setup", {"file": "faced.nc", "length": 140, "width": 60}), ("facing", {"depth": 1}), vbit,
         ("vcarve", {"name": "letters", "tool": 3, "depth": 5}), ("profile", {"name": "cut out"})]
json.dump(sign_sketch + [run(e, p) for e, p in faced], open(out + "/facing.json", "w"))
surfacing = ("tool", {"id": "t1", "number": 1, "name": "1 in surfacing bit", "diameter": 25.4, "rpm": 14000, "feed": 2500, "plunge": 500, "stepdown": 0.5})
spoil = [("setup", {"file": "spoilboard.nc", "thickness": 19, "length": 600, "width": 400, "origin": "lower left", "z_zero": "machine bed", "machine": "Onefinity Woodworker"}),
         surfacing, ("facing", {"name": "flatten the spoilboard", "depth": 0.5, "stepover": 0.7})]
json.dump([run(e, p) for e, p in spoil], open(out + "/spoilboard.json", "w"))
json.dump([run("facing", {})], open(out + "/facing-unsized.json", "w"))
lines_sketch = [
    {"command": "sketch.create", "params": {"plane": "XY", "name": "Tag"}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [0, 0], "p1": [120, 40]}},
    {"command": "sketch.line", "params": {"points": [[10, 10], [60, 10], [60, 30]]}},
    {"command": "sketch.arc.three_point", "params": {"start": [70, 10], "through": [90, 30], "end": [110, 10]}},
    {"command": "sketch.finish", "params": {}},
]
vbit90 = ("tool", {"number": 3, "kind": "v-bit", "angle": 90, "diameter": 12.7})
tag = [vbit90, ("engrave", {"name": "lines", "tool": 3, "depth": 0.6}), ("chamfer", {"name": "edge", "tool": 3, "width": 1}),
       ("profile", {"name": "cut out"}), ("setup", {"file": "lines.nc"})]
json.dump(lines_sketch + [run(e, p) for e, p in tag], open(out + "/lines.json", "w"))
joint_sketch = [
    {"command": "sketch.create", "params": {"plane": "XY", "name": "Joint"}},
    {"command": "sketch.line", "params": {"points": [[0, 0], [100, 0], [100, 60], [60, 60], [60, 45], [40, 45], [40, 60], [0, 60], [0, 0]]}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [30, 15], "p1": [70, 27]}},
    {"command": "sketch.finish", "params": {}},
]
joint = [("pocket", {"name": "slot", "depth": 6, "corners": "dogbone"}), ("profile", {"name": "cut out", "corners": "t-bone"}), ("setup", {"file": "joint.nc"})]
json.dump(joint_sketch + [run(e, p) for e, p in joint], open(out + "/joint.json", "w"))
eighth = ("tool", {"number": 2, "name": "1/8 in end mill", "diameter": 3.175})
vrest = [eighth, vbit, ("vcarve", {"name": "panel", "tool": 3, "depth": 3, "clear_tool": 1, "rest_tool": 2}), ("setup", {"file": "vrest.nc"})]
json.dump([run(e, p) for e, p in vrest], open(out + "/vrest.json", "w"))
rest = [eighth, ("pocket", {"name": "slot", "depth": 6, "rest_tool": 2}), ("profile", {"name": "cut out"}), ("setup", {"file": "rest.nc"})]
json.dump(joint_sketch + [run(e, p) for e, p in rest], open(out + "/rest.json", "w"))
tray_sketch = [
    {"command": "sketch.create", "params": {"plane": "XY", "name": "Tray"}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [0, 0], "p1": [160, 100]}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [10, 10], "p1": [100, 90]}},
    {"command": "sketch.circle.two_point", "params": {"p0": [108, 50], "p1": [150, 50]}},
    {"command": "sketch.finish", "params": {}},
]
bowl = ("tool", {"number": 2, "name": "1/2 in bowl bit", "kind": "bowl bit", "diameter": 12.7, "corner_radius": 3.175})
tray = [bowl, ("pocket", {"name": "tray", "tool": 2, "depth": 10}), ("pocket", {"name": "cup", "shapes": "round holes", "tool": 2, "depth": 10}),
        ("profile", {"name": "cut out"}), ("setup", {"file": "tray.nc"})]
json.dump(tray_sketch + [run(e, p) for e, p in tray], open(out + "/tray.json", "w"))
over = ("tool", {"number": 3, "name": "1/8 in roundover bit", "kind": "roundover bit", "diameter": 12.7, "round_radius": 3.175})
rounded = [bowl, over] + tray[1:3] + [("chamfer", {"name": "rim", "tool": 3, "shapes": "inner shapes"}), ("chamfer", {"name": "cup's rim", "tool": 3, "shapes": "round holes"}),
           ("chamfer", {"name": "outside edge", "tool": 3}), ("profile", {"name": "cut out"}), ("setup", {"file": "rounded.nc"})]
json.dump(tray_sketch + [run(e, p) for e, p in rounded], open(out + "/rounded.json", "w"))
inlay_sketch = [
    {"command": "sketch.create", "params": {"plane": "XY", "name": "Inlay"}},
    {"command": "sketch.line", "params": {"points": [[0, 0], [50, 0], [25, 40], [0, 0]]}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [60, 0], "p1": [90, 30]}},
    {"command": "sketch.circle.two_point", "params": {"p0": [69, 15], "p1": [81, 15]}},
    {"command": "sketch.finish", "params": {}},
]
for part, more in (("pocket", []), ("plug", []), ("no-plug-mix", [("profile", {"name": "cut out"})])):
    which = "plug" if part != "pocket" else "pocket"
    steps = [eighth, vbit, ("inlay", {"name": which, "part": which, "shapes": "outlines", "tool": 3, "clear_tool": 2, "depth": 5, "plug_start": 2.5, "plug_flat": 2.5, "margin": 8}),
             ("setup", {"file": f"inlay-{which}.nc"})] + more
    json.dump(inlay_sketch + [run(e, p) for e, p in steps], open(out + f"/{part}.json", "w"))
irest = [eighth, vbit, ("inlay", {"name": "pocket", "part": "pocket", "shapes": "outlines", "tool": 3, "clear_tool": 1, "rest_tool": 2, "depth": 5, "plug_start": 2.5, "plug_flat": 2.5}),
         ("setup", {"file": "inlay-rest.nc"})]
json.dump(inlay_sketch + [run(e, p) for e, p in irest], open(out + "/irest.json", "w"))
relief_model = [
    {"command": "solid.box", "params": {"length": 80, "width": 52, "height": 12, "corner": [0, 0, 0], "body_name": "Relief"}},
    {"command": "solid.sphere", "params": {"radius": 24, "center": [26, 26, 0], "operation": "join", "targets": ["Relief"]}},
    {"command": "solid.cone", "params": {"radius": 10, "height": 6, "base": [64, 26, 12], "operation": "join", "targets": ["Relief"]}},
]
ball = ("tool", {"number": 2, "kind": "ball nose", "diameter": 6})
relief = [ball, ("relief", {"name": "dome", "tool": 2, "rough_tool": 1}), ("setup", {"file": "relief.nc"})]
json.dump(relief_model, open(out + "/relief-model.json", "w"))
json.dump([run(e, p) for e, p in relief], open(out + "/relief.json", "w"))
json.dump([run(e, p) for e, p in relief], open(out + "/no-body.json", "w"))
taper = ("tool", {"number": 2, "kind": "tapered ball nose", "diameter": 6.35, "tip_radius": 1, "taper": 3.92})
tapered = [taper, ("relief", {"name": "dome", "tool": 2, "rough_tool": 1, "stepover": 0.2}), ("setup", {"file": "tapered.nc"})]
json.dump([run(e, p) for e, p in tapered], open(out + "/tapered.json", "w"))
# a boundary drawn on the XY plane: a circle round the dome with a small circle (left uncarved) in it, and a rounded rectangle round the cone
edge_sketch = [
    {"command": "sketch.create", "params": {"plane": "XY", "name": "Edge"}},
    {"command": "sketch.circle.two_point", "params": {"p0": [8, 26], "p1": [44, 26]}},
    {"command": "sketch.circle.two_point", "params": {"p0": [22, 26], "p1": [30, 26]}},
    {"command": "sketch.rectangle.two_point", "params": {"p0": [52, 12], "p1": [76, 40]}},
    {"command": "sketch.finish", "params": {}},
]
edged = [ball, ("relief", {"name": "dome", "tool": 2, "rough_tool": 1, "boundary": "Edge"}), ("setup", {"file": "edge.nc"})]
json.dump(edge_sketch + [run(e, p) for e, p in edged], open(out + "/edge.json", "w"))
panels_model = [
    {"command": "solid.box", "params": {"length": 200, "width": 120, "height": 18, "corner": [0, 0, 0], "body_name": "Base"}},
    {"command": "solid.box", "params": {"length": 40, "width": 18, "height": 18, "corner": [80, 51, 0], "operation": "cut", "targets": ["Base"]}},
    {"command": "solid.box", "params": {"length": 30, "width": 60, "height": 6, "corner": [20, 30, 12], "operation": "cut", "targets": ["Base"]}},
    {"command": "solid.cylinder", "params": {"radius": 5, "height": 18, "base": [170, 60, 0], "operation": "cut", "targets": ["Base"]}},
    {"command": "solid.box", "params": {"length": 80, "width": 18, "height": 100, "corner": [60, 51, 18], "body_name": "Upright"}},
    {"command": "solid.box", "params": {"length": 40, "width": 18, "height": 18, "corner": [80, 51, 0], "operation": "join", "targets": ["Upright"]}},
    {"command": "solid.box", "params": {"length": 150, "width": 80, "height": 18, "corner": [0, 150, 0], "body_name": "Shelf"}},
    {"command": "solid.fillet", "params": {"edges": [[0, 150, 9], [150, 150, 9], [150, 230, 9], [0, 230, 9]], "radius": 10}},
    {"command": "solid.box", "params": {"length": 150, "width": 12, "height": 9, "corner": [0, 150, 0], "operation": "cut", "targets": ["Shelf"]}},
    {"command": "solid.box", "params": {"length": 40, "width": 40, "height": 40, "corner": [220, 0, 0], "body_name": "Block"}},
    {"command": "solid.fillet", "params": {"edges": [[240, 0, 40]], "radius": 5}},
]
json.dump(panels_model, open(out + "/panels-model.json", "w"))
bead_model = [{"command": "solid.sphere", "params": {"radius": 20, "center": [60, 40, 0], "body_name": "Bead"}}]
json.dump(bead_model, open(out + "/bead-model.json", "w"))
def box(l, w, h, c, name=None, cut=None):
    p = {"length": l, "width": w, "height": h, "corner": c}
    p.update({"body_name": name} if name else {"operation": "cut", "targets": [cut]})
    return {"command": "solid.box", "params": p}
def hole(r, h, b, cut):
    return {"command": "solid.cylinder", "params": {"radius": r, "height": h, "base": b, "operation": "cut", "targets": [cut]}}
door_model = [
    box(200, 120, 18, [0, 0, 0], "Door"), box(30, 60, 6, [20, 30, 12], cut="Door"), hole(5, 18, [170, 60, 0], "Door"),
    box(60, 20, 5, [80, 80, 0], cut="Door"), hole(3, 18, [110, 90, 0], "Door"), hole(10, 4, [150, 30, 0], "Door"),
    hole(8, 3, [100, 30, 15], "Door"),
    box(150, 80, 18, [0, 320, 0], "Frame"), box(150, 12, 6, [0, 320, 12], cut="Frame"), box(150, 12, 6, [0, 388, 0], cut="Frame"),
]
json.dump(door_model, open(out + "/door-model.json", "w"))
json.dump([run("setup", {"file": "door.nc", "length": 240, "width": 160, "origin": "lower left", "place": "corner at the sketch origin"}), run("parts", {"bodies": ["Door"]})],
          open(out + "/door.json", "w"))
bead = [ball, ("setup", {"thickness": 45, "length": 140, "width": 100, "origin": "lower left", "pin_tool": 1, "pin_depth": 10, "file": "bead.nc"}),
        ("relief", {"name": "upper half", "tool": 2, "rough_tool": 1, "stepover": 0.15, "depth": 22}),
        ("relief", {"name": "lower half", "tool": 2, "rough_tool": 1, "stepover": 0.15, "depth": 22, "face": "bottom"})]
json.dump([run(e, p) for e, p in bead], open(out + "/bead.json", "w"))
json.dump([run("parts", {}), run("setup", {"file": "panels.nc"})], open(out + "/panels.json", "w"))
# the same parts on a stock that holds only the Base: the Upright and the Shelf go on a second sheet
json.dump([run("parts", {}), run("setup", {"file": "sheets.nc", "length": 300, "width": 200, "place": "corner at the sketch origin"})], open(out + "/panels-sheets.json", "w"))
json.dump([vbit90, ("engrave", {"tool": 3})] and [run(*vbit90), run("engrave", {"tool": 3})], open(out + "/no-lines.json", "w"))
PY
# settings of its own for each design: the machine last set is kept for the next new design
fresh() { SOLIDCRAFT_SETTINGS_DIR="$(mktemp -d "$T/settings.XXXXXX")" solidcraft-cli --plugins-dir "$T/plugins" run "$@"; }
C=fresh
$C "$T/plate.json" --in router-cam/tests/plate.sc --save router-cam/tests/plate-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/panel.json" --in router-cam/tests/plate.sc --save router-cam/tests/panel-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/whole.json" --in router-cam/tests/plate.sc --save router-cam/tests/whole-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/atc.json" --in router-cam/tests/plate.sc --save router-cam/tests/atc-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/sign.json" --save router-cam/tests/sign-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
for n in setup small-machine small-stock; do
  $C "$T/$n.json" --in router-cam/tests/plate.sc --save router-cam/tests/$n-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
done
$C "$T/no-lines.json" --in router-cam/tests/plate.sc --save router-cam/tests/no-lines-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
for n in pocket plug; do
  $C "$T/$n.json" --save router-cam/tests/inlay-$n-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
done
$C "$T/vrest.json" --in router-cam/tests/plate.sc --save router-cam/tests/vrest-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/irest.json" --save router-cam/tests/inlay-rest-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
solidcraft-cli run "$T/relief-model.json" --save router-cam/tests/relief.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/relief.json" --in router-cam/tests/relief.sc --save router-cam/tests/relief-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/tapered.json" --in router-cam/tests/relief.sc --save router-cam/tests/relief-tapered-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/edge.json" --in router-cam/tests/relief.sc --save router-cam/tests/relief-edge-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
solidcraft-cli run "$T/panels-model.json" --save router-cam/tests/panels.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/panels.json" --in router-cam/tests/panels.sc --save router-cam/tests/panels-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/panels-sheets.json" --in router-cam/tests/panels.sc --save router-cam/tests/panels-sheets-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/no-body.json" --in router-cam/tests/plate.sc --save router-cam/tests/no-body-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/no-plug-mix.json" --save router-cam/tests/no-plug-mix-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
solidcraft-cli run "$T/door-model.json" --save router-cam/tests/door.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/door.json" --in router-cam/tests/door.sc --save router-cam/tests/door-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
solidcraft-cli run "$T/bead-model.json" --save router-cam/tests/bead.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
$C "$T/bead.json" --in router-cam/tests/bead.sc --save router-cam/tests/bead-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
for n in facing spoilboard facing-unsized lines joint rest tray rounded; do
  $C "$T/$n.json" --save router-cam/tests/$n-job.sc > "$T/log" 2>&1 || { tail -c 800 "$T/log"; exit 1; }
done
echo "wrote router-cam/tests/plate-job.sc, whole-job.sc, sign-job.sc and panel-job.sc"
rm -rf "$T"
