#!/usr/bin/env bash
# The game's release train (.gitlab/ci/release.yml): tools/release_train.py decides whether a Nightly goes out now,
# and on main with DRY_RUN=false starts the nightly-build pipeline on the commit it decided. A dry run (the default,
# and every run off main) decides for this pipeline's commit and starts nothing.
set -euo pipefail
dry=true
if [ "${DRY_RUN:-true}" = false ] && [ "${CI_COMMIT_BRANCH:-}" = "$CI_DEFAULT_BRANCH" ]; then dry=false; fi
head=""
[ "$dry" = false ] || head=$CI_COMMIT_SHA
force=""
[ "${FORCE:-false}" != true ] || force=--force
export RELEASE_TRAIN_DOTENV="$RUNNER_TEMP/decision.env"
: > "$RELEASE_TRAIN_DOTENV"
python3 tools/release_train.py decide --kind game ${head:+--head "$head"} $force | tee decision.json
. "$RELEASE_TRAIN_DOTENV"
if [ "$RELEASE" = true ] && [ "$dry" = false ]; then
  python3 tools/ci/gitlab_api.py trigger HORIZON_PIPELINE=nightly-build "NIGHTLY_BASE=$RELEASE_HEAD" \
    "NIGHTLY_URGENT=$RELEASE_URGENT" DRY_RUN=false
  echo "Started the nightly-build pipeline on ${RELEASE_HEAD:0:9}"
fi
