#!/usr/bin/env bash
# Usage: bash tools/ci/gitlab/nightly.sh STEP
# The Nightly's own steps (.gitlab/ci/nightly.yml), from the pipeline's commit (main's on a real run); the game legs
# are tools/ci/gitlab/game-build.sh and the SDK tools/ci/gitlab/sdk.sh. Ported from nightly-build.yml.
#   pick       nightly.py pick: nightly.env (PICK_*, then the SDK's SDK_*), nightly-notes.md, the source archive
#   sdk-index  the exact build's authenticated SDK index (dist/sdk.json)
#   sign       SHA256SUMS for the channel (SHA256SUMS.sig) and for this build (SHA256SUMS.v2.sig); the `release`
#              environment's key on a real run, a throwaway one on a dry run
#   publish    the signatures as launchers check them, the gate, then the `nightly` pre-release on GitHub
#   cleanup    a dry run's own nightly/dry-run-<pipeline>-<job> branch, deleted
# A run is real only with DRY_RUN=false on the default branch.
set -euo pipefail
step=${1:?usage: nightly.sh STEP}
dry=true
[ "${DRY_RUN:-true}" = false ] && [ "$CI_COMMIT_REF_NAME" = "$CI_DEFAULT_BRANCH" ] && dry=false
[ "$step" = pick ] || [ "$step" = cleanup ] || [ "${PICK_BUILD:-}" = true ] || { echo "Nothing to build tonight"; exit 0; }

