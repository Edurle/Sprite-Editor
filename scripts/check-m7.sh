#!/usr/bin/env bash
# M7's acceptance checks, in one command:
#
#   scripts/check-m7.sh FIXTURES [SD-CLI MODEL]
#
# Builds the release binaries and runs the tests. FIXTURES names a folder holding the sample
# sheets, told by "Blue Mary" in their file names. SD-CLI is sd-cli, of stable-diffusion.cpp,
# and MODEL a file saying a model as the editor's settings do, as JSON. With both the real
# model is asked for a picture; without them the stand-in beside the editor, sd-cli-fake, is
# asked, and the tests that need the real one say that they ran nothing.
#
# Then, with Blue Mary, the editor's settings in a folder of their own for the while, so that
# the checks leave nothing in anyone's own:
#
#   - the stand-in is asked for a picture from the generating view, from the seed 7: what came
#     is kept beside the picture of the window and saved as the view saves it, and the window is
#     held against the picture, with the view on show;
#   - what is not there fails for its own reason: an sd-cli that is not there, and a file of a
#     model that is not there, each said so by the check;
#   - with SD-CLI and MODEL, the real model is asked the same way, and the record inside the
#     picture is read by sd-cli itself, which is not ours: the seed is 7, the prompt is "a blue
#     slime", and the files are the model's;
#   - with SD-CLI and MODEL, the settings name where sd-cli is and the model's files;
#   - with SD-CLI and MODEL, sprite-gen is tried against the real one: the same picture asked
#     for twice comes out the same to the byte, a stop is answered within two seconds, a model
#     that is not there is said by sd-cli, and the version is the commit tried against.
#
# Nothing may cover the window while it is read back: the compositor sends a covered
# window a frame a second, and a hidden one none. Keep it in front and run again. A real model
# holds the graphics card for half a minute at a time.
#
# The window appears on the screen twice, or three times with a real model.
set -euo pipefail

cd "$(dirname "$0")/.."

fixtures=${1:?usage: scripts/check-m7.sh FIXTURES [SD-CLI MODEL], FIXTURES a folder with the sample sheets}
cli=${2:-}
model=${3:-}
out=${TMPDIR:-/tmp}/sprite-editor-check
mkdir -p "$out"

cargo build --release
export SPRITE_SHEET_FIXTURES="$fixtures"
cargo test --workspace

binary=target/release/sprite-editor
# The editor's settings in a folder of their own: nothing opened here is among the files anyone
# opened last, and where sd-cli is stays the user's own to say.
settings="$out/m7-settings"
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

# Whether the log of a run says `1` lines holding the phrase: said either way. The phrase is a pattern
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

if [[ -z "$blue" ]]; then
    echo "== no sheet found with Blue Mary in its name"
    status=1
else
    log="$out/m7-stand-in.log"
    echo "== the stand-in asked for a picture from the generating view; what came kept and saved, nothing made a frame, and the window held against it"
    timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --generate \
        --shot "$out/m7-stand-in.png" --verify > "$log" 2>&1 || status=1
    grep -E '^(generate|verify|shot):' "$log" | sed 's/^/   /'
    said "$log" "generate: asked the stand-in beside the editor" 1
    # The hold ends its line with PASS; anything else there, FAIL included, is not counted.
    said "$log" '^verify: .*: PASS$' 1
    said "$log" '^generate: the picture saved to .*, with the picture.s pixels to the byte$' 1
    said "$log" '^generate: PASS$' 1

    echo "== an sd-cli that is not there: failed, and said so"
    log="$out/m7-not-there.log"
    if timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --generate \
        --gen-cli "$out/there-is-no-sd-cli" > "$log" 2>&1; then
        echo "== FAIL: an sd-cli that is not there passed"
        status=1
    fi
    grep -E '^generate:' "$log" | sed 's/^/   /'
    said "$log" "generate: FAIL: could not start" 1

    echo "== a file of a model that is not there: failed, and said so"
    log="$out/m7-not-a-model.log"
    if timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --generate \
        --gen-models "$out/there-is-no-model.json" > "$log" 2>&1; then
        echo "== FAIL: a model file that is not there passed"
        status=1
    fi
    grep -E '^generate:' "$log" | sed 's/^/   /'
    said "$log" "generate: " 1
    said "$log" "cannot be read" 1

    if [[ -z "$cli" || -z "$model" ]]; then
        echo "== no sd-cli and model given: the real one is not asked; sprite-gen's tests of it ran nothing"
        cargo test -p sprite-gen --test real -- --nocapture | grep -E 'real sd-cli|test result' | sed 's/^/   /'
    else
        log="$out/m7-real.log"
        echo "== the real model asked for a picture from the generating view; what came kept and saved, nothing made a frame"
        timeout "$timeout" "${through_xwayland[@]}" "$binary" "$blue" --generate \
            --gen-cli "$cli" --gen-models "$model" --shot "$out/m7-real.png" --verify > "$log" 2>&1 || status=1
        grep -E '^(generate|verify|shot):|gen: sd-cli ended' "$log" | sed 's/^/   /'
        said "$log" '^generate: PASS$' 1
        # A picture larger than the window's canvas is not whole on the screen: the window is not held against it,
        # and the check says so rather than passing.
        if grep -q -F -e 'not held against the window' "$log"; then
            echo "== the picture is not whole on the screen at a whole scale: the window is not held against it, as said"
        else
            said "$log" '^verify: .*: PASS$' 1
        fi

        echo "== the record inside the picture, read by sd-cli, which is not ours"
        # A here-document begins on the line after its own, so what follows a failure is said before.
        "$cli" -M metadata --image "$out/m7-real-generated.png" --metadata-format json 2>/dev/null > "$out/m7-real-metadata.json"
        python3 -I - "$out/m7-real-metadata.json" "$model" <<'EOF' || status=1
