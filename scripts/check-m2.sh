#!/usr/bin/env bash
# M2's acceptance checks, in one command:
#
#   scripts/check-m2.sh FIXTURES [SECONDS]
#
# Builds the release binary and runs the tests. FIXTURES names a folder holding the two
# sample sheets, told by "Blue Mary" and "Brodan" in their file names. With it, the
# tests also save frames of the real sheets and read them back, and in a release build
# 200 strokes are undone and taken again, the time printed. Then the editor opens the
# smaller sheet, makes a frame of its first slice, paints on it with every tool and
# saves it, and the window is read back through XWayland with the frame on show: every
# opaque pixel of the saved file must be one flat square of its own colour on screen,
# and the whole frame must be on screen. A picture of the same frame larger, its edge
# drawn, is kept to look over; and the frame is panned for SECONDS (5 by default) with
# the frame times reported. Nothing may cover the window while it pans: the compositor
# sends a covered window one frame a second.
#
# The window appears on the screen briefly, several times.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m2.sh FIXTURES [SECONDS], FIXTURES a folder with the sample sheets}
seconds=${2:-5}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release
export SPRITE_SHEET_FIXTURES="$fixtures"
cargo test --workspace

binary=target/release/sprite-editor
through_xwayland=(env -u WAYLAND_DISPLAY "DISPLAY=${DISPLAY:-:0}" "RUST_LOG=${RUST_LOG:-warn}")
# A run that neither finishes nor fails on its own is stopped after this many seconds.
timeout=${RUN_TIMEOUT:-120}
status=0

# The first file in the fixtures whose name holds this, if there is one.
sheet_in() {
    find "$fixtures" -maxdepth 1 -type f -iname "*$1*" -print -quit
}

brodan=$(sheet_in Brodan)

echo "== the real sheets and 200 strokes, in a release build"
cargo test --release -p sprite-core -- --nocapture --test-threads=1 samples two_hundred || status=1

if [[ -z "$brodan" ]]; then
    echo "== no sheet found with Brodan in its name"
    status=1
else
    echo "== a frame painted with every tool at 4 x, the window held against the saved file"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$brodan" --scale 4 --paint \
        --shot "$out/m2-paint-4.png" --verify || status=1

    echo "== the same frame at 8 x, larger, its edge drawn"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$brodan" --scale 8 --paint \
        --shot "$out/m2-frame-8.png" || status=1

    echo "== pan for $seconds s with the frame on show"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$brodan" --scale 8 --paint \
        --perf "$seconds" || status=1
fi

echo "pictures: $out"
exit "$status"
