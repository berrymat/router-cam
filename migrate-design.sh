#!/bin/sh
# Carry the CAM jobs of designs made with sccam-cam (this plugin's id up to 0.50) over to Router CAM:
#   ./migrate-design.sh OUT_DIR design.sc...
# A migrated copy of each design goes to OUT_DIR; the designs themselves are not changed, and
# a file that is already in OUT_DIR is not overwritten. The old job stays in the copy, unused.
# Uses dist/router-cam.zip's contents, a throwaway plugins folder and a scratch HOME.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
[ $# -ge 2 ] || { echo "usage: $0 OUT_DIR design.sc..." >&2; exit 2; }
OUT="$(mkdir -p "$1" && cd "$1" && pwd)"; shift
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
export HOME="$T/home"
P="$T/plugins/router-cam"; mkdir -p "$HOME" "$P"
unzip -q "$HERE/dist/router-cam.zip" -d "$P"
C="solidcraft-cli --plugins-dir $T/plugins"
$C exec plugin.inspect "{\"path\": \"$P\"}" > "$T/inspect.json"
failed=0
for d in "$@"; do
  to="$OUT/$(basename "$d")"
  if [ -e "$to" ]; then echo "$d: $to is already there, skipped" >&2; failed=1; continue; fi
  if solidcraft-cli exec --in "$d" storage.get '{"plugin": "sccam-cam"}' > "$T/old.json" 2> "$T/log" &&
     python3 -I - "$T" "$P" <<'PY' 2>> "$T/log" &&
import json, sys
t, path = sys.argv[1:]
job = json.load(open(t + "/old.json")).get("document")
if not job:
    sys.exit("no job made by sccam-cam in it")
approval = json.load(open(t + "/inspect.json"))["approval"]
json.dump([{"command": "plugin.run", "params": {"path": path, "approval": approval, "entry": "import-job", "params": {"job": job}}}], open(t + "/run.json", "w"))
PY
     $C run "$T/run.json" --in "$d" --save "$to" >> "$T/log" 2>&1; then
    echo "$d -> $to"
  else
    echo "$d: not migrated: $(tail -c 400 "$T/log")" >&2; failed=1
  fi
done
exit $failed
