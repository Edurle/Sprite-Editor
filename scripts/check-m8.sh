#!/usr/bin/env bash
# M8's acceptance checks, in one command:
#
#   scripts/check-m8.sh FIXTURES [SD-CLI MODEL] [ONLINE]
#
# Builds the release binaries, the editor with the stand-in service built in, and runs the tests. FIXTURES names
# a folder holding the sample sheets, told by "Blue Mary" in their file names. Nothing of this needs a graphics
# card, a model, a network or a key: the services are stood in for on this machine.
#
# Then, with Blue Mary, the editor's settings in a folder of their own for the while, so that the checks leave
# nothing in anyone's own:
#
#   - the generating view asks Seedream 5.5 for a picture, with a key said in the view, and the stand-in for the
#     service inside the program answers: what came is kept beside the picture of the window and saved as the
#     view saves it, and the window is held against the picture (--generate --online --shot --verify);
#   - the key said is found kept in that folder, for its owner alone to read, and in the settings nowhere;
#   - the same picture asked of the stand-in for sd-cli as in M7 (--generate --shot --verify), to say that path
#     is as it was;
#   - with SD-CLI and MODEL, M7's check with the real model, as it was;
#   - with ONLINE, the real services are asked, and it costs a little: the keys have to be in the environment
#     (BAILIAN_API_KEY, ARK_API_KEY, MINIMAX_API_KEY); what was asked of each and how long it took is said.
#
# Nothing may cover the window while it is read back: the compositor sends a covered window a frame a second,
# and a hidden one none. Keep it in front and run again.
#
# The window appears on the screen twice, more with a real model.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m8.sh FIXTURES [SD-CLI MODEL] [ONLINE], FIXTURES a folder with the sample sheets}
cli=${2:-}
model=${3:-}
online=${4:-}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release -p sprite-editor --features sprite-editor/stand-in
cargo build --release -p sprite-gen --bin sd-cli-fake
export SPRITE_SHEET_FIXTURES="$fixtures"
cargo test --workspace

binary=target/release/sprite-editor
# The editor's settings in a folder of their own: nothing said here is among anyone's own.
settings="$out/m8-settings"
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

# Whether the log of a run says `want` lines holding the phrase; said either way. The phrase is a pattern
# grep -E reads.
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

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    echo "== a service stood in for: the view asks Seedream 5.5 with a key said in the view; what came kept and saved, and the window held against it"
    log="$out/m8-online.log"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --generate --online \
        --shot "$out/m8-online.png" --verify > "$log" 2>&1 || status=1
    grep -E '^(online|verify|shot):' "$log" | sed 's/^/   /'
    said "$log" "online: asked Seedream 5.5 of the stand-in service" 1
    # What the service was asked, as the check says it of a run that went as it should, the whole line.
    said "$log" 'online: the service was asked 2 time\(s\), the size sent 960x960, the key in the header alone: true; the picture fetched 1 time\(s\)' 1
    said "$log" '^verify: .*: PASS$' 1
    said "$log" '^online: the picture saved to .*, with the picture.s pixels to the byte$' 1
    said "$log" '^online: 0 frame\(s\) stand, as before: nothing went into the document$' 1
    said "$log" '^online: PASS$' 1
    no_key_in "$log"

    echo "== the key said in the view is kept for its owner alone, and is in the settings nowhere"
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

    echo "== the stand-in for sd-cli asked for a picture from the generating view, as in M7; what came kept and saved, nothing made a frame"
    log="$out/m8-stand-in.log"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --generate \
        --shot "$out/m8-stand-in.png" --verify > "$log" 2>&1 || status=1
    grep -E '^(generate|verify|shot):' "$log" | sed 's/^/   /'
    said "$log" '^generate: PASS$' 1
    said "$log" '^generate: the picture saved to .*, with the picture.s pixels to the byte$' 1
    said "$log" '^generate: 0 frame\(s\) stand, as before: nothing went into the document$' 1
    if grep -q -F -e 'not held against the window' "$log"; then
        echo "== the picture is not whole on the screen at a whole scale: the window is not held against it, as said"
    else
        said "$log" '^verify: .*: PASS$' 1
    fi

    if [[ -n "$cli" && -n "$model" ]]; then
        echo "== M7's check with the real model, as it was"
        scripts/check-m7.sh "$fixtures" "$cli" "$model" || status=1
    fi
fi

if [[ "$online" == "ONLINE" ]]; then
    echo "== the real services asked, each a few mao; the keys in the environment"
    log="$out/m8-online-tests.log"
    if SPRITE_AI_ONLINE=1 cargo test --release -p sprite-ai --test online -- --nocapture --test-threads=1 > "$log" 2>&1; then
        grep -E 'online:|test result' "$log" | sed 's/^/   /'
    else
        echo "== FAIL: the real services did not answer as they were asked"
        grep -E 'online:|test result|panicked|FAILED' "$log" | sed 's/^/   /'
        status=1
    fi
    no_key_in "$log"
else
    echo "== no ONLINE given: the real services are not asked, and their tests ran nothing"
    cargo test --release -p sprite-ai --test online -- --nocapture | grep -E 'online:|test result' | sed 's/^/   /'
fi

if (( status == 0 )); then
    echo "== check-m8: PASS"
else
    echo "== check-m8: FAIL"
fi
exit "$status"
