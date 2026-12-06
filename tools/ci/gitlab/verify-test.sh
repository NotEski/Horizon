#!/usr/bin/env bash
# verify (Rust tests): the workspace's libraries, binaries and integration tests, then doc tests; not the examples,
# which verify-lint's clippy type-checks and the parity jobs build and run. With TESTED=true (main's push of a commit a
# merge train verified) it only builds, with the same arguments, so the build folder keeps main's build.
# The build is done and Cargo holds no lock while tests run, so the three test phases share the cores: the unit and
# integration binaries 4 at a time (tools/ci/run_test_binaries.py, which lists them with the same arguments), the
# content-root tests (#[ignore]d; without the prepared vanilla data they pass at once) and the doc tests beside them.
set -euo pipefail
timings=()
[ "${CI_COMMIT_BRANCH:-}" = "${CI_DEFAULT_BRANCH:-main}" ] && timings=(--timings)
cargo +stable test --locked --workspace --lib --bins --tests --no-run ${timings[@]+"${timings[@]}"}
[ "${TESTED:-false}" = true ] && exit 0
logs="$RUNNER_TEMP/test-phases"
mkdir -p "$logs"
python3 tools/ci/run_test_binaries.py --jobs 4 -- cargo +stable test --locked --workspace --lib --bins --tests \
  > "$logs/unit.log" 2>&1 &
unit=$!
cargo +stable test --locked --workspace --lib --bins --tests mod_content::tests:: -- --ignored \
  > "$logs/content-root.log" 2>&1 &
content=$!
cargo +stable test --locked --workspace --doc > "$logs/doc.log" 2>&1 &
doc=$!
status=0
for phase in unit:$unit content-root:$content doc:$doc; do
  name=${phase%%:*}
  if wait "${phase#*:}"; then
    echo "== $name tests passed"
  else
    echo "error: the $name tests failed"
    status=1
  fi
  cat "$logs/$name.log"
done
exit $status
