#!/usr/bin/env bash
# Usage: bash "$RUNNER_TEMP/game-build.sh" LEG   (a copy, taken from the pipeline's commit before anything else runs)
# One leg of the Nightly's game build (.gitlab/ci/nightly.yml), for the commit nightly.py pick chose (PICK_SHA, on
# the branch PICK_SOURCE): wasm-std, exporters, polytone-windows, linux, windows, windows-arm64, macos, macos-x64.
# (linux-musl runs tools/ci/build-musl.sh in Alpine.) No leg holds a secret: signing the checksums is the sign job's,
# which never runs what these built. The pipeline's own commit is main's; this script and the cargo guard come from
# it, and the commit built is checked out after they are copied, so nothing of the built commit's tools/ci/ decides
# what is checked. What a leg makes lands in dist/ (the job's artifacts):
#   wasm-std: wasm-std/horizon-wasm-std.wasm; exporters: exporters/ (only our classes and their manifest);
#   a platform: dist/<archive>, the linux leg also the server's archive, the macos leg also dist/smoke-test.json.
# Ported from game-build.yml; the Developer ID signing it could do was never used by a Nightly and is gone.
set -euo pipefail
leg=${1:?usage: game-build.sh LEG}
: "${PICK_SHA:?}" "${PICK_SOURCE:?}" "${PICK_VERSION:?}" "${RUNNER_TEMP:?}"

git fetch --quiet --no-tags origin "+refs/heads/$PICK_SOURCE:refs/remotes/origin/$PICK_SOURCE"
git checkout --quiet --force --detach "$PICK_SHA"
[ "$(git rev-parse HEAD)" = "$PICK_SHA" ] || { echo "error: not at $PICK_SHA" >&2; exit 1; }

export HORIZON_VERSION=$PICK_VERSION
# A Nightly's date and commit ("2026-10-28 0c02067"), which the game shows.
export HORIZON_NIGHTLY="${PICK_DATE:-} ${PICK_SHORT:-}"
export HORIZON_COMPILE_LOCK_ROLE=build
toolchain=$(tr -d '[:space:]' < tools/ci/rust-version)
target="" exe="" mac=false pe_arch="" dir="" asset=""
case "$leg" in
  linux) dir=horizon-linux-x86_64 asset=horizon-linux-x86_64.tar.gz ;;
  windows) dir=horizon-windows-x64 asset=horizon-windows-x64.zip exe=.exe pe_arch=x64 ;;
  windows-arm64) target=aarch64-pc-windows-msvc dir=horizon-windows-arm64 asset=horizon-windows-arm64.zip exe=.exe pe_arch=arm64 ;;
  macos) mac=true dir=horizon-macos-arm64 asset=horizon-macos-arm64.zip ;;
  macos-x64) mac=true target=x86_64-apple-darwin dir=horizon-macos-x64 asset=horizon-macos-x64.zip ;;
  wasm-std|exporters|polytone-windows) ;;
  *) echo "error: unknown leg $leg" >&2; exit 2 ;;
esac
# Release builds set their own flags, so .cargo/config.toml's (the parallel front end) don't apply; Windows links
# the C runtime in, so the game runs without the Visual C++ redistributable.
export RUSTFLAGS=""
case "$leg" in windows*|polytone-windows) export RUSTFLAGS='-C target-feature=+crt-static' ;; esac
case "$leg" in exporters|macos*) mac=true ;; esac
python=python3; [ -n "$exe" ] && python=python

# The Mac mini's work folder is shared with other jobs: a fresh cargo home and no cargo configuration from outside
# the checkout (tools/ci/cargo_isolation.py, the pipeline commit's copy, run by the system's own Python). No compiler
# cache either (the job sets HORIZON_NO_SCCACHE, so runner-env.sh set no RUSTC_WRAPPER).
lock=""
if [ "$mac" = true ]; then
  unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_INCREMENTAL
  out=$(/usr/bin/python3 -I -S "$RUNNER_TEMP/cargo_isolation.py" "$CI_PROJECT_DIR") || { printf '%s\n' "$out"; exit 1; }
  printf '%s\n' "$out"
  [ "${out##*$'\n'}" = "cargo isolation: clean" ] || { echo "error: the cargo guard did not finish" >&2; exit 1; }
  export CARGO_HOME="$RUNNER_TEMP/cargo-home"
  trap 'rm -rf "$RUNNER_TEMP/cargo-home"' EXIT
  # Turns at compiling on the Mac (tools/compile_lock.py).
  lock="bash tools/ci/compile-lock.sh build --"
