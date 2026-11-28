#!/usr/bin/env bash
# M3's acceptance checks, in one command:
#
#   scripts/check-m3.sh FIXTURES [SECONDS]
#
# Builds the release binary and runs the tests. FIXTURES names a folder holding the two
# sample sheets, told by "Blue Mary" and "Brodan" in their file names. With it, the tests
# also write an animation of Blue Mary's first thirteen slices as a GIF and as a strip in
# a release build, and read both back. Then the editor opens Blue Mary, makes an
# animation of its first thirteen slices, a hundred milliseconds a moment, and shows it:
#
#   - writes it as a GIF, reads it back, and holds the file against the timeline: a frame
#     for each moment, each for its time;
#   - holds the window against each moment in turn, pixel for pixel where it is opaque,
#     and the whole of every moment on screen;
#   - plays it for SECONDS (5 by default) and reports the frame times and how far each
#     moment kept its time on screen;
#   - keeps a picture of it with the onion skin on, two moments each way at half, to look
#     over.
#
# Nothing may cover the window while it plays: the compositor sends a covered window one
# frame a second.
#
# The window appears on the screen briefly, several times.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m3.sh FIXTURES [SECONDS], FIXTURES a folder with the sample sheets}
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

blue=$(sheet_in "Blue Mary")

echo "== the real sheets' animation, written and read back in a release build"
cargo test --release -p sprite-core the_sample_walk -- --nocapture --test-threads=1 || status=1

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    echo "== an animation of the first slices: the GIF read back, each moment held against the window"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --animate \
        --gif "$out/m3-walk.gif" --shot "$out/m3-moments.png" --verify || status=1

    echo "== play it for $seconds s"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --animate \
        --perf "$seconds" || status=1

    echo "== the same with the onion skin, two moments each way at half"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --animate --onion \
        --shot "$out/m3-onion.png" || status=1
fi

echo "pictures: $out"
exit "$status"
