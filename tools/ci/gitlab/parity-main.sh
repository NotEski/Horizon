#!/usr/bin/env bash
# parity-main (.gitlab/ci/parity.yml): the harnesses the merges since main's last green parity-main can affect, on the
# Mac mini. Runs one at a time (resource_group parity-main); a run whose commit main has already moved past exits 3
# (an allowed failure, never a pass): the newer push's run tests its merges too. When harnesses fail, the verdict
# runs them again and decides (tools/parity_main.py). What the job keeps: parity-main-artifacts/.
set -euo pipefail
if [ "${CI_PIPELINE_SOURCE:-}" = push ]; then
  main=$(git ls-remote origin refs/heads/main | cut -f1)
  if [ -n "$main" ] && [ "$main" != "$CI_COMMIT_SHA" ]; then
    echo "main has moved on to ${main:0:9}: its own run tests this merge too"
    exit 3
  fi
fi
export PARITY_RUN_ID="$CI_PIPELINE_ID-$CI_JOB_ID" HORIZON_COMPILE_LOCK_ROLE=main PARITY_HOSTS=''
bash tools/ci/vanilla-data.sh
base=$(python3 tools/parity_main.py base)
echo "Merges since $base:"
git log --first-parent --format='  %h %s' "$base..HEAD"
kept=parity-main-artifacts
rm -rf "$kept" && mkdir -p "$kept"
status=0
HORIZON_PARITY_PREBUILD_TIMINGS=1 python3 tools/parity.py --changed "$base" --timeout 2400 || status=$?
cp -R ".local/parity-runner/prebuild-timings-$PARITY_RUN_ID" "$kept/prebuild-timings" 2>/dev/null || true
if [ "$status" = 0 ]; then
  python3 tools/parity_main.py history || true  # a run whose harnesses passed, for the flake history
  exit 0
fi
cp -R .local/parity-runner/logs "$kept/logs" 2>/dev/null || true
# The failed harnesses again, out of the compile turn, within 50 minutes: the run's verdict.
limit=$(command -v timeout || command -v gtimeout || true)
verdict=0
HORIZON_COMPILE_LOCK_ROLE=off ${limit:+$limit 50m} python3 tools/parity_main.py verdict "$base" || verdict=$?
cp ".local/parity-runner/verdict-$PARITY_RUN_ID.json" "$kept/" 2>/dev/null || true
exit "$verdict"
