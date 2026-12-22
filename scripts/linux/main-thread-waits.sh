#!/usr/bin/env bash
# Lists what a packaged Ardia's main thread waits on, and compares it with scripts/tripwire/baseline-<display>.txt.
#
#   scripts/linux/main-thread-waits.sh --display x11|wayland --package FILE --app-library FILE --engine DIR --out DIR
#                                      [-- <more smoke-gpui.mjs options>]
#
# With ENGINE_EXACT=false the package holds the nearest published engine, not this commit's own. The list is recorded and
# printed, but not compared: another engine waits in other places.
#
# Needs libardia_app_host.so.debug beside --app-library, and an earlier smoke run with the same HOME, which leaves the
# font and shader caches warm. The keyring and runtime folders are fresh. Fails on a new or a missing line, and when the package holds any part of the recorder.
set -euo pipefail

if [[ "${1:-}" == -h || "${1:-}" == --help ]]; then
  awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
  exit 0
fi
display="" package="" library="" engine="" out="" smoke=()
while (( $# )); do
  case "$1" in
    --display) display=$2; shift 2 ;;
    --package) package=$2; shift 2 ;;
    --app-library) library=$2; shift 2 ;;
    --engine) engine=$2; shift 2 ;;
    --out) out=$2; shift 2 ;;
    --) shift; smoke=("$@"); break ;;
    *) echo "main-thread-waits: unknown option $1" >&2; exit 64 ;;
  esac
done
exact=${ENGINE_EXACT:-true}
if [[ "$exact" != true ]]; then
  if [[ "$display" == wayland ]]; then smoke+=(--allow-chrome-input-gap --no-leave-page); else smoke+=(--allow-unpainted); fi
fi
case "$display" in x11) ;; wayland) smoke+=(--wayland) ;; *) echo "main-thread-waits: --display is x11 or wayland" >&2; exit 64 ;; esac
[[ -f "$package" && -f "$library.debug" && -d "$engine" && -n "$out" ]] || { echo "main-thread-waits: a package, library, engine or output folder is missing" >&2; exit 64; }
cd "$(dirname "$0")/../.."

graphics=(libegl1 libegl-mesa0 libgl1-mesa-dri libvulkan1 mesa-vulkan-drivers)
missing=()
for name in "${graphics[@]}"; do
  dpkg-query -W -f '${Status}' "$name" 2>/dev/null | grep "ok installed" >/dev/null || missing+=("$name")
done
(( ${#missing[@]} == 0 )) || sudo scripts/linux/apt-install.sh "${missing[@]}"
dpkg-query -W "${graphics[@]}"

node scripts/ci/tripwire.mjs selftest | tail -1
unwatched=0
node scripts/ci/tripwire.mjs unwatched "$library" || unwatched=$?

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out" "$work/app" "$work/symbols" "$work/data"
mkdir -m 700 "$work/runtime"
export ARDIA_SECOND="$work/second" ARDIA_WAITS="$work/second-waits"
export XDG_DATA_HOME="$work/data" XDG_RUNTIME_DIR="$work/runtime"
tar -xJf "$package" -C "$work/app"
if grep -rlaE 'ardia_tripwire|ARDIA_TRIPWIRE|libtripwire' "$work/app"; then
  echo "::error::the package holds part of the main-thread recorder, which is for tests only"
  exit 1
fi
echo "The package holds neither the recorder nor anything that loads it."

id=$(readelf -n "$library" | awk '/Build ID/ && !found { print $3; found = 1 }')
[[ -n "$id" ]] || { echo "main-thread-waits: $library has no build ID" >&2; exit 1; }
mkdir -p "$work/symbols/.build-id/${id:0:2}"
cp "$library.debug" "$work/symbols/.build-id/${id:0:2}/${id:2}.debug"
key=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["engine_key"][:12])' "$engine/manifest.json")
name="ArdiaCore-$key-linux-x64-symbols.tar.xz"
base="https://github.com/${ARDIACORE_PREBUILT_REPO:-ardia-browser/ardia}/releases/download/engine-$key"
curl -fsSL --retry 3 -o "$work/$name" "$base/$name"
curl -fsSL --retry 3 -o "$work/$name.sha256" "$base/$name.sha256"
(cd "$work" && sha256sum -c --quiet "$name.sha256")
tar -xJf "$work/$name" -C "$work/symbols"

smoke_status=0
scripts/linux/keyring-session node scripts/ci/tripwire.mjs run --out "$work/waits" --program ardia -- \
  node scripts/linux/smoke-gpui.mjs --package "$package" --out "$work/smoke" --no-features ${smoke[@]+"${smoke[@]}"} 2>&1 | tee "$out/$display.log" || smoke_status=$?
node scripts/ci/tripwire.mjs report --out "$work/waits" --symbols "$work/symbols" --program ardia --top 0 --json "$out/$display.jsonl"
node scripts/ci/tripwire.mjs times --top 400 "$out/$display.jsonl" >"$out/$display-times.txt"
echo "== First launch and use, slowest first"
head -n 21 "$out/$display-times.txt"
node scripts/ci/tripwire.mjs check --baseline "$out/$display.txt" --write "$out/$display.jsonl"
root=$(find "$work/app" -path '*/lib/ardia' -type d)
root=${root%/lib/ardia}
second=(node scripts/linux/launch-and-quit.mjs --app "$root" --data "$work/second")
[[ "$display" == x11 ]] || second+=(--wayland)
mkdir "$work/second-data"
mkdir -m 700 "$work/second-runtime"
if XDG_DATA_HOME="$work/second-data" XDG_RUNTIME_DIR="$work/second-runtime" scripts/linux/keyring-session bash -c '"$@" && test -s "$ARDIA_SECOND/Cache/font-index" && exec node scripts/ci/tripwire.mjs run --out "$ARDIA_WAITS" --program ardia -- "$@"' second "${second[@]}" 2>&1 | tee "$out/$display-second.log" && ! grep SystemPrompter "$out/$display-second.log" >/dev/null; then
  node scripts/ci/tripwire.mjs report --out "$work/second-waits" --symbols "$work/symbols" --program ardia --top 0 --json "$out/$display-second.jsonl"
  node scripts/ci/tripwire.mjs times --top 400 "$out/$display-second.jsonl" >"$out/$display-second-times.txt"
  echo "== Second launch on the same data folder, slowest first"
  head -n 21 "$out/$display-second-times.txt"
  gzip -kf "$out/$display-second.jsonl"
else
  echo "::warning::the second launch wasn't recorded: it failed, its keyring was locked, or the first one saved no font index"
fi
gzip -kf "$out/$display.jsonl"
if (( smoke_status )); then
  echo "::error::the recorded smoke run failed ($smoke_status). Its waits are in the artifact, but the list isn't compared"
  exit "$smoke_status"
fi
if grep SystemPrompter "$out/$display.log" >/dev/null; then
  echo "::error::the keyring was locked, so Ardia took another path and this list can't be compared"
  exit 1
fi
if [[ "$exact" != true ]]; then
  echo "::notice::This list was recorded with the nearest published engine, not this commit's own, so it isn't compared"
  exit "$unwatched"
fi
baseline="scripts/tripwire/baseline-$display.txt"
if [[ ! -f "$baseline" ]]; then
  echo "::notice::There is no $baseline yet. This run's list is in the job's artifact."
  exit "$unwatched"
fi
node scripts/ci/tripwire.mjs check --baseline "$baseline" "$out/$display.jsonl"
exit "$unwatched"
