#!/bin/sh
# What a new design starts with, which takes two designs to see and so is no case of `plugin test`:
# the machine last set in one design is there in the next, and the wood and the file name are not.
# Also: a sketch too big for the plugin to read still lets the job be changed.
# Uses the built router-cam/, a throwaway plugins folder and settings folder.
set -e
cd "$(dirname "$0")"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
P="$T/plugins/router-cam"; mkdir -p "$P"
cp -R router-cam/plugin.json router-cam/router-cam.wasm router-cam/icons "$P/"
export SOLIDCRAFT_SETTINGS_DIR="$T/settings"
C="solidcraft-cli --plugins-dir $T/plugins"
$C exec plugin.inspect "{\"path\": \"$P\"}" > "$T/inspect.json"
python3 -I - "$P" "$T" <<'PY'
import json, math, sys
path, t = sys.argv[1:]
approval = json.load(open(t + "/inspect.json"))["approval"]
run = lambda entry, params: {"command": "plugin.run", "params": {"path": path, "approval": approval, "entry": entry, "params": params}}
json.dump([run("tool", {"id": "t1", "number": 1, "name": "my 1/4 in", "diameter": 6.35}), run("save-tools", {}),
           run("setup", {"machine": "Onefinity Journeyman", "origin": "lower left", "safe_z": 15, "thickness": 12, "file": "first.nc"})], open(t + "/first.json", "w"))
json.dump([{"command": "sketch.create", "params": {"plane": "XY", "name": "Plate"}},
           {"command": "sketch.rectangle.two_point", "params": {"p0": [0, 0], "p1": [100, 60]}}, {"command": "sketch.finish", "params": {}},
           run("profile", {})], open(t + "/second.json", "w"))
rings = [{"command": "sketch.line", "params": {"closed": True, "points": [[round(r * math.cos(math.tau * j / 400), 4), round(r * math.sin(math.tau * j / 400), 4)] for j in range(400)]}} for r in range(200, 320, 10)]
json.dump([{"command": "sketch.create", "params": {"plane": "XY", "name": "Big"}}, *rings, {"command": "sketch.finish", "params": {}},
           run("profile", {"tabs": 0}), run("setup", {"safe_z": 12}), run("remove-op", {"row": "op1"})], open(t + "/big.json", "w"))
# few curves, but splines of very many points
art = [{"command": "sketch.spline.fit_point", "params": {"periodic": True, "points": [[round(r * math.cos(math.tau * j / 480), 6), round(r * math.sin(math.tau * j / 480), 6)] for j in range(480)]}} for r in range(200, 380, 10)]
json.dump([{"command": "sketch.create", "params": {"plane": "XY", "name": "Art"}}, *art, {"command": "sketch.finish", "params": {}},
           run("profile", {"tabs": 0}), run("setup", {"safe_z": 12}), run("remove-op", {"row": "op1"})], open(t + "/art.json", "w"))
# many bodies for Parts from bodies to look at: reading the parts again for the check would be too many calls
box = lambda i: {"command": "solid.box", "params": {"length": 40, "width": 30, "height": 12, "corner": [i % 10 * 60, i // 10 * 50, 40], "name": f"P{i}", "body_name": f"P{i}"}}
ball = lambda i: {"command": "solid.sphere", "params": {"center": [i % 10 * 60, 600 + i // 10 * 50, 60], "radius": 10, "name": f"B{i}", "body_name": f"B{i}"}}
json.dump([run("setup", {"thickness": 12}), *map(box, range(50)), *map(ball, range(30)), run("parts", {})], open(t + "/many.json", "w"))
PY
for n in first second; do
  $C run "$T/$n.json" --save "$T/$n.sc" > "$T/log" 2>&1 || { tail -c 1200 "$T/log"; exit 1; }
done
$C run "$T/big.json" > "$T/log" 2>&1 || { tail -c 600 "$T/log"; exit 1; }
echo "pass  a job on a sketch too big to read can still be changed"
$C run "$T/art.json" > "$T/log" 2>&1 || { tail -c 600 "$T/log"; exit 1; }
echo "pass  also when it is its splines' points that are many"
$C run "$T/many.json" > "$T/log" 2>&1 || { tail -c 600 "$T/log"; exit 1; }
echo "pass  parts are made from a design of many bodies, checked or not"
solidcraft-cli exec --in "$T/second.sc" storage.get '{"plugin": "router-cam"}' > "$T/job.json"
python3 -I - "$T/job.json" <<'PY'
import json, sys
job = json.load(open(sys.argv[1]))["document"]
s = job["stock"]
got = (s["machine"], s["travel_x"], s["origin"], s["safe_z"], s["thickness"], s["file"], job["tools"][0]["name"], job["ops"][0]["tool"])
want = ("Onefinity Journeyman", 1244, "lower left", 15, 18, "part.nc", "my 1/4 in", 1)
if got != want:
    sys.exit(f"a new design starts with {got}, not {want}")
print("pass  a new design starts with the machine and the tools last kept")
PY
