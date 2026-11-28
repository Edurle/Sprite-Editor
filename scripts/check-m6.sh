#!/usr/bin/env bash
# M6's acceptance checks, in one command:
#
#   scripts/check-m6.sh FIXTURES
#
# Builds the release binary and runs the tests. FIXTURES names a folder holding the two
# sample sheets, told by "Blue Mary" and "Brodan" in their file names. With it, a release
# build of the core's tests keeps the frames of each sheet in a project file and reads it
# back. Then, with Blue Mary, the editor's settings in a folder of their own for the
# while, so that the checks leave nothing in anyone's own:
#
#   - the editor keeps a project of the sheet as it stood showing its animation at the
#     third moment with the onion skin on, opens the project again and holds what was
#     opened against what was kept, setting by setting and pixel by pixel; finds the
#     window showing, by itself, what was kept showing; and holds it against each moment
#     of the animation as it was opened again;
#   - Python's zipfile, which is not ours, reads the project file: every entry whole, and
#     what the project was kept showing written in it as it stood;
#   - a slice is moved and the window is asked to close: whether to save first is asked,
#     the window stays for the answer, and a picture of the question is kept, in which the
#     window has to stand dimmed under the question's scrim; the question is then put
#     away without an answer, and nothing goes anywhere;
#   - xprop, which is not ours either, reads the window's title while the editor runs:
#     the file's name once the file is open, and a star behind it once anything in it
#     stands otherwise than saved;
#   - a window asked for at one size is written into the settings at that size, and the
#     window opens at it the next time with no size asked for.
#
# Nothing may cover the window while it is read back: the compositor sends a covered
# window a frame a second, and a hidden one none. Keep it in front and run again.
#
# The window appears on the screen several times.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m6.sh FIXTURES, FIXTURES a folder with the sample sheets}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release
export SPRITE_SHEET_FIXTURES="$fixtures"
cargo test --workspace

binary=target/release/sprite-editor
# The editor's settings in a folder of their own: the sheets opened here are not among the files anyone
# opened last, and the size asked of the window below is not the size their window opens at.
settings="$out/m6-settings"
rm -rf "$settings"
through_xwayland=(env -u WAYLAND_DISPLAY "DISPLAY=${DISPLAY:-:0}" "RUST_LOG=${RUST_LOG:-warn}" "SPRITE_EDITOR_CONFIG_DIR=$settings")
# A run that neither finishes nor fails on its own is stopped after this many seconds.
timeout=${RUN_TIMEOUT:-120}
status=0

# The first file in the fixtures whose name holds this, if there is one.
sheet_in() {
    find "$fixtures" -maxdepth 1 -type f -iname "*$1*" -print -quit
}
blue=$(sheet_in "Blue Mary")

# Runs the editor with the arguments, reading the titles its window goes by meanwhile into the file named
# first, one to a line. xprop reads each from the window of the editor's own process, so a window of an
# editor someone has open of their own is left out. The editor's status is returned.
titled_run() {
    local file=$1
    shift
    : > "$file"
    "${through_xwayland[@]}" "$binary" "$@" &
    local editor=$! window='' last=none started=$SECONDS title candidate
    while kill -0 "$editor" 2>/dev/null; do
        if [[ -z "$window" ]]; then
            for candidate in $(xprop -root _NET_CLIENT_LIST 2>/dev/null | grep -o '0x[0-9a-f]*'); do
                if [[ "$(xprop -id "$candidate" _NET_WM_PID 2>/dev/null | grep -o '[0-9]*$')" == "$editor" ]]; then
                    window=$candidate
                    break
                fi
            done
        fi
        if [[ -n "$window" ]]; then
            # A line of the property's own form, and nothing else: the window may be gone by the time it is
            # read, and what xprop says of that is no title.
            title=$(xprop -id "$window" _NET_WM_NAME 2>/dev/null | sed -n 's/^_NET_WM_NAME([^)]*) = "\(.*\)"$/\1/p')
            if [[ -n "$title" && "$title" != "$last" ]]; then
                last=$title
                printf '%s\n' "$title" >> "$file"
            fi
        fi
        # Stopped as the other runs are, when it neither finishes nor fails on its own.
        if (( SECONDS - started > timeout )); then
            kill "$editor" 2>/dev/null
            wait "$editor" 2>/dev/null
            echo "titled run: stopped after ${timeout} s"
            return 1
        fi
        sleep 0.02
    done
    wait "$editor"
}

# Whether the window went by this title.
went_by() {
    grep -F -x -e "$2" "$1" >/dev/null
}

