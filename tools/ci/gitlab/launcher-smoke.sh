#!/usr/bin/env bash
# Usage: bash ../tools/ci/gitlab/launcher-smoke.sh LAUNCHER LEG   (from launcher/, by tools/ci/gitlab/launcher.sh build)
# The launcher's smoke test, in a scratch home: it lists the versions, installs the latest game, checks it starts, and
# on Windows the per-user setup installs and uninstalls itself. HORIZON_LAUNCHER_TEST_ARCH is the Windows PE machine.
set -euo pipefail
launcher=$1 leg=$2 arch=${HORIZON_LAUNCHER_TEST_ARCH:-}
python=python3; [ -n "$arch" ] && python=python
temp=${RUNNER_TEMP//\\//}
export HORIZON_LAUNCHER_NO_SELF_UPDATE=1
export HORIZON_LAUNCHER_HOME="$temp/horizon-launcher-smoke"
export HORIZON_HOME="$HORIZON_LAUNCHER_HOME/game"
rm -rf "$HORIZON_LAUNCHER_HOME"
trap 'rm -rf "$HORIZON_LAUNCHER_HOME"' EXIT
# GitHub's API rate-limits shared addresses now and then: try a few times.
retry() { for i in 1 2 3 4; do "$@" && return 0; sleep $((i * 15)); done; return 1; }
retry "$launcher" versions
"$launcher" links --json
# The Intel Mac launcher can come out before any game build has its asset (#1161): only that entry skips, and only on
# a version list that parsed and had no release build here (exit 3).
if [ "$leg" = macos-x64 ]; then
  versions=$(retry "$launcher" --json versions)
  no_build='import json, sys; sys.exit(3 if not any(r["available_here"] and not r["prerelease"] for r in json.load(sys.stdin)) else 0)'
  status=0
  python3 -c "$no_build" <<<"$versions" || status=$?
  if [ "$status" = 3 ]; then echo "warning: no game build has an asset for $leg yet: install not tested"; exit 0; fi
  [ "$status" = 0 ] || exit "$status"
fi
retry "$launcher" install latest
"$launcher" versions --installed
clients=("$HORIZON_LAUNCHER_HOME"/versions/*/horizon-client*)
client=${clients[0]}
echo "installed client: $client"
[ -f "$client" ] || { echo "error: no game installed under versions/" >&2; exit 1; }
# The game's Linux build is the game's to keep portable: a problem there is a warning here, not a broken launcher.
soft() { if [ "$leg" = linux ]; then "$@" || echo "warning: $* failed"; else "$@"; fi; }
if [ -n "$arch" ]; then
  if ! $python ../tools/check_pe_arch.py "$arch" "$client"; then
    # A Nightly without an ARM64 build: the ARM64 launcher installs the x64 one (backend.rs, GAME_FALLBACK).
    { [ "$arch" = arm64 ] && $python ../tools/check_pe_arch.py x64 "$client"; } || exit 1
    echo "warning: the latest game has no ARM64 build: the launcher installed the x64 one"
  fi
  $python ../tools/check_imports.py "$client"
elif [ "$leg" = linux ]; then
  soft python3 ../tools/check_imports.py "$client"
fi
# The client starts: --help prints before any window or GPU is needed.
help() { "$client" --help > "$temp/help.txt" 2>&1 && head -3 "$temp/help.txt" && grep -q -- '--resources' "$temp/help.txt"; }
soft help
# The per-user Windows setup: the same binary under the setup's name installs into a scratch folder, and the copy it
# installs uninstalls itself. The runner account's HKCU only.
if [ -n "$arch" ]; then
  setup="$temp/setup-smoke"
  cp "$launcher" "$temp/horizon-launcher-setup.exe"
  "$temp/horizon-launcher-setup.exe" setup --quiet --dir "$setup"
  installed="$setup/Horizon Launcher/horizon-launcher.exe"
  [ -f "$installed" ] || { echo "error: the setup copied no launcher" >&2; exit 1; }
  "$installed" uninstall --quiet
  [ ! -f "$installed" ] || { echo "error: uninstall left the launcher" >&2; exit 1; }
  rm -rf "$setup"
fi
