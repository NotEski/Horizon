#!/usr/bin/env bash
# Prints `true` when this is main's push of a commit a merge train pipeline already verified, else `false`. Main
# moves to the exact commit its merge train pipeline tested, so that commit's push pipeline would repeat a finished,
# green verify: the parts then only build, so the build folders keep main's build. An API error counts as not tested.
if [ "${CI_PIPELINE_SOURCE:-}" = push ] && [ "${CI_COMMIT_BRANCH:-}" = "${CI_DEFAULT_BRANCH:-main}" ] &&
  python3 tools/ci/gitlab_api.py merge-train-passed "$CI_COMMIT_SHA" >&2; then
  echo true
else
  echo false
fi
