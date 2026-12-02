#!/usr/bin/env bash
# M10's acceptance checks, in one command:
#
#   scripts/check-m10.sh FIXTURES
#
# Builds the release binaries, the editor with the stand-in service built in, and runs the tests, as check-m8.sh
# and check-m9.sh do; then those two, for the generating view and the parts view over an open sheet. FIXTURES
# names a folder holding the sample sheets, told by "Blue Mary" in their file names. Nothing of this needs a
# graphics card, a model, a network or a key: the service and sd-cli are stood in for on this machine.
#
# Then with NO sheet open, from the welcome page, the editor's settings in a folder of their own for the while,
# so that the checks leave nothing in anyone's own:
#
#   - the generating view opens, asks the stand-in for sd-cli for a picture from words alone, and saves it beside
#     the picture of the window; the window is held against the picture, and no frame stands in any document
#     (--generate --shot --verify);
#   - the parts view opens with no picture and is given one as its 「加文件…」 gives it, a sheet of the fixtures;
#     the stand-in for sd-cli is asked for a part of it, a part inside a ring, and to take something away: what
#     comes of the first two is taken as a layer each, one step each, and undone; the window is held against the
#     first candidate (--split --split-picture FIXTURE --shot --verify);
#   - the stand-in for a service inside the program is asked the same, with a key said in the view
#     (--split --split-picture FIXTURE --online --shot --verify).
#
# Nothing may cover the window while it is read back: the compositor sends a covered window a frame a second,
# and a hidden one none. Keep it in front and run again.
#
# The window appears on the screen three times here, five more in the two scripts it calls.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m10.sh FIXTURES, FIXTURES a folder with the sample sheets}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release -p sprite-editor --features sprite-editor/stand-in
cargo build --release -p sprite-gen --bin sd-cli-fake
export SPRITE_SHEET_FIXTURES="$fixtures"
cargo test --workspace

binary=target/release/sprite-editor
# The editor's settings in a folder of their own: nothing said here is among anyone's own.
settings="$out/m10-settings"
rm -rf "$settings"
through_xwayland=(env -u WAYLAND_DISPLAY "DISPLAY=${DISPLAY:-:0}" "RUST_LOG=${RUST_LOG:-warn}" "SPRITE_EDITOR_CONFIG_DIR=$settings")
# A run that neither finishes nor fails on its own is stopped after this many seconds.
timeout=${RUN_TIMEOUT:-600}
status=0

# The first file in the fixtures whose name holds this, if there is one.
sheet_in() {
    find "$fixtures" -maxdepth 1 -type f -iname "*$1*" -print -quit
}
blue=$(sheet_in "Blue Mary")

# Whether a log holds `want` lines matching the pattern; said either way. The phrase is a pattern grep -E reads.
said() {
    local log=$1 phrase=$2 want=$3 found
    found=$(grep -c -E -e "$phrase" "$log" || true)
    if [[ "$found" == "$want" ]]; then
        echo "== said $want times: $phrase"
    else
        echo "== FAIL: said $found times, not $want: $phrase"
        status=1
    fi
}

# Whether a log holds anything shaped like a key: it must hold none.
no_key_in() {
    if grep -q -E -e 'sk-[A-Za-z0-9_-]{16,}' "$1"; then
        echo "== FAIL: a key is in $1"
        status=1
    fi
}

# The lines the checks say of themselves, indented, so that they stand apart from the script's own.
lines_of() {
    grep -E '^(split|verify|shot|generate):' "$1" | sed 's/^/   /'
}

echo "== from the welcome page, no sheet open: the generating view asks the stand-in for sd-cli for a picture from words alone, saves it, and the window is held against it"
log="$out/m10-generate.log"
timeout "$timeout" "${through_xwayland[@]}" "$binary" --generate \
    --shot "$out/m10-generate.png" --verify > "$log" 2>&1 || status=1
