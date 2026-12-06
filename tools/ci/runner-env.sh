#!/usr/bin/env bash
# Usage: eval "$(bash tools/ci/runner-env.sh)"
# The tools the vanilla harnesses and the Mac's builds need, on a self-hosted runner: the Mac mini's shell runner, whose
# service starts with a bare PATH, and the game image on playhorizon (tools/ci/docker/Dockerfile). Python 3.13 and the
# JDK pinned by research-lock.json come from the machine, never from a download. Prints the exports for the job's
# shell; messages go to standard error.
set -euo pipefail
java_major=$(sed -n 's/.*"java_major": *\([0-9]*\).*/\1/p' research-lock.json | head -1)
bin="${RUNNER_TEMP:?}/horizon-bin"
mkdir -p "$bin"
path=()
env=()
if [ "$(uname)" = Darwin ]; then
  ln -sfn /opt/homebrew/bin/python3.13 "$bin/python3"
  ln -sfn /opt/homebrew/bin/python3.13 "$bin/python"
  java_home=$(/usr/libexec/java_home -v "$java_major")
  path=("$bin" "$java_home/bin" /opt/homebrew/bin "$HOME/.cargo/bin")
  env+=("JAVA_HOME=$java_home")
  # Builds go through the machine's sccache (shared with ~/fleet/rbuild), so the build folders runner-gc.sh
  # removes come back from the cache instead of compiling cold. The shared wrapper retries cache
  # outages and then compiles directly; it also routes nested Clippy invocations.
  # Not for the Nightly's and the releases' builds (HORIZON_NO_SCCACHE=1).
  if [ -x /opt/homebrew/bin/sccache ] && [ -z "${HORIZON_NO_SCCACHE:-}" ]; then
    env+=("RUSTC_WRAPPER=$PWD/tools/ci/compiler-cache.sh" "CARGO_INCREMENTAL=0")
  fi
else
  python=$(command -v python3.13 || true)
  [ -n "$python" ] || { echo "error: no python3.13 on this runner" >&2; exit 1; }
  ln -sfn "$python" "$bin/python3"
  ln -sfn "$python" "$bin/python"
  # The JDK: the runner's JAVA_HOME (the game image pins one), else the java on PATH, else nixpkgs' jdk<major>.
  major_of() { "$1/bin/java" -version 2>&1 | sed -n 's/.*version "\([0-9]*\).*/\1/p' | head -1; }
  java_home=${JAVA_HOME:-}
  if [ -z "$java_home" ] || [ "$(major_of "$java_home")" != "$java_major" ]; then
    java_home=""
    if command -v java > /dev/null; then
      candidate=$(dirname "$(dirname "$(readlink -f "$(command -v java)")")")
      [ "$(major_of "$candidate")" = "$java_major" ] && java_home=$candidate
    fi
  fi
  if [ -z "$java_home" ] && command -v nix-build > /dev/null; then
    out=$(nix-build '<nixpkgs>' --no-out-link -A "jdk${java_major}_headless" 2>/dev/null || true)
    [ -n "$out" ] && java_home=$out/lib/openjdk
  fi
  [ -n "$java_home" ] || { echo "error: no JDK $java_major on this runner" >&2; exit 1; }
  path=("$bin" "$java_home/bin")
  env+=("JAVA_HOME=$java_home")
  if [ -z "${HORIZON_NO_SCCACHE:-}" ] && command -v sccache > /dev/null; then
    env+=("RUSTC_WRAPPER=$PWD/tools/ci/compiler-cache.sh" "CARGO_INCREMENTAL=0")
  fi
fi
env+=("HORIZON_NO_AUDIO=1")
joined=$(IFS=:; echo "${path[*]}")
printf 'export PATH=%q:"$PATH"\n' "$joined"
for entry in "${env[@]}"; do printf 'export %s=%q\n' "${entry%%=*}" "${entry#*=}"; done
