#!/usr/bin/env bash
# Usage: tools/ci/gitlab/part.sh ANSWER   (in a verify part's script: `bash tools/ci/gitlab/part.sh VERIFY_RUST || exit 0`)
# Exits 1 when verify-scope answered exactly `false` for this part: the job then ends green at once, as a part with
# nothing to do. Any other answer, none included, runs the part.
value=$(printenv "${1:?usage: part.sh ANSWER}" || true)
if [ "$value" = false ]; then
  echo "verify-scope: $1=false, this change doesn't reach this part: nothing to do"
  exit 1
fi
exit 0
