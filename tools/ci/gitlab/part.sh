#!/usr/bin/env bash
# Usage: tools/ci/gitlab/part.sh ANSWER   (a verify part's first line:
#   bash tools/ci/gitlab/part.sh VERIFY_RUST || { s=$?; [ "$s" = 10 ] && exit 0; exit "$s"; }
# Exits 10 when verify-scope answered exactly `false` for this part: the job then ends green at once, as a part with
# nothing to do. Any other answer, none included, runs the part (exit 0); any other failure (a missing script, no
# argument) fails the job, so these parts never pass without running.
value=$(printenv "${1:?usage: part.sh ANSWER}" || true)
if [ "$value" = false ]; then
  echo "verify-scope: $1=false, this change doesn't reach this part: nothing to do"
  exit 10
fi
exit 0
