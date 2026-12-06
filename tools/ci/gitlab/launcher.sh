#!/usr/bin/env bash
# Usage: bash tools/ci/gitlab/launcher.sh STEP [LEG]   (build: a copy beside launcher-smoke.sh, taken before checkout)
# The launcher's release (.gitlab/ci/launcher.yml, docs/release-flow.md), ported from launcher.yml:
#   decide     tools/release_train.py decides; launcher.env: LAUNCHER_RELEASE, LAUNCHER_REAL, LAUNCHER_TAG,
#              LAUNCHER_VERSION, LAUNCHER_HEAD. A dry run (and a launcher branch's push) builds whatever the decision.
#   build LEG  linux, macos, macos-x64, windows or windows-arm64: test, build, check and package into launcher/out/
#   sign       SHA256SUMS(.sig) over every archive: the `release` environment's key on a real run, else a throwaway one
#   release    the notes and the signature, checked as launchers check it (notes/, on every run)
#   publish    the GitHub release, never marked latest (the `publish` environment's token)
# A run is real only on the default branch: a push there that changes the launcher, or HORIZON_PIPELINE=launcher with
# DRY_RUN=false (the 10-minute schedule, or by hand).
set -euo pipefail
step=${1:?usage: launcher.sh STEP [LEG]}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

