#!/usr/bin/env bash
# A release build's setup in a fresh ubuntu:22.04 container (.gitlab/ci/templates.yml, .release-linux): the packages
# the game and the launcher link against, Python 3.11 for the checks, and the pinned Rust (tools/ci/rust-version) in
# the job's own CARGO_HOME and RUSTUP_HOME. RUST_TARGETS and RUST_COMPONENTS (space-separated) add to the toolchain;
# APT_PACKAGES adds packages.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/../apt_retry.sh"
retry timeout --kill-after=10s 120s apt-get -o APT::Update::Error-Mode=any update
# shellcheck disable=SC2086 # one word per package
retry apt-get install -y --no-install-recommends build-essential ca-certificates curl git jq pkg-config xz-utils \
  zstd file python3.11 python3.11-venv libasound2-dev libudev-dev ${APT_PACKAGES:-}
ln -sfn "$(command -v python3.11)" /usr/local/bin/python3
ln -sfn "$(command -v python3.11)" /usr/local/bin/python
git config --global --add safe.directory "$CI_PROJECT_DIR"
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
  --default-toolchain none
export PATH="$CARGO_HOME/bin:$PATH"
args=(--profile minimal)
for target in ${RUST_TARGETS:-}; do args+=(--target "$target"); done
for component in ${RUST_COMPONENTS:-}; do args+=(--component "$component"); done
bash tools/ci/rustup_install.sh "${args[@]}"