fi

install_args=(--profile minimal)
[ -n "$target" ] && install_args+=(--target "$target")
[ "$leg" = wasm-std ] && install_args+=(--component rust-src --target wasm32-unknown-unknown)
rustup toolchain install "$toolchain" "${install_args[@]}"
export RUSTUP_TOOLCHAIN=$toolchain

case "$leg" in
  wasm-std)
    mkdir -p wasm-std
    cargo run --locked -p cargo-horizon-mod -- wasm-std wasm-std/horizon-wasm-std.wasm
    exit 0 ;;
  polytone-windows)
    # The Polytone path regressions (#18051): resource paths joined with `\` list nothing on Windows.
    cargo test --release --locked -p horizon-client-render --lib particles::polytone::tests::
    exit 0 ;;
  exporters)
    bash tools/ci/vanilla-data.sh
    $lock cargo build --release --locked -p horizon-prepare
    # Compiled here, never taken from the runner's shared preparations, which parity jobs write.
    rm -rf .local/exporters exporters
    bundle=$(target/release/horizon-prepare compile-exporters --root "$PWD" | tail -1)
    mkdir -p exporters
    cp -R "$bundle/server" "$bundle/client" "$bundle/manifest.json" exporters/
    # Only our classes and their manifest leave this runner.
    stray=$(find exporters -type f ! -path exporters/manifest.json \
      ! \( -name '*.class' \( -path 'exporters/server/dev/horizonlab/parity/*' -o -path 'exporters/client/dev/horizonlab/parity/*' \) \))
    [ -z "$stray" ] || { echo "error: not one of our classes: $stray" >&2; exit 1; }
    python3 tools/check_prepare_exporters.py --binary target/release/horizon-prepare
    exit 0 ;;
esac

bin=target/release; [ -n "$target" ] && bin=target/$target/release
programs=(horizon-client horizon-ctl horizon-prepare horizon-server)
target_args=(); [ -n "$target" ] && target_args=(--target "$target")
$lock cargo build --release --locked ${target_args[@]+"${target_args[@]}"} -p horizon-official --bin horizon-official \
  -p horizon-client-lib --bin horizon-ctl -p horizon-prepare --bin horizon-prepare -p horizon-server --bin horizon-server
# horizon-official is the game players get, under its name (docs/layers.md, "How a Horizon crate plugs in").
cp -f "$bin/horizon-official$exe" "$bin/horizon-client$exe"
cp wasm-std/horizon-wasm-std.wasm "$bin/horizon-wasm-std.wasm"
for program in "${programs[@]}"; do
  [ -f "$bin/$program$exe" ] || { echo "error: $bin/$program$exe is missing" >&2; exit 1; }
done
if [ -n "$pe_arch" ]; then
  files=(); for program in "${programs[@]}"; do files+=("$bin/$program$exe"); done
  $python tools/check_pe_arch.py "$pe_arch" "${files[@]}"
fi

# Only system libraries: Windows no non-system DLL, Linux the loader and libraries every desktop has, macOS the
# system's own.
for program in "${programs[@]}"; do
  file="$bin/$program$exe"
  if [ "$mac" = true ]; then
    others=$(otool -L "$file" | tail -n +2 | awk '{print $1}' | grep -v -E '^(/usr/lib/|/System/Library/)' || true)
    [ -z "$others" ] || { echo "error: $program links $others" >&2; exit 1; }
  else
    $python tools/check_imports.py "$file"
  fi
done

# Baseline x86-64 CPUs only (no POPCNT or LZCNT, #7264); not the Macs, whose Intel models all have both.
if [ "$mac" = false ] && [ "$pe_arch" != arm64 ]; then
  rustup component add llvm-tools
  files=(); for program in "${programs[@]}"; do files+=("$bin/$program$exe"); done
  $python tools/check_cpu_baseline.py "${files[@]}"
fi