import json, sys

entries = json.load(open(sys.argv[1]))["entries"]
chunks = {entry["data"]["keyword"]: entry["data"]["text"] for entry in entries if "data" in entry}
program = chunks.get("dgl", "")
said = json.load(open(sys.argv[2]))
for line in program.splitlines():
    stripped = line.strip()
    if stripped.startswith(("seed = ", "prompt = ", "steps = ", "model_path = ", "vae_path = ", "text_path = ")):
        print(f"== {stripped}")
assert "\n    seed = 7\n" in program, "the seed in the picture is not 7"
assert '\n    prompt = "a blue slime"\n' in program, "the prompt in the picture is not the check's"
assert f'\n    steps = {said["steps"]}\n' in program, "the steps in the picture are not the model's"
for key, variable in (("diffusion", "model_path"), ("vae", "vae_path"), ("text", "text_path")):
    if key == "text":
        path = said[key][0][1]
    else:
        path = said.get(key)
    if path is not None:
        assert f'\n    {variable} = "{path}"\n' in program, f"the {variable} in the picture is not the model's {path}"
print(f"== the WebUI line: {chunks.get('parameters', '')[:160]}")
EOF

        echo "== the settings name where sd-cli is and the model's files"
        python3 -I - "$settings/settings.json" "$cli" "$model" <<'EOF' || status=1
import json, sys

generator = json.load(open(sys.argv[1]))["generator"]
said = json.load(open(sys.argv[3]))
assert generator["cli"] == sys.argv[2], f"the settings say sd-cli is {generator['cli']}, not {sys.argv[2]}"
profile = next((profile for profile in generator["profiles"] if profile["name"] == said["name"]), None)
assert profile is not None, f"the model {said['name']!r} is not among the settings': {[profile['name'] for profile in generator['profiles']]}"
for key in ("diffusion", "kind", "vae", "text", "vision", "steps", "cfg", "method", "sigmas"):
    assert profile.get(key) == said.get(key), f"the settings say {key} is {profile.get(key)!r}, the model's file {said.get(key)!r}"
print(f"== the settings name sd-cli and the model {said['name']!r} as its file says it")
EOF

        echo "== sprite-gen against the real sd-cli and model"
        log="$out/m7-real-tests.log"
        if SPRITE_GEN_CLI="$cli" SPRITE_GEN_MODELS="$model" \
            cargo test -p sprite-gen --test real -- --nocapture --test-threads=1 > "$log" 2>&1; then
            grep -E 'real:|test result' "$log" | sed 's/^/   /'
        else
            echo "== FAIL: sprite-gen's tests of the real sd-cli did not pass"
            grep -E 'real:|test result|panicked|FAILED' "$log" | sed 's/^/   /'
            status=1
        fi
    fi
fi

if (( status == 0 )); then
    echo "== check-m7: PASS"
else
    echo "== check-m7: FAIL"
fi
exit "$status"
