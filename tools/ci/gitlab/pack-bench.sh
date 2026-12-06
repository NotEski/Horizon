#!/usr/bin/env bash
# The pack load bench (.gitlab/ci/crates.yml, pack-bench): crates/horizon-client-render/examples/pack_load_bench.rs on
# the branch, then on PACK_BENCH_BASE (default main) with the branch's copy of the bench, on the same runner, so a
# merge request can show its numbers next to main's. Writes pack-bench.md. PACK_BENCH_SCALE multiplies the pack sizes.
set -euo pipefail
base=${PACK_BENCH_BASE:-main} scale=${PACK_BENCH_SCALE:-1}
# One source ref or SHA: no destination (`:`), no second ref, no option, no forced update (`+`).
[[ "$base" =~ ^[A-Za-z0-9][A-Za-z0-9._/-]*$ ]] || { echo "error: PACK_BENCH_BASE must be one ref or commit SHA" >&2; exit 1; }
[[ "$scale" =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo "error: PACK_BENCH_SCALE must be a number" >&2; exit 1; }
git fetch --quiet --no-tags origin -- "$base"
[ "$(wc -l < "$(git rev-parse --git-path FETCH_HEAD)")" -eq 1 ]
base_sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}')
rustup toolchain install stable --profile minimal
cargo run --profile fast -p horizon-client-render --example pack_load_bench -- --scale "$scale" > head.md
worktree="$RUNNER_TEMP/base"
git worktree add --detach "$worktree" "$base_sha"
trap 'git worktree remove --force "$worktree" || true' EXIT
cp crates/horizon-client-render/examples/pack_load_bench.rs "$worktree/crates/horizon-client-render/examples/"
# A bench row that times a function the base lacks keeps it from building there: then the branch's own rows compare.
(cd "$worktree" && cargo run --profile fast -p horizon-client-render --example pack_load_bench -- --scale "$scale") \
  > base.md || echo "The bench does not build on the base." > base.md
{
  echo "### Branch ($(git rev-parse --short HEAD))"; cat head.md
  echo; echo "### Base ($base, $(git rev-parse --short "$base_sha"))"; cat base.md
} | tee pack-bench.md
