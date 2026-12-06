#!/usr/bin/env bash
# Usage: bash "$RUNNER_TEMP/sdk.sh" STEP [LEG]   (a copy, taken from the pipeline's commit before any checkout)
# The exact-build mod SDK, sdk-<commit> on GitHub Releases (.gitlab/ci/sdk.yml), for the Nightly's commit or for a
# prebuilt-game pipeline's (PREBUILT_COMMIT). Ported from prebuilt-game.yml, prebuilt-game-build.yml and
# sdk-publish.yml. Every step reads SDK_COMMIT, SDK_PUBLISH and SDK_NEEDED from the source step's dotenv (sdk.env).
#   source      prebuilt-game only: the Nightly's base rule for PREBUILT_COMMIT, then sdk.env
#   needed      sdk.env for SDK_COMMIT (the Nightly's pick calls it)
#   leg LEG     linux, linux-server, windows or macos: build, smoke, start and pack one exact-host slice
#   index       gather the legs, the API source, the surface diff, sdk.json; validate (sdk-dist/)
#   sign        the release key (SDK_PUBLISH=true, the `release` environment) or a throwaway one
#   verify      the signature as launchers check it, and exactly the SDK's asset set
#   publish     authorize again, then create sdk-<commit> on GitHub (never overwrite one)
#   existing    an SDK already published for the commit: authenticate it instead
set -euo pipefail
step=${1:?usage: sdk.sh STEP [LEG]}

checkout() {  # the commit, from main or a dry-run/* branch
  git fetch --quiet --no-tags origin '+refs/heads/main:refs/remotes/origin/main' \
    '+refs/heads/dry-run/*:refs/remotes/origin/dry-run/*'
  git checkout --quiet --force --detach "$1"
  [ "$(git rev-parse HEAD)" = "$1" ] || { echo "error: not at $1" >&2; exit 1; }
}

# 200: the release exists; 404: it doesn't; anything else stops the pipeline.
sdk_needed() {
  local code
  code=$(curl -sS -o /dev/null -w '%{http_code}' -H 'User-Agent: horizon-ci' \
    "https://api.github.com/repos/${GH_REPO:-horizon-rust/horizon}/releases/tags/sdk-$1")
  case "$code" in 200) echo false ;; 404) echo true ;; *) echo "error: GitHub answered $code" >&2; exit 1 ;; esac
}

publishing() { [ "${DRY_RUN:-true}" = false ] && [ "$CI_COMMIT_REF_NAME" = "$CI_DEFAULT_BRANCH" ]; }

case "$step" in
  needed|source)
    commit=${SDK_COMMIT:-${PREBUILT_COMMIT:-$CI_COMMIT_SHA}}
    [[ "$commit" =~ ^[0-9a-f]{40}$ ]] || { echo "error: $commit is not a full commit SHA" >&2; exit 1; }
    publish=false; publishing && publish=true
    if [ "$step" = source ]; then
      # The judge is the pipeline's own nightly.py (main's, in a publishing pipeline), before the commit is checked out.
      git fetch --quiet --no-tags origin '+refs/heads/main:refs/remotes/origin/main' \
        '+refs/heads/dry-run/*:refs/remotes/origin/dry-run/*'
      DRY_RUN=$([ "$publish" = true ] && echo false || echo true) python3 -E -s tools/ci/nightly.py base "$commit"
      if [ "$publish" = true ]; then
        checkout "$commit"
        python3 tools/prebuilt_game.py authorize "$commit"
      fi
    fi
    # A dry run always builds; a publishing run builds only what isn't published yet.
    needed=true; [ "$publish" = true ] && needed=$(sdk_needed "$commit")
    printf 'SDK_COMMIT=%s\nSDK_PUBLISH=%s\nSDK_NEEDED=%s\n' "$commit" "$publish" "$needed" | tee -a sdk.env
    exit 0 ;;
esac

[ "${SDK_NEEDED:-}" = skip ] && { echo "The Nightly builds nothing tonight"; exit 0; }
: "${SDK_COMMIT:?}" "${SDK_PUBLISH:?}" "${SDK_NEEDED:?}"
tag=sdk-$SDK_COMMIT
if [ "$step" = existing ]; then
  [ "$SDK_NEEDED" = false ] || { echo "The SDK is built in this pipeline"; exit 0; }
  checkout "$SDK_COMMIT"
  python3 tools/ci/nightly.py require-sdk "$SDK_COMMIT"
  exit 0
fi
[ "$SDK_NEEDED" = true ] || { echo "sdk-$SDK_COMMIT is already published: nothing to build"; exit 0; }
version=$(tr -d '[:space:]' < tools/ci/rust-version)

