#!/usr/bin/env bash
# M5's acceptance checks, in one command:
#
#   scripts/check-m5.sh FIXTURES
#
# Builds the release binary and runs the tests. FIXTURES names a folder holding the two
# sample sheets, told by "Blue Mary" and "Brodan" in their file names. With it, a release
# build of the core's tests keeps the frames of each sheet in a project file and reads it
# back, and packs Blue Mary's 815 frames into one atlas whose file cuts them all back. Then,
# with Blue Mary:
#
#   - the command line packs the sheet into one atlas, and two readers that are not ours are
#     asked what was written: ImageMagick how large the atlas is, and jq how many frames the
#     file beside it lists and whether it says the atlas is as large;
#   - the editor keeps a project of the sheet: an animation of the first thirteen slices,
#     painted on, a moment carried, the palette kept to sixteen colours. It opens the project
#     again and holds what was opened against what was kept, setting by setting and pixel by
#     pixel; packs the frames and cuts them back; and holds the window against each moment of
#     the animation as it was opened again;
#   - unzip and Python's zipfile, neither ours, read the project file: every entry whole;
#   - ImageMagick and jq read the atlas the editor packed, as they read the other;
#   - keeps a picture of the window with the project open, to look over.
#
# Nothing may cover the window while it is read back: the compositor sends a covered
# window a frame a second, and a hidden one none. Keep it in front and run again.
#
# The window appears on the screen briefly.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m5.sh FIXTURES, FIXTURES a folder with the sample sheets}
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

echo "== the real sheets' frames kept in a project and read back, and packed into an atlas that cuts them back, in a release build"
cargo test --release -p sprite-core the_sample_ -- --nocapture --test-threads=1 || status=1

# Whether tools that are not ours are there to read what was written.
ours_alone="ImageMagick or jq is not installed: the atlas is held by the core's reading alone"
readers=true
command -v identify >/dev/null && command -v jq >/dev/null || readers=false

# What ImageMagick says of an atlas and jq of the file beside it: whether it is a picture of
# the size the file says, holding as many frames as expected. Nothing read is no pass.
atlas_read() {
    local packed=$1 said=$2 frames=$3 what=$4
    local width height listed said_width said_height
    read -r width height < <(identify -format '%w %h\n' "$packed")
    listed=$(jq '.frames | length' "$said")
    said_width=$(jq '.size[0]' "$said")
    said_height=$(jq '.size[1]' "$said")
    echo "== ImageMagick: $what is ${width:-nothing} x ${height:-nothing}; jq: ${listed:-nothing} frames listed, the file saying it ${said_width:-nothing} x ${said_height:-nothing}"
    if [[ ! "$width" =~ ^[1-9][0-9]*$ || ! "$height" =~ ^[1-9][0-9]*$ || "$listed" != "$frames" || "$width" != "$said_width" || "$height" != "$said_height" ]]; then
        echo "== FAIL"
        status=1
    fi
}

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    # The command line: every frame of the sheet, whole, in an atlas 1024 wide.
    atlas="$out/m5-atlas"
    rm -rf "$atlas"
    echo "== the command line packs Blue Mary into one atlas"
    "$binary" pack "$blue" --out "$atlas" --width 1024 || status=1
    packed=$(find "$atlas" -maxdepth 1 -name '*atlas.png' -print -quit)
    said=$(find "$atlas" -maxdepth 1 -name '*atlas.json' -print -quit)
    if [[ -z "$packed" || -z "$said" ]]; then
        echo "== FAIL: no atlas was written"
        status=1
    elif $readers; then
        atlas_read "$packed" "$said" 815 "the atlas"
    else
        echo "== $ours_alone"
    fi

    # The editor: the project kept, opened again and held against what was kept; its frames
    # packed and cut back; the window held against each moment of the animation opened again.
    kept="$out/m5-blue-mary.sprite"
    packed_dir="$out/m5-packed"
    rm -rf "$kept" "$packed_dir"
    echo "== a project of Blue Mary kept and opened again, its frames packed and cut back, and each moment of its animation held against the window"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --project --colours 16 \
        --save "$kept" --pack "$packed_dir" --shot "$out/m5-project.png" --verify || status=1

    # The project file, read by tools that are not ours: every entry whole, and the entries
    # the animation needs there: thirteen frames of one layer, the sheet and the description.
    if [[ -f "$kept" ]]; then
        if command -v unzip >/dev/null; then
            echo "== unzip reads the project file"
            unzip -t "$kept" | tail -n 1 || true
            unzip -t "$kept" >/dev/null || {
                echo "== FAIL"
                status=1
            }
        fi
        if command -v python3 >/dev/null; then
            # A here-document begins on the line after its own, so what follows a failure is said before it.
            python3 - "$kept" <<'EOF' || status=1
import sys, zipfile

archive = zipfile.ZipFile(sys.argv[1])
damaged = archive.testzip()
assert damaged is None, f"the entry {damaged} is damaged"
names = archive.namelist()
layers = [name for name in names if name.startswith("frame-")]
assert "project.json" in names and "sheet.png" in names, names
assert len(layers) == 13, f"{len(layers)} layers of frames, not 13"
print(f"== Python's zipfile: {len(names)} entries, every one whole; {len(layers)} of them layers of frames")
EOF
        fi
    else
        echo "== FAIL: no project file was written"
        status=1
    fi

    # The atlas the editor packed: thirteen frames, painted on and kept to sixteen colours.
    packed=$(find "$packed_dir" -maxdepth 1 -name '*atlas.png' -print -quit)
    said=$(find "$packed_dir" -maxdepth 1 -name '*atlas.json' -print -quit)
    if [[ -z "$packed" || -z "$said" ]]; then
        echo "== FAIL: the editor wrote no atlas"
        status=1
    elif $readers; then
        atlas_read "$packed" "$said" 13 "the atlas the editor packed"
    fi
fi

echo "pictures: $out"
exit "$status"
