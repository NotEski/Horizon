#!/usr/bin/env bash
# verify (mod API), docs/layers.md#the-mod-api-stays-put: a change to the game or to the generator leaves the generated
# mod API as it was (a new hook or internal passes), and the surface report (tools/ci/surface_report.py) finds no
# break that no note names. A merge request compares with its target branch (base.sh), building that side here: the
# build folder is shared with other merge requests' jobs, so no stored snapshot is trusted. Elsewhere the job only
# builds what the check builds, to keep the folder warm for the merge requests.
set -euo pipefail
if [ "${CI_PIPELINE_SOURCE:-}" != merge_request_event ]; then
  cargo build --locked -p horizon-mod-api-gen --example hook_snapshot
  cargo build --locked -p horizon-mod-api --example wire_layouts
  exit 0
fi
base=$(bash tools/ci/gitlab/base.sh)
status=0
python3 tools/check_mod_api_unchanged.py --base "${base:?}" --allow-added || status=$?
cargo build --locked --quiet -p horizon-mod-api-gen --bin horizon-stage
HORIZON_STAGE_TOOL="$CARGO_TARGET_DIR/debug/horizon-stage" SURFACE_BASE="$base" python3 tools/ci/surface_report.py || status=$?
exit $status
