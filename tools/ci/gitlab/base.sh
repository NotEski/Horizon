#!/usr/bin/env bash
# Prints the commit this pipeline's change is compared with, or nothing when there is none (a try run, a new branch):
# - a merge request: the target branch's commit its merged result sits on (HEAD^1 of the merged result), else the
#   merge base when the pipeline tests the branch alone. Not the target as it was at the request's last push, which
#   falls behind: main's own changes since then would count as the request's;
# - a push: the commit before it, when this clone has it.
set -euo pipefail
zero=0000000000000000000000000000000000000000
case "${CI_PIPELINE_SOURCE:-}" in
  merge_request_event) echo "${CI_MERGE_REQUEST_TARGET_BRANCH_SHA:-${CI_MERGE_REQUEST_DIFF_BASE_SHA:-}}" ;;
  push)
    before=${CI_COMMIT_BEFORE_SHA:-}
    if [ -n "$before" ] && [ "$before" != "$zero" ] && git cat-file -e "$before^{commit}" 2>/dev/null; then
      echo "$before"
    fi ;;
esac
