#!/bin/sh
# The stock shown in the design as the body "CAM stock": its size and place, that it follows the
# job as one step of the history, and that it is never taken for a part or a model to carve.
# Takes several commands in one design to see, so it is no case of `plugin test`.
# Uses the built router-cam/, a throwaway plugins folder and a settings folder for each design.
set -e
cd "$(dirname "$0")"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
P="$T/plugins/router-cam"; mkdir -p "$P"
cp -R router-cam/plugin.json router-cam/router-cam.wasm router-cam/icons "$P/"
SOLIDCRAFT_SETTINGS_DIR="$T/inspect" solidcraft-cli --plugins-dir "$T/plugins" exec plugin.inspect "{\"path\": \"$P\"}" > "$T/inspect.json"
python3 -I - "$P" "$T" <<'PY'
import json, os, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
path, t = sys.argv[1:]
approval = json.load(open(t + "/inspect.json"))["approval"]
run = lambda entry, /, **params: {"command": "plugin.run", "params": {"path": path, "approval": approval, "entry": entry, "params": params}}
cmd = lambda command, /, **params: {"command": command, "params": params}
LOOK = cmd("document.inspect", measure=True, sketches=False)
plate = [cmd("sketch.create", plane="XY", name="Plate"), cmd("sketch.rectangle.two_point", p0=[0, 0], p1=[100, 60]), cmd("sketch.finish")]
STEP = cmd("timeline.inspect", feature="CAM stock")
block = cmd("solid.box", length=80, width=52, height=12, corner=[10, 0, 0], name="Block", body_name="Block")
ball = run("tool", number=2, kind="ball nose", diameter=6)

def design(name, steps, settings=None, fails=None):
    json.dump(steps, open(f"{t}/{name}.json", "w"))
    out = f"{t}/{name}.out"
    env = dict(os.environ, SOLIDCRAFT_SETTINGS_DIR=f"{t}/settings-{settings or name}")
    p = subprocess.run(["solidcraft-cli", "--plugins-dir", t + "/plugins", "run", f"{t}/{name}.json", "--results", "--json-out", out], env=env, capture_output=True, text=True)
    said = p.stdout + p.stderr
    if fails:
        assert p.returncode and fails in said, f"{name}: wanted the refusal `{fails}`, got {said[-600:]}"
        return []
    assert p.returncode == 0, f"{name}: {said[-900:]}"
    return json.load(open(out))

def stock(doc):
    """The stock's box: [min, max], or None."""
    b = [b for b in doc["bodies"] if b["name"] == "CAM stock"]
    assert len(b) < 2, b
    return [[round(v, 2) for v in b[0]["bbox"][k]] for k in ("min", "max")] if b else None

def zero(doc):
    """Where the tip of the cone at X0 Y0 is, and whether it is shown."""
    b = [b for b in doc["bodies"] if b["name"] == "CAM zero"]
    assert len(b) == 1, b
    lo, hi = b[0]["bbox"]["min"], b[0]["bbox"]["max"]
    assert hi[2] - lo[2] >= 10 and hi[2] - lo[2] > hi[0] - lo[0], b
    return [round((lo[0] + hi[0]) / 2, 2), round((lo[1] + hi[1]) / 2, 2), round(lo[2], 2)], b[0]["visible"]

def is_(what, got, want):
    assert got == want, f"{what}: {got}, not {want}"

def follows():
    r = design("follows", plate + [run("profile"), LOOK, run("setup", thickness=18), LOOK, run("setup", length=200, width=120, thickness=12), LOOK, STEP,
               run("setup", place="corner at the sketch origin"), LOOK, run("setup", length=90, width=50), LOOK, run("remove-op", row="op1"), LOOK,
               run("setup", length=0, width=0), LOOK, run("profile"), LOOK, run("setup", show_stock=False), LOOK, run("move-up", row="op2"), LOOK])
    docs = [d for d in r if "bodies" in d and "timeline" in d]
    is_("before the Stock form", stock(docs[0]), None)
    is_("the drawing's size", stock(docs[1]), [[0, 0, -18], [100, 60, 0]])
    is_("a size, centred", stock(docs[2]), [[-50, -30, -12], [150, 90, 0]])
    is_("from the corner", stock(docs[3]), [[0, 0, -12], [200, 120, 0]])
    is_("a board too small is still shown", stock(docs[4]), [[0, 0, -12], [90, 50, 0]])
    assert any(d.get("result", {}).get("check") == "not passed" for d in r), "the small board passed"
    is_("no cuts", stock(docs[5]), [[0, 0, -12], [90, 50, 0]])
    is_("no cuts and no size: the sketch's", stock(docs[6]), [[0, 0, -12], [100, 60, 0]])
    is_("a cut again", stock(docs[7]), [[0, 0, -12], [100, 60, 0]])
    is_("switched off", stock(docs[8]), None)
    is_("stays off", stock(docs[9]), None)
    is_("steps in the history", [f["name"] for f in docs[2]["timeline"]], ["Plate", "CAM stock", "CAM zero"])
    is_("steps once switched off", [f["name"] for f in docs[8]["timeline"]], ["Plate"])
    # the next design keeps the choice
    r = design("next", plate + [run("profile"), LOOK], settings="follows")
    is_("the next design", stock(r[-1]), None)
    return "it has the stock's size and place, follows the job as one step, and can be switched off"