# Every program starts, and says the release's version; an x64 Windows box can't start ARM64 programs.
if [ "$pe_arch" != arm64 ] || [ "${PROCESSOR_ARCHITECTURE:-}" = ARM64 ]; then
  "$bin/horizon-client$exe" --help | grep -q -- '--resources'
  "$bin/horizon-ctl$exe" --help > /dev/null
  "$bin/horizon-prepare$exe" --help | grep -q -- '--minecraft-dir'
  for program in horizon-prepare horizon-server; do
    out=$("$bin/$program$exe" --version | tr -d '\r')
    echo "$out"
    [ "$out" = "$program $HORIZON_VERSION" ] || { echo "error: expected $program $HORIZON_VERSION" >&2; exit 1; }
  done
else
  echo "This box is x64: the ARM64 programs are built and checked, not started"
fi

mkdir -p dist
# The game runs (offscreen, a new world, 1500 frames) on the Mac, with resources from the runner's own Minecraft;
# under Rosetta 2 for Intel. The Apple Silicon run's report ships with the Nightly; publish checks it again.
if [ "$mac" = true ]; then
  bash tools/ci/vanilla-data.sh
  home="$RUNNER_TEMP/horizon-smoke"
  rm -rf "$home" && mkdir -p "$home"
  version=$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' research-lock.json | head -1)
  client="$PWD/$bin/horizon-client"
  resources="$PWD/.local/horizon-client/$version"
  (cd "$home" && HORIZON_HOME="$home" HORIZON_NO_AUDIO=1 "$client" --resources "$resources" --offscreen \
    --world smoke --seed 1 --render-distance 4 --world-frames 1500 --timeout-seconds 180 \
    --smoke-report "$home/smoke.json" > "$home/client.log" 2>&1) || { tail -40 "$home/client.log"; exit 1; }
  python3 - "$home/smoke.json" <<'EOF'
import json, sys
report = json.load(open(sys.argv[1]))
print(json.dumps(report))
if report.get("error") is not None or report.get("frames", 0) < 1500 or not report.get("chunks") \
        or not report.get("meshed_sections") or not report.get("player"):
    sys.exit("the smoke run did not draw a world")
EOF
  [ -z "$target" ] && cp "$home/smoke.json" dist/smoke-test.json
  $lock cargo build --locked -p xtask
fi

# Package, with the exporters the exporters leg compiled (exporters/, its artifact).
cargo run --locked -p xtask -- package "$bin/horizon-client$exe" "dist/$dir"
# Windows x64: Microsoft's DXC, pinned and checksummed (gfx/dx12_compiler.rs). ARM64 keeps FXC.
[ "$leg" = windows ] && python tools/ci/fetch_dxc.py "dist/$dir"
(
  cd dist
  rm -f "$asset"
  case "$asset" in
    *.tar.gz) tar czf "$asset" "$dir" ;;
    *) if [ -n "$exe" ]; then 7z a -tzip "$asset" "$dir" > /dev/null
       else
         # Without resource forks and extended attributes: plain ditto adds an AppleDouble `._` file.
         ditto -c -k --norsrc --noextattr --noqtn --keepParent "$dir" "$asset"
         if unzip -Z1 "$asset" | grep -E '(^|/)(\._|__MACOSX/)'; then
           echo "error: macOS metadata files in $asset" >&2; exit 1
         fi
       fi ;;
  esac
  ls -l "$asset"
)
rm -rf "dist/$dir"

# Linux also builds the server (the game without sound or controllers, as horizon-engine).
if [ "$leg" = linux ]; then
  server=horizon-server-linux-x86_64
  cargo build --release --locked -p horizon-game --no-default-features --bin horizon-client
  cargo run --locked -p xtask -- package-server target/release/horizon-client "dist/$server"
  python3 tools/check_imports.py --server "dist/$server/horizon-engine" "dist/$server/horizon-server" \
    "dist/$server/horizon-prepare"
  "dist/$server/horizon-engine" --help | grep -q -- '--resources'
  [ "$("dist/$server/horizon-server" --version)" = "horizon-server $HORIZON_VERSION" ]
  (cd dist && rm -f "$server.tar.gz" && tar czf "$server.tar.gz" "$server" && ls -l "$server.tar.gz")
  rm -rf "dist/$server"
fi
