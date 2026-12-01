#!/usr/bin/env bash
# M9's acceptance checks, in one command:
#
#   scripts/check-m9.sh FIXTURES [SD-CLI MODEL PICTURE CASE]
#
# Builds the release binaries, the editor with the stand-in service built in, and runs the tests. FIXTURES names
# a folder holding the sample sheets, told by "Blue Mary" in their file names. Nothing of this needs a graphics
# card, a model, a network or a key: the service and sd-cli are stood in for on this machine.
#
# Then, with Blue Mary, the editor's settings in a folder of their own for the while, so that the checks leave
# nothing in anyone's own, the parts view given the first slice as its picture:
#
#   - the stand-in for sd-cli is asked for a part of the frame, a part inside a ring, and to take something
#     away from the frame: what comes of the first two is taken as a layer each, one step each, and undone; the
#     window is held against the first candidate (--split --shot --verify);
#   - the stand-in for a service inside the program is asked, with a key said in the view: a part kept, a part
#     inside a ring shown to the service in red, the frame split into layers the base lowest, and an asking
#     stopped while the service holds its answer, the view free within a second (--split --online --shot --verify);
#   - the key said is found kept in that folder, for its owner alone to read, and in the settings nowhere;
#   - an sd-cli that is not there fails the check, and says so in its own words, with an exit that is not 0;
#   - with SD-CLI, MODEL, PICTURE and CASE, the parts view asks the real model for what CASE says of PICTURE: a
#     part kept, a part inside a ring and the taking away of that part, taken and undone as above; the window is
#     held against what came only when the picture is whole on the screen at a whole scale (--split --gen-cli
#     --gen-models --split-case). CASE is a file saying `thing`, `remove`, `ring` and `ringed`, as
#     scripts/split-case-experience.json does for the picture of the experience record. What a model makes of a
#     picture is the model's: a candidate that shows nothing fails the check, and is said so.
#
# Nothing may cover the window while it is read back: the compositor sends a covered window a frame a second,
# and a hidden one none. Keep it in front and run again.
#
# The window appears on the screen three times, four with a real model.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m9.sh FIXTURES [SD-CLI MODEL PICTURE CASE], FIXTURES a folder with the sample sheets}
cli=${2:-}
model=${3:-}
picture=${4:-}
case_file=${5:-}
if [[ ( -n "$cli" || -n "$model" || -n "$picture" || -n "$case_file" ) && ( -z "$cli" || -z "$model" || -z "$picture" || -z "$case_file" ) ]]; then
    echo "== usage: with a real model give all four: SD-CLI MODEL PICTURE CASE"
    exit 2
fi
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release -p sprite-editor --features sprite-editor/stand-in
cargo build --release -p sprite-gen --bin sd-cli-fake
export SPRITE_SHEET_FIXTURES="$fixtures"
cargo test --workspace