def uncut():
    # a stock set up before there is a cut, or anything drawn at all
    far = [cmd("sketch.create", plane="XY", name="Sign"), cmd("sketch.rectangle.two_point", p0=[50, 40], p1=[150, 100]), cmd("sketch.finish")]
    size = dict(length=300, width=100)
    r = design("uncut", [run("setup"), LOOK, run("setup", **size), LOOK, *far, run("setup", thickness=18), LOOK, run("setup", place="corner at the sketch origin"), LOOK,
               run("setup", place="centred on the drawing"), LOOK, run("profile"), LOOK, cmd("storage.get", plugin="router-cam")])
    docs = [d for d in r if "bodies" in d and "timeline" in d]
    centred, corner = [[-50, 20, -18], [250, 120, 0]], [[0, 0, -18], [300, 100, 0]]
    is_("nothing drawn, no size", stock(docs[0]), None)
    is_("nothing drawn", stock(docs[1]), corner)
    is_("centred before a cut", stock(docs[2]), centred)
    is_("moved to the corner before a cut", stock(docs[3]), corner)
    is_("and back", stock(docs[4]), centred)
    is_("the first cut leaves it there", stock(docs[5]), centred)
    is_("the first cut takes the drawing, not the mark", r[-1]["document"]["ops"][0]["sketch"], "Sign")
    return "before there is a cut, Stock position goes by the first sketch"

def marked():
    steps = plate + [run("profile"), run("setup", length=200, width=120, thickness=12, origin="lower left"), LOOK]
    at = {"lower right": [150, -30, 0], "upper left": [-50, 90, 0], "upper right": [150, 90, 0], "centre": [50, 30, 0], "sketch origin": [0, 0, 0]}
    for o in at:
        steps += [run("setup", origin=o), LOOK]
    # the Stock form's live preview moves it too
    seen = run("setup", origin="centre")
    seen["params"]["preview"] = True
    steps += [seen, LOOK, cmd("browser.visibility", items=["CAM zero"], visible=False), run("setup", origin="lower left"), LOOK]
    docs = [d for d in design("marked", steps) if "bodies" in d and "timeline" in d]
    is_("X0 Y0", [zero(d)[0] for d in docs], [[-50, -30, 0], *at.values(), at["centre"], [-50, -30, 0]])
    is_("shown until it is hidden, and then not", [zero(d)[1] for d in docs], [True] * 7 + [False])
    is_("one mark", [f["name"] for f in docs[-1]["timeline"]], ["Plate", "CAM stock", "CAM zero"])
    is_("the board stays", stock(docs[-1]), [[-50, -30, -12], [150, 90, 0]])
    # the sketch 0.53.1 marked it with gives way to the cone
    r = design("old-mark", plate + [cmd("sketch.create3d", name="CAM zero"), cmd("sketch.line3d", points=[[0, 0, 0], [15, 0, 0]]), cmd("sketch.finish"), run("setup"), LOOK])
    is_("the old mark", [(f["name"], f["type"]) for f in r[-1]["timeline"]], [("Plate", "Sketch"), ("CAM stock", "BoxFeature"), ("CAM zero", "ConeFeature")])
    return "a cone stands at X0 Y0 on the board, and moves with it, in a preview too"

def relief():
    r = design("relief", [run("setup", length=120, width=80, thickness=20), block, ball, run("relief", tool=2), LOOK, run("toolpath"), LOOK, cmd("storage.get", plugin="router-cam")])
    docs = [d for d in r if "bodies" in d and "timeline" in d]
    is_("the board round the model", stock(docs[0]), [[-10, -14, -8], [110, 66, 12]])
    is_("after Show path", stock(docs[1]), stock(docs[0]))
    is_("X0 Y0 on the board's top", zero(docs[1])[0], [0, 0, 12])
    is_("the model carved", r[-1]["document"]["ops"][0]["body"], "Block")
    design("relief-of-stock", [run("setup", length=120, width=80), block, ball, run("relief", tool=2, body="CAM stock")], fails="is not a model to carve")
    return "a relief carves the model, whose top is the board's"

def parts():
    first = [run("setup", length=300, width=200, thickness=12), cmd("solid.box", length=100, width=60, height=12, corner=[0, 0, 40], name="Side", body_name="Side")]
    r = design("parts", first + [run("parts"), LOOK, cmd("storage.get", plugin="router-cam")])
    sketches = {o["sketch"] for o in r[-1]["document"]["ops"]}
    assert sketches and all(s.startswith("body:Side") for s in sketches), sketches
    got = stock([d for d in r if "timeline" in d][0])
    is_("the sheet", [round(got[1][i] - got[0][i], 2) for i in range(3)] + [got[1][2]], [300, 200, 12, 0])
    design("parts-of-stock", first + [run("parts", bodies=["CAM stock"])], fails="is not a part to cut")
    design("parts-of-mark", first + [run("parts", bodies=["CAM zero"])], fails="is not a part to cut")
    return "Parts from bodies leaves the board alone"

