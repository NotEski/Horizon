#!/usr/bin/env bash
# verify (tree and Python tests): what reaches Git, the layers and addresses, the nested lock files, then the Python
# tests one module per process (tools/ci/unittest_parallel.py). A merge request or a merge train reads only its own
# commits; a push to main that no merge train verified reads the whole history reachable from HEAD.
set -euo pipefail
base=$(bash tools/ci/gitlab/base.sh)
python3 tools/check_public_tree.py
if [ "${CI_PIPELINE_SOURCE:-}" = merge_request_event ]; then
  python3 tools/check_public_tree.py --range "${CI_MERGE_REQUEST_DIFF_BASE_SHA:?}..${CI_MERGE_REQUEST_SOURCE_BRANCH_SHA:-$CI_COMMIT_SHA}"
else
  python3 tools/check_public_tree.py --history
fi
# docs/layers.md: a crate depends only on its own layer or a lower one; today's exceptions only shrink. On a merge
# request the next two compare with the target branch (base.sh); elsewhere they check the whole tree.
mr_base=""; [ "${CI_PIPELINE_SOURCE:-}" = merge_request_event ] && mr_base=$base
python3 tools/check_layers.py ${mr_base:+--base "$mr_base"}
python3 tools/check_addresses.py ${mr_base:+--base "$mr_base"}
# A nested workspace's Cargo.lock goes stale when a crate it reaches outside its folder changes its dependencies
# (tools/ci/nested_locks.py); it runs only when a resolution input changed against the base. No base: it runs.
python3 tools/ci/nested_locks.py ${base:+--base "$base"}
python3 tools/ci/unittest_parallel.py
