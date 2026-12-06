#!/usr/bin/env bash
# The vanilla harnesses a merge request can affect (.gitlab/ci/parity.yml, parity), on the game runner. A merged
# results pipeline checks out the merge request merged into main, so main's harness and game fixes apply and selection
# compares with that main: it sees only the merge request's own changes. The frame-identity label adds the pictures
# the change must leave alone.
set -euo pipefail
base=$(bash tools/ci/gitlab/base.sh)
bash tools/ci/vanilla-data.sh
# A head made before OUTPUT_VERSION (#1947) that conflicts with main (a pipeline on the head alone) has no such check.
if [ -f tools/prepare_output.py ] && grep -q OUTPUT_VERSION crates/horizon-prepare/src/lib.rs; then
  python3 tools/prepare_output.py check --cache --base "$base"
fi
python3 tools/gen_version_consts.py --check
export PARITY_HOSTS=''
status=0
python3 tools/parity.py --changed "$base" --timeout 2400 || status=$?  # world_spawn takes ~1480 s on a busy runner
case ",${CI_MERGE_REQUEST_LABELS:-}," in
  *,frame-identity,*) python3 tools/parity.py frame_identity --timeout 2400 || status=1 ;;
esac
exit "$status"
