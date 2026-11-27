#!/usr/bin/env bash
# M0's acceptance checks, in one command:
#
#   scripts/check-m0.sh SHEET [SECONDS]
#
# Builds the release binary, runs the tests, reads the window back at several
# magnifications and compares it with the sheet pixel by pixel, then pans the
# sheet for SECONDS (5 by default) and reports the frame times.
#
# The screenshot checks read the window back through XWayland, so they start the
# editor with WAYLAND_DISPLAY unset. Windows will appear on the screen briefly.
# The pan asks for a WINDOW_SIZE window (3840x2160 by default); the compositor may
# hand out less, and the report says how large the canvas really was.
set -euo pipefail

cd "$(dirname "$0")/.."

sheet=${1:?usage: scripts/check-m0.sh SHEET [SECONDS]}
seconds=${2:-5}
window=${WINDOW_SIZE:-3840x2160}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release
cargo test --workspace

binary=target/release/sprite-editor
through_xwayland=(env -u WAYLAND_DISPLAY "DISPLAY=${DISPLAY:-:0}" "RUST_LOG=${RUST_LOG:-warn}")
# A run that neither finishes nor fails on its own is stopped after this many seconds.
timeout=${RUN_TIMEOUT:-90}
status=0

for scale in 1 4 16; do
    echo "== screenshot check at $scale x"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$sheet" --scale "$scale" \
        --shot "$out/shot-$scale.png" --verify || status=1
done

echo "== pan for $seconds s in a $window window"
timeout "$timeout" "${through_xwayland[@]}" "$binary" "$sheet" --scale 1 --perf "$seconds" \
    --size "$window" || status=1

echo "screenshots: $out"
exit "$status"
