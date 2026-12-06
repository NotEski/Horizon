#!/usr/bin/env bash
# A try run's Windows ARM64 job (.gitlab/ci/checks.yml, try-windows-arm64), in Git for Windows' bash: the official game,
# horizon-ctl, horizon-prepare, horizon-server and the launcher built for aarch64-pc-windows-msvc, their PE machine and
# DLL imports checked. Where the box itself is ARM64 the programs also start, the launcher's tests run and a native-mod
# game builds with the launcher's managed toolchain; an x64 box cross-builds and says what it skipped.
set -euo pipefail
target=aarch64-pc-windows-msvc
export RUSTFLAGS='-C target-feature=+crt-static'
rustup toolchain install stable --profile minimal --target "$target"
native=false
[ "${PROCESSOR_ARCHITECTURE:-}" = ARM64 ] && native=true
# ring's assembler: LLVM's clang, from Program Files when it isn't on the PATH.
command -v clang > /dev/null || export PATH="/c/Program Files/LLVM/bin:$PATH"
clang --version
bin=target/$target/release
programs=("$bin/horizon-official.exe" "$bin/horizon-ctl.exe" "$bin/horizon-prepare.exe" "$bin/horizon-server.exe")
cargo +stable build --release --locked --target "$target" -p horizon-official --bin horizon-official \
  -p horizon-client-lib --bin horizon-ctl -p horizon-prepare --bin horizon-prepare -p horizon-server --bin horizon-server
python tools/check_pe_arch.py arm64 "${programs[@]}"
python tools/check_imports.py "${programs[@]}"
if [ "$native" = true ]; then
  "$bin/horizon-official.exe" --help 2>&1 | grep -q -- '--resources'
  for binary in horizon-ctl horizon-prepare horizon-server; do "$bin/$binary.exe" --help > /dev/null; done
  for binary in horizon-prepare horizon-server; do "$bin/$binary.exe" --version; done
else
  echo "warning: an x64 box: the ARM64 programs were built and checked, not started"
fi
cd launcher
if [ "$native" = true ]; then cargo +stable test --release --locked --target "$target" --lib; fi
cargo +stable build --release --locked --target "$target"
launcher=target/$target/release/horizon-launcher.exe
python ../tools/check_pe_arch.py arm64 "$launcher"
python ../tools/check_imports.py "$launcher"
if [ "$native" = true ]; then
  out=$("$launcher" --version)
  echo "$out"
  [[ "$out" == "horizon-launcher "* ]] || { echo "error: horizon-launcher --version printed '$out'"; exit 1; }
  export HORIZON_LAUNCHER_HOME="${RUNNER_TEMP//\\//}/horizon-native-arm64-toolchain"
  export HORIZON_NATIVE_TARGET_DIR="$HORIZON_LAUNCHER_HOME/target"
  cargo +stable test --release --locked --target "$target" --lib \
    rust_toolchain::tests::managed_arm64_toolchain_builds_the_game -- --ignored --exact --nocapture
  client="$HORIZON_NATIVE_TARGET_DIR/fast/horizon-client.exe"
  python ../tools/check_pe_arch.py arm64 "$client"
  python ../tools/check_imports.py "$client"
fi
