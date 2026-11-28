#!/usr/bin/env bash
# M1's acceptance checks, in one command:
#
#   scripts/check-m1.sh [FIXTURES] [SECONDS]
#
# Builds the release binary and runs the tests. FIXTURES names a folder holding the two
# sample sheets, told by "Blue Mary" and "Brodan" in their file names. With it, the tests
# cut the real sheets too, the time a cut takes is printed, and the `slice` subcommand cuts
# both into a scratch folder, where the frames are counted. Then the window is read back
# through XWayland at two magnifications and compared with the sheet pixel by pixel, as
# scripts/check-m0.sh does; the slices are drawn over the sheet in the editor, and hidden
# again for the comparison. Pictures with them drawn are kept to look over. Last, the
# larger sheet is panned for SECONDS (5 by default) with every slice on screen, and the
# frame times reported. Nothing may cover the window while it pans: the compositor sends a
# covered window one frame a second, and the report warns when frames took that long.
#
# The window appears on the screen briefly, several times.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:-}
seconds=${2:-5}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release
if [[ -n "$fixtures" ]]; then
    export SPRITE_SHEET_FIXTURES="$fixtures"
fi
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

if [[ -n "$fixtures" ]]; then
    brodan=$(sheet_in Brodan)
    blue=$(sheet_in "Blue Mary")
    echo "== the real sheets, in a release build"
    cargo test --release -p sprite-core samples -- --nocapture --test-threads=1 || status=1

    for pair in "$brodan:33" "$blue:815"; do
        sheet=${pair%:*}
        want=${pair##*:}
        if [[ -z "$sheet" ]]; then
            echo "== slice: no sheet found for this one"
            status=1
            continue
        fi
        frames="$out/frames/$(basename "$sheet" | tr ' ' _)"
        rm -rf "$frames"
        echo "== slice $(basename "$sheet")"
        "$binary" slice "$sheet" --out "$frames"
        # The folder's own name ends in .png too, so only files are counted.
        got=$(find "$frames" -type f -name '*.png' | wc -l)
        if [[ "$got" == "$want" ]]; then
            echo "   $got frames, as expected"
        else
            echo "   FAIL: $got frames, expected $want"
            status=1
        fi
    done
fi

if [[ -n "${brodan:-}" ]]; then
    for scale in 1 16; do
        echo "== screenshot check at $scale x, the sheet as it is"
        timeout "$timeout" "${through_xwayland[@]}" "$binary" "$brodan" --scale "$scale" \
            --shot "$out/m1-sheet-$scale.png" --verify || status=1
    done

    echo "== pictures with the slices drawn"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$brodan" --scale 4 \
        --shot "$out/m1-slices-4.png" || status=1
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$brodan" \
        --shot "$out/m1-slices-fit.png" || status=1
fi

if [[ -n "${blue:-}" ]]; then
    echo "== pan for $seconds s with every slice on screen"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --perf "$seconds" || status=1
fi

echo "pictures and frames: $out"
exit "$status"
