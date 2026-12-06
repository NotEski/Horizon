#!/usr/bin/env bash
# verify (which parts run): tools/ci/rust_changes.py's answers, written to scope.env (a dotenv report every verify
# part reads), so a change that doesn't reach a part ends that part at its first line.
#   VERIFY_RUST                 format, lint, the server build and the Rust tests (a merge request asks)
#   VERIFY_LAUNCHER             the launcher's workspace (a merge request, or a push's range)
#   VERIFY_MOD_API              the mod API comparison (a merge request asks)
#   VERIFY_WINDOWS_WASM_CACHE   the focused Windows test (a merge request asks)
# Each answer is exactly `true` or `false`; no answer (a question not asked here) means the part runs; anything else
# fails this job, and so the pipeline.
set -euo pipefail
answers=$(mktemp)
zero=0000000000000000000000000000000000000000
if [ "${CI_PIPELINE_SOURCE:-}" = merge_request_event ] && [ "${CI_MERGE_REQUEST_EVENT_TYPE:-}" != merge_train ]; then
  base=${CI_MERGE_REQUEST_DIFF_BASE_SHA:?}
  python3 tools/ci/rust_changes.py "$base" "$CI_COMMIT_SHA" > "$answers"
  python3 tools/ci/rust_changes.py --launcher "$base" "$CI_COMMIT_SHA" | sed 's/^required=/launcher=/' >> "$answers"
elif [ "${CI_PIPELINE_SOURCE:-}" = push ]; then
  base=${CI_COMMIT_BEFORE_SHA:-}
  if [ -z "$base" ] || [ "$base" = "$zero" ] || ! git cat-file -e "$base^{commit}" 2>/dev/null; then
    echo "No earlier commit to compare with: the launcher is checked"
  else
    python3 tools/ci/rust_changes.py --launcher "$base" "$CI_COMMIT_SHA" | sed 's/^required=/launcher=/' >> "$answers"
  fi
fi
answer() { sed -n "s/^$1=//p" "$answers" | tail -1; }
: > scope.env
for pair in "VERIFY_RUST=$(answer required)" "VERIFY_LAUNCHER=$(answer launcher)" "VERIFY_MOD_API=$(answer mod_api)" \
  "VERIFY_WINDOWS_WASM_CACHE=$(answer windows_wasm_cache)"; do
  name=${pair%%=*} value=${pair#*=}
  case "$value" in
    true | false) ;;
    '') value=true ;;
    *) echo "error: $name: '$value' is neither true nor false"; exit 1 ;;
  esac
  echo "$name=$value" | tee -a scope.env
done