case "$step" in
  leg)
    leg=${2:?usage: sdk.sh leg LEG}
    case "$leg" in
      linux) target=x86_64-unknown-linux-gnu server="" ;;
      linux-server) target=x86_64-unknown-linux-gnu server=--server ;;
      windows) target=x86_64-pc-windows-gnu server="" ;;
      macos) target=aarch64-apple-darwin server="" ;;
      *) echo "error: unknown leg $leg" >&2; exit 2 ;;
    esac
    checkout "$SDK_COMMIT"
    python=python3; command -v python3 > /dev/null || python=python
    if [ "$leg" = macos ]; then
      # As the Nightly's Mac legs: a fresh cargo home, no cargo configuration from outside the checkout, no cache.
      unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_INCREMENTAL
      out=$(/usr/bin/python3 -I -S "$RUNNER_TEMP/cargo_isolation.py" "$CI_PROJECT_DIR") || { printf '%s\n' "$out"; exit 1; }
      [ "${out##*$'\n'}" = "cargo isolation: clean" ] || { printf '%s\n' "$out"; exit 1; }
      export CARGO_HOME="$RUNNER_TEMP/cargo-home"
      trap 'rm -rf "$RUNNER_TEMP/cargo-home"' EXIT
    fi
    rustup toolchain install "$version-$target" --profile minimal
    export RUSTUP_TOOLCHAIN=$version-$target
    rustc -vV | grep -Fx "host: $target"
    # The `cargo rustc --timings` report on dry runs only: cargo fails a build that can't write it.
    [ "$SDK_PUBLISH" = true ] || export HORIZON_SDK_TIMINGS=1
    $python tools/prebuilt_game.py build prebuilt $server
    $python tools/prebuilt_game.py smoke prebuilt
    $python tools/prebuilt_game.py start prebuilt
    $python tools/prebuilt_game.py exports prebuilt
    $python tools/prebuilt_game.py pack prebuilt "sdk-legs/$leg"
    if [ -f target/prebuilt/cargo-timings/cargo-timing.html ]; then
      mkdir -p sdk-timings && cp target/prebuilt/cargo-timings/cargo-timing.html "sdk-timings/$leg.html"
    fi ;;
  index)
    checkout "$SDK_COMMIT"
    if [ "$SDK_PUBLISH" = true ]; then python3 tools/prebuilt_game.py authorize "$SDK_COMMIT"; fi
    rm -rf sdk-dist && mkdir -p sdk-dist
    python3 tools/prebuilt_game.py gather sdk-legs sdk-dist
    api="$RUNNER_TEMP/api-source"
    python3 tools/sdk_api_source.py build "$api"
    python3 tools/sdk_api_source.py archive "$api" sdk-dist/api-source.tar.xz
    previous=$(python3 tools/ci/nightly.py sdk-previous "$SDK_COMMIT" previous-surface.json)
    args=()
    if [ -n "$previous" ]; then
      mkdir -p base
      if git cat-file -e "$previous:crates/horizon-mod-vocab/changes" 2>/dev/null; then
        git archive "$previous" crates/horizon-mod-vocab/changes | tar -x -C base
      fi
      cargo run --locked --release -q -p horizon-mod-api-gen --bin horizon-stage -- surface-diff \
        previous-surface.json sdk-dist/surface.json --notes crates/horizon-mod-vocab/changes \
        --base-notes base/crates/horizon-mod-vocab/changes --json surface-diff.json
      test -s surface-diff.json
      args=(--previous "$previous" surface-diff.json)
    fi
    python3 tools/prebuilt_game.py index sdk-dist ${args[@]+"${args[@]}"}
    python3 tools/prebuilt_game.py validate-release sdk-dist "$SDK_COMMIT" ;;
  sign)
    # The pipeline's own commit (main's) signs; nothing of the SDK's commit runs here. The real key signs only a full
    # commit of main.
    if [ "$SDK_PUBLISH" = true ]; then
      git fetch --quiet --no-tags origin '+refs/heads/main:refs/remotes/origin/main'
      git merge-base --is-ancestor "$SDK_COMMIT" refs/remotes/origin/main
    else
      export EPHEMERAL=yes RELEASE_SIGNING_KEY="" RELEASE_SIGNING_KEY_NEXT=""
    fi
    bash tools/ci/sign_release.sh "$tag" sdk-dist/* ;;
  verify)
    checkout "$SDK_COMMIT"
    key=(); [ "$SDK_PUBLISH" = true ] || key=(--key "$(cat sdk-dist/ephemeral.pub)")
    rm -f sdk-dist/ephemeral.pub
    cargo run --locked --quiet -p horizon-release-sign -- verify --repository "${GH_REPO:-horizon-rust/horizon}" \
      --tag "$tag" ${key[@]+"${key[@]}"} sdk-dist
    expected=$(python3 tools/ci/nightly.py sdk-assets | sort)
    actual=$(ls sdk-dist | sort)
    [ "$expected" = "$actual" ] || { echo "error: the SDK's asset set is incomplete or has extra files" >&2; exit 1; }
    [ "$SDK_PUBLISH" = true ] || echo "Validated $tag with a throwaway key; no release or tag was written." ;;
  publish)
    [ "$SDK_PUBLISH" = true ] || { echo "A dry run publishes nothing"; exit 0; }
    export GH_TOKEN="${GITHUB_RELEASE_TOKEN:?set by the publish environment}"
    checkout "$SDK_COMMIT"
    python3 tools/prebuilt_game.py authorize "$SDK_COMMIT"
    rm -f sdk-dist/ephemeral.pub
    if [ "$(sdk_needed "$SDK_COMMIT")" = false ]; then
      # Never overwrite an exact-build SDK, even on a forced rebuild or a concurrent publication.
      python3 tools/ci/nightly.py require-sdk "$SDK_COMMIT"
    else
      # The commit must be on GitHub before a release can name it: pushed there as the release's own tag.
      python3 tools/ci/nightly.py push-tag "$SDK_COMMIT" "$tag"
      gh release create "$tag" sdk-dist/* --verify-tag --prerelease --latest=false \
        --title "Mod SDK ${SDK_COMMIT:0:10}" \
        --notes "Exact-build SDK for $SDK_COMMIT; sdk.json inventories every asset and SHA256SUMS is signed for $tag."
    fi ;;
  *) echo "error: unknown step $step" >&2; exit 2 ;;
esac
