#!/usr/bin/env bash
# A try run's Windows x64 job (.gitlab/ci/checks.yml, try-windows-x64), in Git for Windows' bash: the official game,
# horizon-ctl, horizon-prepare and horizon-server as the Nightly builds them (the C runtime linked in), the release's
# program folder without the exporters in dist/horizon-windows-x64, then the Wasm cache tests and the launcher's tests
# in a scratch home.
set -euo pipefail
toolchain=$(tr -d '[:space:]' < tools/ci/rust-version)
rustup toolchain install "$toolchain" --profile minimal --component rust-src --target wasm32-unknown-unknown
export RUSTUP_TOOLCHAIN=$toolchain
RUSTFLAGS='-C target-feature=+crt-static' cargo build --release --locked -p horizon-official --bin horizon-official \
  -p horizon-client-lib --bin horizon-ctl -p horizon-prepare --bin horizon-prepare -p horizon-server --bin horizon-server
out=dist/horizon-windows-x64
rm -rf "$out" && mkdir -p "$out"
cp target/release/horizon-official.exe "$out/horizon-client.exe"
cp target/release/horizon-ctl.exe target/release/horizon-prepare.exe target/release/horizon-server.exe "$out/"
cargo run --locked -p cargo-horizon-mod -- wasm-std "$out/horizon-wasm-std.wasm"
python tools/ci/fetch_dxc.py "$out"
python tools/check_pe_arch.py x64 "$out"/horizon-{client,ctl,prepare,server}.exe
for binary in horizon-client horizon-ctl horizon-prepare horizon-server; do
  python tools/check_imports.py "$out/$binary.exe"
done
"$out/horizon-client.exe" --help | grep -q -- '--resources'
"$out/horizon-prepare.exe" --help | grep -q -- '--minecraft-dir'
cargo test --locked -p horizon-mod-wasm --lib module_cache
unset RUSTUP_TOOLCHAIN
rustup toolchain install stable --profile minimal
scratch=$(mktemp -d "${RUNNER_TEMP//\\//}/horizon-launcher-tests-XXXXXX")
export HORIZON_LAUNCHER_HOME="$scratch/launcher" HORIZON_HOME="$scratch/game"
export HORIZON_LAUNCHER_LOCATION_FILE="$scratch/location.json"
export XDG_DATA_HOME="$scratch/data" XDG_CONFIG_HOME="$scratch/config"
export HORIZON_LAUNCHER_TRASH="$scratch/trash" HORIZON_LAUNCHER_CLIPBOARD="$scratch/clipboard"
export HORIZON_LAUNCHER_DESKTOP="$scratch/desktop" HORIZON_LAUNCHER_NO_SELF_UPDATE=1 HORIZON_NO_AUDIO=1
cd launcher
RUSTFLAGS='-C target-feature=+crt-static' cargo +stable test --release --locked
