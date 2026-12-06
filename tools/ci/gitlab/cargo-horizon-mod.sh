#!/usr/bin/env bash
# Usage: bash tools/ci/gitlab/cargo-horizon-mod.sh build TARGET RUN | publish
# cargo-horizon-mod's prebuilt archives for `cargo binstall` (#2120, tools/horizon_mod_binstall.py), from
# .gitlab/ci/crates.yml: `build` makes dist/cargo-horizon-mod-<TARGET>.tar.gz (and starts the binary when RUN is
# true); `publish`, on a cargo-horizon-mod-v* tag, checks the tag against the manifest and attaches the archives and
# their checksums to that GitHub release (the publish environment's token).
set -euo pipefail
case "${1:?usage: cargo-horizon-mod.sh build TARGET RUN | publish}" in
  build)
    target=${2:?TARGET} run=${3:?RUN}
    rustup toolchain install stable --profile minimal --target "$target"
    if [ "$target" = aarch64-unknown-linux-gnu ]; then
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
    fi
    cargo +stable build --release --locked -p cargo-horizon-mod --target "$target"
    dir=${CARGO_TARGET_DIR:-target}/$target/release
    binary=cargo-horizon-mod; [ -f "$dir/$binary.exe" ] && binary=$binary.exe
    if [ "$run" = true ]; then
      out=$("$dir/$binary" 2>&1 || true)
      case "$out" in
        *"usage: cargo horizon-mod"*) ;;
        *) echo "$out"; echo "error: $binary does not start" >&2; exit 1 ;;
      esac
    fi
    mkdir -p dist
    tar -czf "dist/cargo-horizon-mod-$target.tar.gz" -C "$dir" "$binary" ;;
  publish)
    tag=$CI_COMMIT_TAG
    python3 tools/horizon_mod_binstall.py dist "$tag"
    (cd dist && for file in *.tar.gz; do sha256sum "$file" | cut -d' ' -f1 > "$file.sha256"; done)
    export GH_TOKEN="${GITHUB_RELEASE_TOKEN:?set by the publish environment}"
    # The tag on GitHub first, at this commit: the release is made from it.
    python3 tools/ci/nightly.py push-tag "$CI_COMMIT_SHA" "$tag"
    notes="\`cargo binstall --git https://gitlab.com/horizon-rust/horizon cargo-horizon-mod\`"
    if gh release view "$tag" > /dev/null 2>&1; then
      gh release upload "$tag" dist/* --clobber
    else
      gh release create "$tag" dist/* --verify-tag --latest=false --title "cargo-horizon-mod ${tag#cargo-horizon-mod-v}" \
        --notes "$notes"
    fi ;;
  *) echo "error: unknown step $1" >&2; exit 2 ;;
esac
