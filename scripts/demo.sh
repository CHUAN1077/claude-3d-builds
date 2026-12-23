#!/usr/bin/env bash
# End-to-end demo of the claude3d workflow in a throwaway project folder.
# Usage: scripts/demo.sh [work_dir]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if command -v claude3d >/dev/null 2>&1; then
  CMD=(claude3d)
elif [ -x "$ROOT/target/release/claude3d" ]; then
  CMD=("$ROOT/target/release/claude3d")
elif [ -x "$ROOT/target/debug/claude3d" ]; then
  CMD=("$ROOT/target/debug/claude3d")
elif command -v cargo >/dev/null 2>&1; then
  (cd "$ROOT" && cargo build --release --quiet)
  CMD=("$ROOT/target/release/claude3d")
else
  echo "claude3d is not built. Run 'cargo build --release' in $ROOT or put claude3d on PATH." >&2
  exit 1
fi

export CLAUDE3D_NO_VIEWER=1
WORK="${1:-$(mktemp -d)}"
mkdir -p "$WORK"
cd "$WORK"
echo "== Demo project: $WORK"

echo; echo "== 1. Design it: start from the headphone-hook template"
"${CMD[@]}" init "Desk hook" --template hook --process fdm --material PLA --printer bambu-a1-mini \
  -d "Clamp-on headphone hook for a 28 mm desk"

echo; echo "== 2. Build version 1 and render it"
"${CMD[@]}" build
"${CMD[@]}" render
"${CMD[@]}" measure --thickness --samples 600

echo; echo "== 3. Iterate: longer arm, new version, compare"
"${CMD[@]}" set arm=70 -m "longer arm"
"${CMD[@]}" render --compare 1 --out out/compare.png

echo; echo "== 4. Try it: push test and stress estimate (estimates only)"
"${CMD[@]}" try tip --dir +x --height 55 --loads 0.35kg,0.45kg
"${CMD[@]}" stress --part body --load 10N --dir -y --axis z

echo; echo "== 5. Build it: exports, notes, making plan"
"${CMD[@]}" meta \
  steps='["Check the fit on the desk edge", "Hang the headphones on the lower arm"]' \
  shopping_list='[]'
"${CMD[@]}" export --format all
"${CMD[@]}" plan

echo; echo "== Done. Open these files:"
echo "   $WORK/BUILD.md"
ls "$WORK/out"/*.png 2>/dev/null || true
ls "$WORK/out/stl" "$WORK/out/3mf" "$WORK/out/step" 2>/dev/null || true
