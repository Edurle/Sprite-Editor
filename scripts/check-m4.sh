#!/usr/bin/env bash
# M4's acceptance checks, in one command:
#
#   scripts/check-m4.sh FIXTURES
#
# Builds the release binary and runs the tests. FIXTURES names a folder holding the two
# sample sheets, told by "Blue Mary" and "Brodan" in their file names. With it, a release
# build of the core's tests finds the palette of each sheet and holds it against what its
# slices show, whole and kept to fewer colours, writes every picture of both sheets in
# sixteen colours and reads them back, and times the batch operations on frames of the
# sheets. Then, with Blue Mary:
#
#   - the command line cuts the sheet in sixteen colours, and ImageMagick, which is not
#     ours, is asked of every picture whether it is an indexed PNG with no larger palette;
#   - the editor takes the sheet's palette, keeps it to sixteen colours and shows a frame
#     of the first slice in the indexed mode: writes the frame as an indexed PNG and reads
#     it back; previews a batch operation over the frame, does it, and takes it back,
#     holding the window against the preview, the frame done and the frame taken back,
#     pixel for pixel where it is opaque;
#   - keeps a picture of the window with the operation previewed, to look over.
#
# Nothing may cover the window while it is read back: the compositor sends a covered
# window a frame a second, and a hidden one none. Keep it in front and run again.
#
# The window appears on the screen briefly.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m4.sh FIXTURES, FIXTURES a folder with the sample sheets}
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

echo "== the real sheets' palettes, whole and kept to fewer colours, their pictures written indexed, and the batch operations on their frames, in a release build"
cargo test --release -p sprite-core the_sample_ -- --nocapture --test-threads=1 || status=1

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    colours="$out/m4-colours"
    rm -rf "$colours"
    echo "== the command line cuts Blue Mary in sixteen colours"
    "$binary" slice "$blue" --out "$colours" --colours 16 || status=1

    if command -v identify >/dev/null; then
        # ImageMagick's own reading of every picture: the colour type from the header, 3 for
        # an indexed PNG, and how many places its palette has. Sixteen colours, and one place
        # more for the pixels that show nothing.
        identify -format '%[png:IHDR.color_type] %[png:PLTE.number_colors]\n' "$colours"/*.png > "$out/m4-reading.txt"
        # The colour type may come with its name behind it, as "3 (Indexed)" does here: the places of the
        # palette are the last word of a line. Nothing read is no pass.
        awk '
            { pictures++; if ($1 != 3) other++; if ($NF + 0 > most) most = $NF + 0 }
            END {
                printf "== ImageMagick: %d pictures, %d not indexed, the largest palette %d places\n", pictures, other, most
                exit !(pictures > 0 && other == 0 && most >= 1 && most <= 17)
            }' "$out/m4-reading.txt" || {
            echo "== FAIL"
            status=1
        }
    else
        echo "== ImageMagick is not installed: the pictures are held by the core's reading alone"
    fi

    echo "== a palette kept to sixteen colours: the frame's indexed PNG read back, and a batch operation previewed, done and taken back, each held against the window"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --palette --colours 16 \
        --png "$out/m4-indexed.png" --shot "$out/m4-palette.png" --verify || status=1
fi

echo "pictures: $out"
exit "$status"