def kept():
    # its look and whether it is hidden are the user's; a sketch being drawn is not disturbed; one undo takes a change back
    r = design("kept", plate + [run("profile"), run("setup", thickness=18), cmd("browser.visibility", items=["CAM stock"], visible=False), run("setup", thickness=9), LOOK, cmd("edit.undo"), LOOK])
    docs = [d for d in r if "bodies" in d and "timeline" in d]
    is_("thinner", stock(docs[0]), [[0, 0, -9], [100, 60, 0]])
    is_("still hidden", {b["name"]: b["visible"] for b in docs[0]["bodies"]}, {"CAM stock": False, "CAM zero": True})
    is_("one undo", stock(docs[1]), [[0, 0, -18], [100, 60, 0]])
    r = design("sketching", plate + [run("profile"), cmd("sketch.create", plane="XY", name="Open"), run("setup", thickness=18), LOOK])
    is_("while a sketch is open", (stock(r[-1]), r[-1]["active_sketch"] is not None), (None, True))
    # the Stock form's live preview draws the board (a script keeps it; the app's window throws it away)
    look = run("setup", length=200, width=120, thickness=12)
    look["params"]["preview"] = True
    r = design("preview", plate + [run("profile"), run("setup", thickness=18), look, LOOK])
    is_("previewed", stock(r[-1]), [[-50, -30, -12], [150, 90, 0]])
    return "a preview draws it, hiding it lasts, one undo takes a change back, and an open sketch is left alone"

def renamed():
    # the plugin knows its bodies by the steps that made them, whatever they are called
    size = dict(length=300, width=200, thickness=12)
    look = lambda docs: [(f["name"], f["type"]) for f in docs["timeline"]]
    side = cmd("solid.box", length=100, width=60, height=12, corner=[0, 0, 40], name="Side", body_name="Side")
    r = design("renamed-body", [run("setup", **size), cmd("body.rename", body="CAM stock", name="Board"), cmd("body.rename", body="CAM zero", name="Tip"), side, run("parts"), cmd("storage.get", plugin="router-cam"),
                                run("setup", thickness=15), LOOK])
    sketches = {o["sketch"] for o in [d for d in r if "document" in d][0]["document"]["ops"]}
    assert sketches and all(s.startswith("body:Side") for s in sketches), sketches
    is_("the names stay", sorted(b["name"] for b in r[-1]["bodies"]), ["Board", "Side", "Tip"])
    is_("and it follows", [round(b["bbox"]["min"][2], 2) for b in r[-1]["bodies"] if b["name"] == "Board"], [-15])
    design("renamed-part", [run("setup", **size), cmd("body.rename", body="CAM stock", name="Board"), side, run("parts", bodies=["Board"])], fails="is not a part to cut")
    design("renamed-relief", [run("setup", **size), cmd("body.rename", body="CAM stock", name="Board"), block, ball, run("relief", tool=2, body="Board")], fails="is not a model to carve")
    r = design("renamed-step", plate + [run("setup", thickness=12), cmd("timeline.rename", feature="CAM stock", name="Board"), cmd("timeline.rename", feature="CAM zero", name="Tip"), run("setup", thickness=15), LOOK,
                                        run("setup", show_stock=False), LOOK, run("setup", show_stock=True), LOOK])
    docs = [d for d in r if "bodies" in d and "timeline" in d]
    is_("one step each", look(docs[0]), [("Plate", "Sketch"), ("Board", "BoxFeature"), ("Tip", "ConeFeature")])
    is_("changed in place", stock(docs[0]), [[0, 0, -15], [100, 60, 0]])
    is_("switched off", look(docs[1]), [("Plate", "Sketch")])
    is_("and on again", look(docs[2]), [("Plate", "Sketch"), ("CAM stock", "BoxFeature"), ("CAM zero", "ConeFeature")])
    # another body has the name already: the board gets another, and is still no part
    r = design("name-taken", [cmd("solid.cylinder", radius=5, height=5, base=[500, 0, 0], name="Peg", body_name="CAM stock"), run("setup", **size), side, run("parts"), cmd("storage.get", plugin="router-cam")])
    is_("parts beside a taken name", {o["sketch"].split("/")[0] for o in r[-1]["document"]["ops"]}, {"body:Side"})
    return "renamed, they still are the plugin's own: followed in place, and neither a part nor a model"

with ThreadPoolExecutor(4) as pool:
    jobs = [pool.submit(f) for f in (follows, uncut, marked, relief, parts, kept, renamed)]
bad = 0
for j in jobs:
    if j.exception():
        bad = 1
        print("FAIL ", type(j.exception()).__name__, j.exception())
    else:
        print("pass ", j.result())
sys.exit(bad)
PY
