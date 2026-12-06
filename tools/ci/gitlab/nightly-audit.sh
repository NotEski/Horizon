#!/usr/bin/env bash
# The nightly audit (.gitlab/ci/parity.yml, nightly-audit): every harness on main, then GitLab issues for those that
# regressed (tools/ci/parity_issues.py). Failing harnesses are reported there, not as a failed job; DRY_RUN=true only
# prints what it would do with issues. Reaching the issues step means the audit ran to the end (--complete): a cancelled
# or timed-out job never gets there.
set -euo pipefail
export PARITY_HOSTS=''
bash tools/ci/vanilla-data.sh
since=$(date +%Y-%m-%dT%H:%M:%S)
set +e
python3 tools/parity.py --all --timeout 3000 2>&1 | tee "$RUNNER_TEMP/audit.log"
code=${PIPESTATUS[0]}
set -e
mkdir -p nightly-parity-logs
if [ "$code" != 0 ] || grep -q '^KNOWN FAILING .*: failed again' "$RUNNER_TEMP/audit.log"; then
  cp -R .local/parity-runner/logs/. nightly-parity-logs/ 2>/dev/null || true
fi
echo "tools/parity.py exited $code"
flags=(--complete)
[ "${DRY_RUN:-true}" = false ] || flags+=(--dry-run)
python3 tools/ci/parity_issues.py --since "$since" "${flags[@]}"