if [ "$step" = decide ]; then
  real=false
  if [ "$CI_COMMIT_REF_NAME" = "$CI_DEFAULT_BRANCH" ]; then
    { [ "$CI_PIPELINE_SOURCE" = push ] || [ "${DRY_RUN:-true}" = false ]; } && real=true
  fi
  export RELEASE_TRAIN_DOTENV="$RUNNER_TEMP/decision.env"
  : > "$RELEASE_TRAIN_DOTENV"
  args=(decide --kind launcher)
  # A push or a dry run builds its own commit; otherwise main's newest commit with green checks.
  { [ "$CI_PIPELINE_SOURCE" = push ] || [ "$real" = false ]; } && args+=(--head "$CI_COMMIT_SHA")
  [ "${FORCE:-false}" = true ] && args+=(--force)
  python3 tools/release_train.py "${args[@]}" | tee decision.json
  # shellcheck disable=SC1090
  . "$RELEASE_TRAIN_DOTENV"
  version=${RELEASE_TAG#launcher-v}
  version=${version#launcher@}
  release=${RELEASE:-false} head=${RELEASE_HEAD:-}
  [ "$real" = true ] || { release=true head=$CI_COMMIT_SHA; }
  # A launcher branch's push keeps Cargo.toml's version and builds no tag in.
  build_version=$version build_tag=$RELEASE_TAG
  if [ "$CI_PIPELINE_SOURCE" = push ] && [ "$CI_COMMIT_REF_NAME" != "$CI_DEFAULT_BRANCH" ]; then build_version="" build_tag=""; fi
  printf 'LAUNCHER_RELEASE=%s\nLAUNCHER_REAL=%s\nLAUNCHER_TAG=%s\nLAUNCHER_VERSION=%s\nLAUNCHER_HEAD=%s\n' \
    "$release" "$real" "$RELEASE_TAG" "$build_version" "$head" | tee launcher.env
  echo "LAUNCHER_BUILD_TAG=$build_tag" >> launcher.env
  exit 0
fi

[ "${LAUNCHER_RELEASE:-}" = true ] || { echo "No launcher release now"; exit 0; }
tag=$LAUNCHER_TAG
repo=${GH_REPO:-horizon-rust/horizon}
case "$step" in
  build)
    leg=${2:?usage: launcher.sh build LEG}
    target="" binary=horizon-launcher pe_arch="" setup="" mac=false
    case "$leg" in
      linux) asset=horizon-launcher-linux-x86_64.tar.gz ;;
      macos) mac=true asset=horizon-launcher-macos-arm64.zip mac_arch=arm64 ;;
      macos-x64) mac=true target=x86_64-apple-darwin asset=horizon-launcher-macos-x64.zip mac_arch=x64 ;;
      windows) asset=horizon-launcher-windows-x64.zip binary=horizon-launcher.exe pe_arch=x64 setup=horizon-launcher-setup.exe ;;
      windows-arm64) target=aarch64-pc-windows-msvc asset=horizon-launcher-windows-arm64.zip binary=horizon-launcher.exe \
        pe_arch=arm64 setup=horizon-launcher-setup-arm64.exe ;;
      *) echo "error: unknown leg $leg" >&2; exit 2 ;;
    esac
    git fetch --quiet --no-tags origin "$CI_COMMIT_REF_NAME"
    git checkout --quiet --force --detach "$LAUNCHER_HEAD"
    # The C runtime linked in on Windows: without it the launcher asks for VCRUNTIME140.dll.
    [ -n "$pe_arch" ] && export RUSTFLAGS='-C target-feature=+crt-static'
    export HORIZON_LAUNCHER_VERSION=$LAUNCHER_VERSION HORIZON_LAUNCHER_TAG=$LAUNCHER_BUILD_TAG
    python=python3; [ -n "$pe_arch" ] && python=python
    rustup toolchain install stable --profile minimal ${target:+--target "$target"}
    export RUSTUP_TOOLCHAIN=stable
    cd launcher
    # launcher/ is a workspace of its own: its target/ unless the job names one.
    bin=${CARGO_TARGET_DIR:-$PWD/target}/${target:+$target/}release
    features=()
    if [ "$mac" = true ] && ! xcrun metal --version > /dev/null 2>&1; then
      # The Mac has Xcode without the Metal toolchain: GPUI compiles its shaders when the launcher starts.
      features=(--features gpui_platform/runtime_shaders)
    fi
    targets=(); [ -n "$target" ] && targets=(--target "$target")
    lock=""; [ "$mac" = true ] && lock="bash ../tools/ci/compile-lock.sh build --"
    $lock cargo test --release --locked --no-run ${targets[@]+"${targets[@]}"} ${features[@]+"${features[@]}"}
    # Binary and integration tests link the library without cfg(test): every target runs in a scratch home.
    scratch=$(mktemp -d "${RUNNER_TEMP//\\//}/horizon-launcher-tests-XXXXXX")
    (
      export HORIZON_LAUNCHER_HOME="$scratch/launcher" HORIZON_HOME="$scratch/game"
      export HORIZON_LAUNCHER_LOCATION_FILE="$scratch/location.json"
      export XDG_DATA_HOME="$scratch/data" XDG_CONFIG_HOME="$scratch/config"
      export HORIZON_LAUNCHER_TRASH="$scratch/trash" HORIZON_LAUNCHER_CLIPBOARD="$scratch/clipboard"
      export HORIZON_LAUNCHER_DESKTOP="$scratch/desktop" HORIZON_LAUNCHER_NO_SELF_UPDATE=1 HORIZON_NO_AUDIO=1
      # An x64 Windows box builds the ARM64 tests but can't run them.
      if [ "$pe_arch" = arm64 ] && [ "${PROCESSOR_ARCHITECTURE:-}" != ARM64 ]; then exit 0; fi
      cargo test --release --locked ${targets[@]+"${targets[@]}"} ${features[@]+"${features[@]}"}
    )
    rm -rf "$scratch"
    $lock cargo build --release --locked ${targets[@]+"${targets[@]}"} ${features[@]+"${features[@]}"}
    file="$bin/$binary"
    if [ -n "$pe_arch" ]; then
      $python ../tools/check_pe_arch.py "$pe_arch" "$file"
      $python ../tools/test_launcher_dll_search.py "$file"
      $python ../tools/check_imports.py "$file"
    elif [ "$mac" = true ]; then
      others=$(otool -L "$file" | tail -n +2 | awk '{print $1}' | grep -v -E '^(/usr/lib/|/System/Library/)' || true)
      [ -z "$others" ] || { echo "error: links $others" >&2; exit 1; }
    fi
    expected=${HORIZON_LAUNCHER_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
    if [ "$pe_arch" != arm64 ] || [ "${PROCESSOR_ARCHITECTURE:-}" = ARM64 ]; then
      out=$("$file" --version | tr -d '\r')
      echo "$out"
      [ "$out" = "horizon-launcher $expected" ] || { echo "error: expected horizon-launcher $expected" >&2; exit 1; }
      HORIZON_LAUNCHER_TEST_ARCH=$pe_arch bash "$here/launcher-smoke.sh" "$file" "$leg"
    fi
    rm -rf dist out && mkdir -p out
    if [ "$mac" = true ]; then
      # Horizon.app, zipped (self-update) and in a .dmg (installer); Developer ID and notarized on a real run.
      if [ "$LAUNCHER_REAL" = true ] && [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
        KEYCHAIN_ENV="$RUNNER_TEMP/keychain.env" ../packaging/macos/keychain.sh unlock
        set -a; . "$RUNNER_TEMP/keychain.env"; set +a
      fi
      [ "$LAUNCHER_REAL" = true ] || export MACOS_SIGN_IDENTITY=""
      trap '[ -z "${MACOS_SIGN_IDENTITY:-}" ] || ../packaging/macos/keychain.sh lock' EXIT
      python3 -m venv "$RUNNER_TEMP/dmg" && "$RUNNER_TEMP/dmg/bin/pip" install --quiet dmgbuild==1.6.5
      DMGBUILD="$RUNNER_TEMP/dmg/bin/dmgbuild" ../packaging/macos/package.sh "$file" "$expected" out "$mac_arch"
      rm -rf out/Horizon.app
    else
      # Linux: the .tar.gz the launcher updates itself from, and the AppImage players double-click, which replaces
      # itself instead (packaging/linux/appimage.sh, launcher/src/backend.rs).
      [ "$leg" = linux ] && ../packaging/linux/appimage.sh "$file" "$expected" out
      mkdir -p dist && cp "$file" dist/
      case "$asset" in
        *.tar.gz) (cd dist && tar czf "../out/$asset" "$binary") ;;
        *) (cd dist && 7z a "../out/$asset" "$binary" > /dev/null) ;;
      esac
      # Windows: the same binary as the setup, which opens the per-user installer instead of Home.
      [ -n "$setup" ] && cp "$file" "out/$setup"
    fi
    ls -l out ;;
  sign)
    # main's sign_release.sh: the machine's sha256sum and OpenSSL over the archives, nothing else.
    [ "$LAUNCHER_REAL" = true ] || export EPHEMERAL=yes RELEASE_SIGNING_KEY="" RELEASE_SIGNING_KEY_NEXT=""
    bash tools/ci/sign_release.sh "$tag" launcher/out/horizon-launcher-* ;;
  release)
    git fetch --quiet --no-tags origin "$CI_COMMIT_REF_NAME"
    python3 tools/release_train.py notes --kind launcher --tag "$tag" --head "$LAUNCHER_HEAD" --out notes > /dev/null
    cat notes/title.txt notes/body.md
    key=(); [ "$LAUNCHER_REAL" = true ] || key=(--key "$(cat launcher/out/ephemeral.pub)")
    rm -f launcher/out/ephemeral.pub
    cargo run --locked --quiet -p horizon-release-sign -- verify --repository "$repo" --tag "$tag" --publishing \
      ${key[@]+"${key[@]}"} launcher/out
    # The Windows ARM64 build may fail without holding the release: ARM64 launchers then keep their version.
    for file in horizon-launcher-windows-arm64.zip horizon-launcher-setup-arm64.exe; do
      [ -f "launcher/out/$file" ] || echo "warning: $file is missing: this release goes out without it"
    done
    [ "$LAUNCHER_REAL" = true ] || { echo "Would publish $tag at $LAUNCHER_HEAD: $(cat notes/title.txt)"; ls -l launcher/out; } ;;
  publish)
    [ "$LAUNCHER_REAL" = true ] || { echo "A dry run publishes nothing"; exit 0; }
    export GH_TOKEN="${GITHUB_RELEASE_TOKEN:?set by the publish environment}"
    rm -f launcher/out/ephemeral.pub
    # The commit must be on GitHub before a release can name it: pushed there as the release's own tag.
    python3 tools/ci/nightly.py push-tag "$LAUNCHER_HEAD" "$tag"
    # Never marked latest: Horizon's own releases stay the repository's latest.
    gh release create "$tag" --verify-tag --title "$(cat notes/title.txt)" --notes-file notes/body.md --latest=false \
      launcher/out/horizon-launcher-* launcher/out/SHA256SUMS launcher/out/SHA256SUMS.sig ;;
  *) echo "error: unknown step $step" >&2; exit 2 ;;
esac