binary=target/release/sprite-editor
# The editor's settings in a folder of their own: nothing said here is among anyone's own.
settings="$out/m9-settings"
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
    grep -E '^(split|verify|shot):' "$1" | sed 's/^/   /'
}

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    echo "== the stand-in for sd-cli: a part kept, a part inside a ring, an erasing, over the parts view; taken, undone, and the window held against the first"
    log="$out/m9-stand-in.log"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --split \
        --shot "$out/m9-stand-in.png" --verify > "$log" 2>&1 || status=1
    lines_of "$log"
    said "$log" 'split: asked the stand-in beside the editor over the parts view for a part of a frame [0-9]+ x [0-9]+, called "her hair"' 1
    said "$log" 'split: 1 candidate came, [0-9]+ x [0-9]+, to be called "her hair"; it shows [0-9]+ of [0-9]+ pixels' 1
    said "$log" 'split: taken: 1 layer\(s\) before, 2 after, the top called "her hair"' 1
    said "$log" 'split: the parts would be written as \["01-her hair.png"\]' 1
    said "$log" "split: taken: the ring's part as a layer; 3 layers stand" 1
    said "$log" 'split: taken: the picture to cut from next is what came, 3 layers stand' 1
    said "$log" 'split: two steps back, 1 layer stands, the source alone' 1
    said "$log" '^verify: .*: PASS$' 1
    said "$log" '^split: PASS$' 1

    echo "== a service stood in for: the parts view asks Seedream 5.5 with a key said in the view for a part, a part inside a ring, the frame's layers; an asking stopped while the service holds its answer"
    log="$out/m9-online.log"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --split --online \
        --shot "$out/m9-online.png" --verify > "$log" 2>&1 || status=1
    lines_of "$log"
    said "$log" 'split: asked Seedream 5.5 of the stand-in service' 1
    # The frame of the first slice is 80 x 96: too few pixels for the service, and it goes out eleven times larger.
    said "$log" 'the size sent 880x1056, and it comes back the size of the frame: true; it shows [0-9]+ of [0-9]+ pixels' 1
    said "$log" "split: the ring is in the picture the service was shown: [0-9]+ pixel\(s\) of red" 1
    said "$log" 'split: taken: the layers: \["", "her hair", "her hair", "the body as a base", "the head", "the staff"\]; the split asked for: true' 1
    # Free within a second: three figures of milliseconds at most.
    said "$log" 'split: stopped while the service held its answer: the view free in [0-9]{1,3} ms, and it said "Stopped waiting\.' 1
    said "$log" 'split: the service was asked 4 time\(s\) with the key in the header alone, and 5 picture\(s\) fetched with none' 1
    said "$log" 'split: three steps back, 1 layer stands, the source alone' 1
    said "$log" '^verify: .*: PASS$' 1
    said "$log" '^split: PASS$' 1
    no_key_in "$log"

    echo "== the key said in the parts view is kept for its owner alone, and is in the settings nowhere"
    # A here-document begins on the line after its own, so what follows a failure is said before.
    python3 -I - "$settings" <<'KEYS' || status=1
import json, os, stat, sys

# The key the check says in the view, made up, and short of what a key looks like: nothing shaped like a key is
# in the script or in any log.
folder, said = sys.argv[1], "sk-check-key"
path = os.path.join(folder, "keys.json")
kept = json.load(open(path))
assert sorted(kept) == ["volcengine"], f"the keys kept are of {sorted(kept)}, and one service was asked"
assert kept["volcengine"] == said, "the key kept is not the key the check said"
rights = stat.S_IMODE(os.stat(path).st_mode)
assert rights == 0o600, f"keys.json is {oct(rights)}, and for its owner alone it is wanted"
settings = open(os.path.join(folder, "settings.json")).read()
assert said not in settings, "the key is in the settings"
assert not os.path.exists(os.path.join(folder, "models.json")), "a models file was written, and the check keeps none"
print("== keys.json keeps the key of volcengine alone, 0600; the settings hold none of it, and no models file was written")
KEYS

    echo "== an sd-cli that is not there: the check fails, says so in sd-cli's own words, and exits with 1"
    log="$out/m9-missing.log"
    code=0
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --split --gen-cli /nonexistent/sd-cli > "$log" 2>&1 || code=$?
    lines_of "$log"
    if [[ "$code" == 1 ]]; then
        echo "== exit 1"
    else
        echo "== FAIL: the exit is $code, and 1 it should be"
        status=1
    fi
    said "$log" '^split: FAIL: could not start /nonexistent/sd-cli: No such file or directory' 1
    said "$log" '^split: PASS$' 0

    if [[ -n "$cli" && -n "$model" ]]; then
        echo "== the real model on $(basename "$picture"), asked for what $(basename "$case_file") says: a part kept, a part inside a ring, the part taken away, over the parts view; taken and undone"
        log="$out/m9-real.log"
        timeout "$timeout" "${through_xwayland[@]}" "$binary" "$picture" --split \
            --gen-cli "$cli" --gen-models "$model" --split-case "$case_file" \
            --shot "$out/m9-real.png" --verify > "$log" 2>&1 || status=1
        lines_of "$log"
        said "$log" '^split: taken: 1 layer\(s\) before, 2 after, the top called ".*"$' 1
        said "$log" '^split: PASS$' 1
        if grep -q -F -e 'not held against the window' "$log"; then
            echo "== the frame is not whole on the screen at a whole scale: the window is not held against it, as said"
        else
            said "$log" '^verify: .*: PASS$' 1
        fi
        no_key_in "$log"
    fi
fi

if (( status == 0 )); then
    echo "== check-m9: PASS"
else
    echo "== check-m9: FAIL"
fi
exit "$status"
