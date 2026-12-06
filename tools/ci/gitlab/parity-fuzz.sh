#!/usr/bin/env bash
# parity-fuzz (.gitlab/ci/parity.yml): the scenario fuzzer (tools/parity_fuzz.py, docs/parity-workflow.md#fuzzing-scenarios)
# on the game runner, against its own vanilla data: the game in the fast profile, a smoke run, FUZZ_SLICES slices of
# FUZZ_FAMILY side by side (FUZZ_COUNT seeds each from FUZZ_SEED, or one slice per seed of FUZZ_SEEDS), then their
# groups merged into one table (parity-fuzz/merged.txt). A slice that found differences is a result; one that compared
# nothing fails the job.
set -euo pipefail
fail() { echo "error: $1" >&2; exit 1; }
case "$FUZZ_FAMILY" in commands|items|blockdata|persist|spawn|shulker|retype) ;; *) fail "no such family" ;; esac
[[ "$FUZZ_SHRINK_ROUNDS" =~ ^[0-6]$ ]] || fail "FUZZ_SHRINK_ROUNDS is not a number from 0 to 6"
if [ -n "${FUZZ_SEEDS:-}" ]; then
  [[ "$FUZZ_SEEDS" =~ ^[0-9]{1,8}(,[0-9]{1,8}){0,63}$ ]] || fail "FUZZ_SEEDS is not a list of at most 64 numbers"
  which=(--seeds "$FUZZ_SEEDS")
  planned=$(tr ',' '\n' <<< "$FUZZ_SEEDS" | wc -l)
else
  [[ "$FUZZ_SEED" =~ ^[0-9]{1,8}$ && "$FUZZ_COUNT" =~ ^[1-9][0-9]{0,2}$ && "$FUZZ_SLICES" =~ ^[1-8]$ ]] ||
    fail "FUZZ_SEED, FUZZ_COUNT (1 to 400) or FUZZ_SLICES (1 to 8) is not a number in its range"
  [ "$FUZZ_COUNT" -le 400 ] || fail "at most 400 seeds a slice"
  which=(--seed "$(( 10#$FUZZ_SEED ))" --count "$FUZZ_COUNT" --slices "$FUZZ_SLICES")
  planned=$FUZZ_SLICES
fi
ordinary=()
[ "$FUZZ_ORDINARY" != true ] || ordinary=(--ordinary)

mapfile -t build < <(python3 -I -c 'import sys; sys.path.insert(0, "tools"); import fast_bins; print("\n".join(fast_bins.command("horizon-client")))')
"${build[@]}"
game="${CARGO_TARGET_DIR:-target}/fast/horizon-client"
bash tools/ci/vanilla-data.sh
python3 tools/parity_fuzz.py --smoke --binary "$game" --work-dir "$PWD/.local/parity-fuzz-smoke"
out=parity-fuzz/results
status=0
python3 tools/parity_fuzz_probe.py slices --binary "$game" --out "$out" --family "$FUZZ_FAMILY" "${which[@]}" \
  --shrink-rounds "$FUZZ_SHRINK_ROUNDS" "${ordinary[@]}" || status=$?
mapfile -d '' found < <(find "$out" -name found.json -print0 2> /dev/null | sort -z)
[ "${#found[@]}" -gt 0 ] || fail "no slice left a result"
python3 tools/parity_fuzz_probe.py merge --expect "$planned" "${found[@]}" > parity-fuzz/merged.txt || status=1
head -200 parity-fuzz/merged.txt
exit "$status"
