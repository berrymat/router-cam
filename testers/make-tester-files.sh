#!/bin/sh
# Rebuild the testers' three small jobs: the designs and the G-code beside this script.
# Needs ../dist/router-cam.zip (./build.sh makes it) and solidcraft-cli.
#   test-1-square   one tool, straight moves only: a 40 x 30 pocket 2 mm deep
#   test-2-circle   one tool, arcs: a 40 mm round pocket 2 mm deep
#   test-3-change   two tools in one file: a 30 x 20 pocket 1 mm deep with each
# All on a 100 x 100 x 12 board, X0 Y0 on its lower left corner, Z0 on its top.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"; cd "$HERE"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
P="$T/plugins/router-cam"; mkdir -p "$P" "$T/home"
unzip -q ../dist/router-cam.zip -d "$P"
export HOME="$T/home"
C="solidcraft-cli --plugins-dir $T/plugins"
$C exec plugin.inspect "{\"path\": \"$P\"}" > "$T/inspect.json"
python3 -I - "$P" "$T" <<'PY'
import json, sys
path, t = sys.argv[1:]
approval = json.load(open(t + "/inspect.json"))["approval"]
run = lambda entry, params: {"command": "plugin.run", "params": {"path": path, "approval": approval, "entry": entry, "params": params}}
def sketch(name, *shapes):
    return [{"command": "sketch.create", "params": {"plane": "XY", "name": name}}, rect([0, 0], [100, 100]), *shapes,  # the board's edge, then what is cut
            {"command": "sketch.finish", "params": {}}]
rect = lambda a, b: {"command": "sketch.rectangle.two_point", "params": {"p0": a, "p1": b}}
circle = lambda a, b: {"command": "sketch.circle.two_point", "params": {"p0": a, "p1": b}}
setup = lambda file, **more: run("setup", {"file": file, "thickness": 12, "length": 100, "width": 100, "origin": "lower left", "safe_z": 10,
                                           "place": "corner at the sketch origin", "machine": "Onefinity Woodworker", **more})
# slow on purpose: a little over a third of the usual feed
mill = lambda number, name: run("tool", {"id": "t1", "number": 1, "name": name, "diameter": 6.35, "rpm": 15000, "feed": 900, "plunge": 300, "stepdown": 1} if number == 1 else
                                {"number": number, "name": name, "diameter": 6.35, "rpm": 15000, "feed": 900, "plunge": 300, "stepdown": 1})
pocket = lambda name, tool, depth, **more: run("pocket", {"name": name, "tool": tool, "depth": depth, **more})
jobs = {
    "test-1-square": sketch("Square", rect([30, 35], [70, 65])) + [mill(1, "1/4 in end mill"), setup("test-1-square.nc", arcs=False), pocket("square", 1, 2, shapes="inner shapes")],
    "test-2-circle": sketch("Circle", circle([30, 50], [70, 50])) + [mill(1, "1/4 in end mill"), setup("test-2-circle.nc"), pocket("circle", 1, 2, shapes="round holes")],
    "test-3-change": sketch("Left", rect([15, 40], [45, 60])) + sketch("Right", rect([55, 40], [85, 60]))
        + [mill(1, "1/4 in end mill"), mill(2, "second 1/4 in end mill"), setup("test-3-change.nc", split_tools=False, arcs=False),
           pocket("left", 1, 1, shapes="inner shapes", sketch="Left"), pocket("right", 2, 1, shapes="inner shapes", sketch="Right")],
}
for name, steps in jobs.items():
    json.dump(steps, open(f"{t}/{name}.json", "w"))
PY
for n in test-1-square test-2-circle test-3-change; do
  rm -f "$n.sc"
  # settings of its own: the machine last set is kept for the next new design
  SOLIDCRAFT_SETTINGS_DIR="$T/settings-$n" $C run "$T/$n.json" --save "$n.sc" > "$T/log" 2>&1 || { tail -c 1200 "$T/log"; exit 1; }
  ../write-design.sh "$T/out/$n" "$n.sc" > "$T/log" 2>&1 || { tail -c 1200 "$T/log"; exit 1; }
  cp "$T/out/$n/"*.nc .
done
rm -f ./*.bak
ls ./*.nc