lines_of "$log"
said "$log" 'generate: asked the stand-in beside the editor for a picture [0-9]+ x [0-9]+ from the seed 7' 1
said "$log" "generate: the picture saved to .*-saved\.png, with the picture's pixels to the byte" 1
said "$log" 'generate: 0 frame\(s\) stand, as before: nothing went into the document' 1
said "$log" '^verify: .*: PASS$' 1
said "$log" '^generate: PASS$' 1

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    # The picture the parts view is given: the first slice of that sheet, cut by the command line, as a picture
    # small enough to be whole on the screen at a whole scale; the sheet itself is too large to be held against.
    slices="$out/m10-slices"
    rm -rf "$slices"
    log="$out/m10-slice.log"
    if SPRITE_EDITOR_CONFIG_DIR="$settings" "$binary" slice "$blue" --out "$slices" > "$log" 2>&1; then
        echo "== the sheet cut by the command line into $(find "$slices" -maxdepth 1 -type f -iname '*.png' | wc -l) pictures"
    else
        echo "== FAIL: the sheet was not cut; see $log"
        status=1
    fi
    # `sed` and not `head`: head goes once it has the first line, sort is left writing into a shut pipe and dies
    # of SIGPIPE, and pipefail calls the step failed, nine times in ten.
    picture=$(find "$slices" -maxdepth 1 -type f -iname '*.png' | sort | sed -n '1p')
    if [[ -z "$picture" ]]; then
        echo "== FAIL: no picture was cut out of the sheet"
        status=1
    else
    echo "== from the welcome page, no sheet open: the parts view is given a picture of its own; the stand-in for sd-cli is asked for a part, a part inside a ring, an erasing; taken, undone, and the window held against the first"
    log="$out/m10-stand-in.log"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" --split --split-picture "$picture" \
        --shot "$out/m10-stand-in.png" --verify > "$log" 2>&1 || status=1
    lines_of "$log"
    said "$log" 'split: asked the stand-in beside the editor over the parts view for a part of a frame [0-9]+ x [0-9]+, called "her hair"' 1
    said "$log" 'split: 1 candidate came, [0-9]+ x [0-9]+, to be called "her hair"; it shows [0-9]+ of [0-9]+ pixels' 1
    said "$log" 'split: taken: 1 layer\(s\) before, 2 after, the top called "her hair"' 1
    said "$log" "split: taken: the ring's part as a layer; 3 layers stand" 1
    said "$log" 'split: two steps back, 1 layer stands, the source alone' 1
    said "$log" '^verify: .*: PASS$' 1
    said "$log" '^split: PASS$' 1

    echo "== from the welcome page, no sheet open: a service stood in for, the parts view asks Seedream 5.5 with a key said in the view for a part, a part inside a ring, the picture's layers"
    log="$out/m10-online.log"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" --split --split-picture "$picture" --online \
        --shot "$out/m10-online.png" --verify > "$log" 2>&1 || status=1
    lines_of "$log"
    said "$log" 'split: asked Seedream 5.5 of the stand-in service' 1
    said "$log" 'and it comes back the size of the frame: true; it shows [0-9]+ of [0-9]+ pixels' 1
    said "$log" "split: the ring is in the picture the service was shown: [0-9]+ pixel\(s\) of red" 1
    said "$log" 'split: taken: the layers: \["", "her hair", "her hair", "the body as a base", "the head", "the staff"\]; the split asked for: true' 1
    said "$log" 'split: three steps back, 1 layer stands, the source alone' 1
    said "$log" '^verify: .*: PASS$' 1
    said "$log" '^split: PASS$' 1
    no_key_in "$log"
    fi
fi

echo "== over an open sheet, as M8 and M9 checked them: scripts/check-m8.sh, then scripts/check-m9.sh"
scripts/check-m8.sh "$fixtures" || status=1
scripts/check-m9.sh "$fixtures" || status=1

if (( status == 0 )); then
    echo "== check-m10: PASS"
else
    echo "== check-m10: FAIL"
fi
exit "$status"