echo "== the real sheets' frames kept in a project and read back, in a release build"
cargo test --release -p sprite-core the_sample_ -- --nocapture --test-threads=1 || status=1

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    # The project kept as its animation stood at the third moment with the skin on, opened again, and the
    # window held against each moment of the animation opened again.
    kept="$out/m6-blue-mary.sprite"
    rm -f "$kept"
    echo "== a project of Blue Mary kept showing its animation at the third moment with the skin on, opened again showing the same by itself, and each moment of it held against the window"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --project --colours 16 \
        --save "$kept" --shot "$out/m6-project.png" --verify || status=1

    # The project file, read by a tool that is not ours: every entry whole, and what it was kept showing.
    if [[ ! -f "$kept" ]]; then
        echo "== FAIL: no project file was written"
        status=1
    elif command -v python3 >/dev/null; then
        echo "== Python's zipfile reads the project file"
        # A here-document begins on the line after its own, so what follows a failure is said before.
        python3 -I - "$kept" <<'EOF' || status=1
import sys, zipfile, json

archive = zipfile.ZipFile(sys.argv[1])
damaged = archive.testzip()
assert damaged is None, f"the entry {damaged} is damaged"
names = archive.namelist()
assert "project.json" in names and "sheet.png" in names, names
layers = [name for name in names if name.startswith("frame-")]
assert len(layers) == 13, f"{len(layers)} layers of frames, not 13"
print(f"== Python's zipfile: {len(names)} entries, every one whole; {len(layers)} of them layers of frames")

# What the window showed when the project was kept: its animation at the third moment, the skin on.
view = json.loads(archive.read("project.json"))["view"]
print(f"== the view it was kept showing: {json.dumps(view)}")
for key, value in {"show": "animation", "animation": 0, "moment": 2, "list": "animations"}.items():
    assert view.get(key) == value, f"the view's {key} is {view.get(key)!r}, not {value!r}"
assert view["skin"]["on"] is True, "the view was kept with the skin off"
EOF
    else
        echo "== Python is not installed: the project file is held by the core's reading alone"
    fi

    # The window's title: the file's name, and a star once a slice is moved and nothing is saved.
    name=$(basename "$blue")
    titles="$out/m6-titles.txt"
    if command -v xprop >/dev/null; then
        # The editor speaks Chinese when the first of the locale variables set says zh, English otherwise.
        case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in
            zh*) app="精灵图编辑器" ;;
            *) app="Sprite Editor" ;;
        esac

        echo "== the window's title while the sheet is open and nothing stands otherwise than saved, read by xprop"
        titled_run "$titles" "$blue" --scale 4 --shot "$out/m6-sheet.png" || status=1
        sed 's/^/   /' "$titles"
        if went_by "$titles" "$name — $app" && ! went_by "$titles" "$name* — $app"; then
            echo "== xprop: the window is named by its file, and by no star"
        else
            echo "== FAIL: the window did not go by \"$name — $app\" alone"
            status=1
        fi

        echo "== a slice moved and the window asked to close: asked whether to save first, and the picture of the question"
        titled_run "$titles" "$blue" --scale 4 --ask --shot "$out/m6-question.png" || status=1
        sed 's/^/   /' "$titles"
        if went_by "$titles" "$name* — $app"; then
            echo "== xprop: the window is named by its file with a star behind it"
        else
            echo "== FAIL: the window did not go by \"$name* — $app\""
            status=1
        fi
    else
        echo "== xprop is not installed: the title is held by the window tests alone"
        echo "== a slice moved and the window asked to close: asked whether to save first, and the picture of the question"
        timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --scale 4 --ask \
            --shot "$out/m6-question.png" || status=1
    fi

    # The window's size: asked for once, kept in the settings, and opened at again with none asked for.
    size=1100x700
    echo "== a window asked for at $size: kept in the settings, and opened at it again with no size asked for"
    first=$(timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --size "$size" \
        --shot "$out/m6-sized.png" | grep -o '^shot: [0-9]*x[0-9]*') || status=1
    again=$(timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" \
        --shot "$out/m6-sized-again.png" | grep -o '^shot: [0-9]*x[0-9]*') || status=1
    echo "== the window's picture as it was asked: ${first:-nothing read}; opened again with no size asked for: ${again:-nothing read}"
    if [[ -n "$first" && "$first" == "$again" ]]; then
        echo "== the window opened again as large as it was asked for"
    else
        echo "== FAIL: the window did not open again as large as it was asked for"
        status=1
    fi
    if [[ ! -f "$settings/settings.json" ]]; then
        echo "== FAIL: no settings were written"
        status=1
    elif command -v python3 >/dev/null; then
        python3 -I - "$settings/settings.json" "$size" <<'EOF' || status=1
import json, sys

settings = json.load(open(sys.argv[1]))
width, height = (float(side) for side in sys.argv[2].split("x"))
window, left, right = (settings.get(key) for key in ("window", "left", "right"))
print(f"== the settings as written: window {window}, left {left}, right {right}")
assert window == [width, height], f"the window is kept as {window}, not {width} x {height}"
for side, column in (("left", left), ("right", right)):
    assert column == {"open": True, "width": 280.0}, f"the {side} column is kept as {column}, open and 280 wide"
EOF
    fi
fi

echo "pictures: $out"
exit "$status"
