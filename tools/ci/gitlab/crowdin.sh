#!/usr/bin/env bash
# The translation sync (docs/translations.md, "Crowdin"; .gitlab/ci/scheduled.yml, crowdin) with the Crowdin CLI:
# main's English text goes up when it changes (a push), the project's translations come down nightly (the schedule)
# as one merge request from l10n/crowdin, and the strings a proofreader approved are recorded as reviewed in
# tools/lang_review/game. By hand, CROWDIN_MODE says which half (upload, download, both); CROWDIN_UPLOAD_TRANSLATIONS
# sends the repository's translations up on a first run, CROWDIN_ALLOW_WITHDRAWALS lets the import take back more
# review marks than one run may. The crowdin environment holds CROWDIN_PROJECT_ID, CROWDIN_PERSONAL_TOKEN and the
# GITLAB_TOKEN that pushes the branch and opens the merge request.
set -euo pipefail
case "$CI_PIPELINE_SOURCE" in
  push) mode=upload ;;
  schedule) mode=download ;;
  *) mode=${CROWDIN_MODE:-both} ;;
esac
english=crates/horizon-client/assets/horizon/lang/en_us.json
if [ "$mode" != download ]; then
  # Crowdin reads translations from crowdin.yml's `translation` folder, empty on a fresh checkout: the repository's own
  # text is staged first, in a folder of its own, so a language the download carries nothing for can't keep it.
  python3 tools/crowdin_import.py --stage --stage-dir l10n/game-staged
  crowdin upload sources --config crowdin.yml --no-progress
  if [ "${CROWDIN_UPLOAD_TRANSLATIONS:-false}" = true ]; then
    crowdin upload translations --config crowdin.yml --no-progress -s "$english" \
      -t 'l10n/game-staged/%locale_with_underscore%.json'
  fi
fi
[ "$mode" != upload ] || exit 0
# Without --skip-untranslated-strings Crowdin writes the English sentence into every untranslated string, and the
# import would replace translations with English (tools/crowdin_import.py guards that too).
crowdin download --config crowdin.yml --no-progress --skip-untranslated-strings
crowdin download --config .gitlab/crowdin-approved.yml --no-progress --skip-untranslated-strings --export-only-approved
withdrawals=(); [ "${CROWDIN_ALLOW_WITHDRAWALS:-false}" = true ] && withdrawals=(--allow-withdrawals)
python3 tools/crowdin_import.py --check
python3 tools/crowdin_import.py --translations l10n/game --approved l10n/game-approved ${withdrawals[@]+"${withdrawals[@]}"}
python3 tools/lang_coverage.py --summary
git add crates/horizon-client/assets/horizon/lang tools/lang_review/game tools/lang_review/crowdin
# Staged, because a record file the import newly wrote is untracked and `git diff` skips it.
if git diff --cached --quiet; then echo "No translation changed, so no merge request"; exit 0; fi
git -c user.name="Horizon CI" -c user.email=ci@playhorizon.dev commit --quiet -m "tooling: translations from Crowdin"
python3 - <<'PY'
import os
import sys
sys.path.insert(0, "tools/ci")
import gitlab_api
import nightly_set
branch, title = "l10n/crowdin", "tooling: translations from Crowdin"
sha = nightly_set.out("rev-parse", "HEAD")
if not nightly_set.push(sha, branch, os.environ["GITLAB_TOKEN"], force=True):
    sys.exit(f"could not push {branch}")
body = (f"Translations from [Crowdin](https://crowdin.com/project/horizon-client), written by `tools/crowdin_import.py` "
        f"in {os.environ.get('CI_JOB_URL', 'a local run')}. The text comes from the project; the reviewed marks are its "
        "proofreading (docs/translations.md, \"Crowdin\"). Only translations change here.")
opened = gitlab_api.pages("merge_requests", state="opened", source_branch=branch, target_branch="main")
if opened:
    gitlab_api.put(f"merge_requests/{opened[0]['iid']}", {"title": title, "description": body})
    print(f"updated !{opened[0]['iid']}")
else:
    made = gitlab_api.post("merge_requests", {"source_branch": branch, "target_branch": "main", "title": title,
                                              "description": body, "remove_source_branch": "true"})
    print(f"opened !{made['iid']}")
PY