case "$step" in
  pick)
    export NIGHTLY_DOTENV="$CI_PROJECT_DIR/nightly.env"
    : > "$NIGHTLY_DOTENV"
    force=""; { [ "${FORCE:-false}" = true ] || [ "$dry" = true ]; } && force=--force
    DRY_RUN=$dry python3 tools/ci/nightly.py pick $force
    # shellcheck disable=SC1090
    . "$NIGHTLY_DOTENV"
    cat nightly-notes.md
    if [ "$dry" = false ]; then
      # Older than 7 days, but never the newest build or one a published Nightly points to (Ludovic, 2026-10-27).
      python3 tools/ci/nightly.py prune-builds --days 7
    fi
    if [ "${PICK_BUILD:-}" = true ]; then
      mkdir -p dist
      git archive --format=tar.gz --prefix="horizon-${PICK_SHA:0:7}/" -o dist/horizon-source.tar.gz "$PICK_SHA"
      rm -f sdk.env
      SDK_COMMIT=$PICK_SHA bash tools/ci/gitlab/sdk.sh needed
      cat sdk.env >> "$NIGHTLY_DOTENV"
    else
      echo "SDK_NEEDED=skip" >> "$NIGHTLY_DOTENV"
    fi ;;
  sdk-index)
    mkdir -p dist
    if [ "$dry" = true ]; then
      # The SDK jobs already verified the whole dry-run release with its throwaway key.
      cp sdk-dist/sdk.json dist/sdk.json
    else
      python3 tools/ci/nightly.py require-sdk "$PICK_SHA"
      python3 tools/ci/nightly.py sdk-index "$PICK_SHA" dist/sdk.json
    fi ;;
  sign)
    # main's sign_release.sh hashes the archives and signs with the machine's OpenSSL: nothing built here runs.
    [ "$dry" = true ] && export EPHEMERAL=yes RELEASE_SIGNING_KEY="" RELEASE_SIGNING_KEY_NEXT=""
    export ALSO_FOR="nightly-$PICK_DATE-$PICK_SHORT"
    files=(dist/horizon-linux-x86_64.tar.gz dist/horizon-windows-x64.zip)
    # Windows ARM64, musl and Intel macOS may fail without holding the Nightly: then they are left out.
    for optional in horizon-windows-arm64.zip horizon-linux-musl-x86_64.tar.gz horizon-macos-x64.zip; do
      if [ -f "dist/$optional" ]; then files+=("dist/$optional")
      else echo "warning: $optional is missing: SHA256SUMS goes out without it"; fi
    done
    files+=(dist/horizon-macos-arm64.zip dist/horizon-server-linux-x86_64.tar.gz dist/horizon-source.tar.gz
            dist/sdk.json)
    bash tools/ci/sign_release.sh nightly "${files[@]}" ;;
  publish)
    key=(); [ "$dry" = true ] && key=(--key "$(cat dist/ephemeral.pub)")
    repo=${GH_REPO:-horizon-rust/horizon}
    cargo run --locked --quiet -p horizon-release-sign -- verify --repository "$repo" --tag nightly --publishing \
      ${key[@]+"${key[@]}"} dist
    # The version's own signature, which current launchers require: the title below names the same version.
    cargo run --locked --quiet -p horizon-release-sign -- verify --repository "$repo" \
      --tag "nightly-$PICK_DATE-$PICK_SHORT" --signature SHA256SUMS.v2.sig --publishing ${key[@]+"${key[@]}"} dist
    # Right before publishing: an issue labelled release-blocker while the builds ran still holds it. A dry run only
    # says what a real run would do.
    if ! python3 tools/release_train.py gate --kind game --smoke dist/smoke-test.json --blockers; then
      [ "$dry" = true ] || { echo "error: nothing published" >&2; exit 1; }
      echo "warning: a real run would publish nothing"
    fi
    if [ "$dry" = true ]; then
      echo "Would publish the Nightly at $PICK_SHA ($PICK_SOURCE)"
      ls -l dist
      exit 0
    fi
    export GH_TOKEN="${GITHUB_RELEASE_TOKEN:?set by the publish environment}"
    [ "${PICK_SHA:0:7}" = "$PICK_SHORT" ] || { echo "error: the build's commit isn't the one signed" >&2; exit 1; }
    python3 tools/ci/nightly.py require-sdk "$PICK_SHA"
    # The commit on GitHub first, as nightly-source/<date>-<short>: the release below targets it.
    python3 tools/ci/nightly.py keep-source "$PICK_SHA" "$PICK_DATE"
    python3 tools/ci/nightly.py rotate
    assets=("dist/horizon-linux-x86_64.tar.gz#Game files the launcher installs (Nightly): Linux (horizon-linux-x86_64.tar.gz)")
    [ -f dist/horizon-linux-musl-x86_64.tar.gz ] \
      && assets+=("dist/horizon-linux-musl-x86_64.tar.gz#Game files for musl Linux (horizon-linux-musl-x86_64.tar.gz)")
    assets+=("dist/horizon-windows-x64.zip#Game files the launcher installs (Nightly): Windows (horizon-windows-x64.zip)")
    # Without its ARM64 archive, ARM64 launchers install the x64 build.
    [ -f dist/horizon-windows-arm64.zip ] \
      && assets+=("dist/horizon-windows-arm64.zip#Game files the launcher installs (Nightly): Windows ARM64 (horizon-windows-arm64.zip)")
    assets+=("dist/horizon-macos-arm64.zip#Game files the launcher installs (Nightly): macOS on Apple Silicon (horizon-macos-arm64.zip)")
    # Without it, Intel Macs keep their build.
    [ -f dist/horizon-macos-x64.zip ] \
      && assets+=("dist/horizon-macos-x64.zip#Game files the launcher installs (Nightly): macOS on Intel (horizon-macos-x64.zip)")
    assets+=("dist/horizon-server-linux-x86_64.tar.gz#Nightly dedicated server for Linux (horizon-server-linux-x86_64.tar.gz)"
             "dist/horizon-source.tar.gz#Source of this Nightly, commit ${PICK_SHA:0:7} (horizon-source.tar.gz; kept for good as the tag $PICK_SOURCE_TAG)"
             dist/sdk.json dist/SHA256SUMS dist/SHA256SUMS.sig dist/SHA256SUMS.v2.sig dist/smoke-test.json)
    python3 tools/ci/nightly.py require-sdk "$PICK_SHA"
    # A pre-release, never GitHub's latest: the latest stays the last vX.Y.Z, which launchers from before the
    # Nightly-only switch keep.
    gh release create nightly --prerelease --latest=false --target "$PICK_SHA" \
      --title "Nightly $PICK_DATE · ${PICK_SHA:0:7}" --notes-file nightly-notes.md "${assets[@]}"
    python3 tools/ci/nightly.py prune --days 7 ;;
  cleanup)
    # Only that exact name, which pick reports right after pushing it, and only if it carries this pipeline's id.
    name=${PICK_PUSHED:-}
    [ -n "$name" ] || { echo "No dry-run branch was pushed"; exit 0; }
    [[ "$name" =~ ^nightly/dry-run-${CI_PIPELINE_ID}-[0-9]+$ ]] || { echo "error: not this pipeline's branch: $name" >&2; exit 1; }
    python3 tools/ci/gitlab_api.py delete-branch "$name" ;;
  *) echo "error: unknown step $step" >&2; exit 2 ;;
esac
