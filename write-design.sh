#!/bin/sh
# Write a design's G-code with the built plugin, without the app, for checking:
#   ./write-design.sh OUT_DIR design.sc [steps.json]
# OUT_DIR gets the G-code files, the picture and reply.json (what the write entry answered,
# with the limits its safety check used). steps.json, if given, is a JSON list of
# [entry, params] pairs run on the design first (the design file itself is not changed).
# Uses dist/router-cam.zip, a throwaway plugins folder and a scratch HOME, so neither the
# app's plugins nor the user's tool library are touched.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$(mkdir -p "$1" && cd "$1" && pwd)"
DESIGN="$2"
STEPS="${3:-}"
T=$(mktemp -d)
export HOME="$T/home"
mkdir -p "$HOME" "$T/plugins"
C="solidcraft-cli --plugins-dir $T/plugins --keep-plugin-approvals"
python3 -I - "$HERE/dist/router-cam.zip" "$OUT" "$T/install.json" <<'PY'
import json, sys
zip_, out, script = sys.argv[1:]
json.dump([{"command": "plugin.install", "params": {"path": zip_, "approve": {
    "command_groups": [], "folders": [{"name": "gcode", "path": out, "read": False, "write": True}],
    "fuel": 100000000000, "memory_mib": 128}}}], open(script, "w"))
PY
$C run "$T/install.json" --results --json-out "$T/installed.json" > "$T/log" 2>&1 || { tail -c 1500 "$T/log"; rm -rf "$T"; exit 1; }
python3 -I - "$T/installed.json" "$T/plugins/router-cam" "$T/script.json" "$STEPS" <<'PY'
import json, sys
installed, path, script, steps = sys.argv[1:]
r = json.load(open(installed))
approval = (r["results"] if isinstance(r, dict) else r)[0]["approval"]
run = lambda entry, params: {"command": "plugin.run", "params": {"path": path, "approval": approval, "entry": entry, "params": params, "named": True}}
cmds = [run(e, p) for e, p in (json.load(open(steps)) if steps else [])] + [run("write", {})]
json.dump(cmds, open(script, "w"))
PY
if ! $C run "$T/script.json" --in "$DESIGN" --results --json-out "$T/results.json" > "$T/log" 2>&1; then
  tail -c 1500 "$T/log"; [ -f "$T/results.json" ] && tail -c 1500 "$T/results.json"; rm -rf "$T"; exit 1
fi
python3 -I -c "
import json, sys
r = json.load(open(sys.argv[1]))
r = r['results'] if isinstance(r, dict) else r
json.dump(r[-1], open(sys.argv[2] + '/reply.json', 'w'), indent=1)
res = r[-1].get('result', r[-1])
print(json.dumps({k: res.get(k) for k in ('files', 'warnings') if k in res}))
" "$T/results.json" "$OUT"
rm -rf "$T"
