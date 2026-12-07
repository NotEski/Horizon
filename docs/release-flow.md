# Release flow

How a change gets from a merge request to players: the checks a merge request passes, how it merges, and the
automatic releases that follow. Releases are automatic and frequent so the latest Horizon is always playable.
Since 2026-10-28 Horizon ships only the **Nightly** (Ludovic's decision; the Team proposed it): the batch train builds
a Nightly instead of a `vX.Y.Z` release, it is published once its smoke test passed and no `release-blocker` is open,
and every launcher and `horizon-server update` install it ([Nightly only](#nightly-only)).

The CI is GitLab's (`.gitlab-ci.yml`, `.gitlab/ci/`), on our own runners ([CI runners](ci-runners.md)). Players still
download from GitHub Releases: the publishing jobs make the releases there.

## Merge request checks

A merge request's pipeline (merged results: the merge request merged into main's tip) runs verify's parts on the
CI VPS's checks runners and, when asked, parity on playhorizon's game runner. "Pipelines must succeed" makes the
whole pipeline the check:

| Job | Runs on | What | Time |
| --- | --- | --- | --- |
| `verify-*` (`.gitlab/ci/checks.yml`) | `horizon-checks` (the CI VPS) | One job per part, side by side: `verify-tree` (the public-tree check and the Python tests), `verify-lint` (rustfmt and clippy with warnings denied), `verify-server` (clippy of the server build), `verify-launcher`, `verify-test` (the Rust tests), `verify-mod-api` (the mod API against main). `verify-scope` decides first which parts have work (`tools/ci/rust_changes.py`); a part with nothing to do ends green at its first line (`tools/ci/gitlab/part.sh`). Each Rust part keeps its build folder between runs (`/cache` on the runner) | ~8 min |
| `parity` (`.gitlab/ci/parity.yml`) | `horizon-game` (playhorizon) | Only for a change to a harness, an oracle, a probe or the runner, or with the `run-parity`, `frame-identity` or `full-parity` label: the vanilla harnesses the change can affect (`tools/parity.py --changed <base>`). Other merge requests skip it: [parity-main](#parity-on-main) checks them on main | seconds when nothing is affected; minutes per affected harness |
| `native-clippy-windows`, `verify-windows-wasm-cache` | `horizon-windows-main` | Clippy and the wasm cache tests where they differ on Windows, when the scope says so; main and protected refs only | ~15 min |

Pushes to main run verify's parts and parity-main; the nightly audit covers main's harnesses each night.
`verify-tree` reads only the merge request's own commits (`--range base..head`); a push to main reads the whole
history reachable from `HEAD` (`--history`).

### The parity job

Labels are read when the pipeline starts: add `run-parity`, `full-parity` or `frame-identity`, then run the merge
request's pipeline again (Pipelines tab, "Run pipeline"). A merge request every harness reaches (a crate split moves
files every probe links: #2160 ran all 352 harnesses) carries `full-parity` so a reviewer knows it takes hours.

A merge request that must leave the picture alone (HDR, shader packs) carries the `frame-identity` label: its job also
runs `frame_identity` ([parity-workflow.md](parity-workflow.md)), which no automatic selection picks, since it fails
any change that moves the picture on purpose.

Horizon never downloads the game, so harnesses that compare with vanilla run only where the maintainer's own
copy is: playhorizon's game runner (its Minecraft mounted read-only at `/horizon/shared-source`) and the Mac mini
(parity-main). The game runner keeps its checkout in its build volume, so the probes build incrementally into
`.local/parity-target` and earlier passes stand.

The job tests the merged result, which is what merging would land: harness and game fixes that reached main after the
branch was made apply to it too, and an old branch runs main's runner scripts and selection unless it changes them.
The base for the selection is that main commit (`tools/ci/gitlab/base.sh`), so only the merge request's own changes
count.

1. `tools/ci/runner-env.sh` puts the machine's Python 3.13 and the JDK `research-lock.json` pins on the PATH (the
   game image has both; Homebrew and `java_home` on the Mac), and sccache when the machine has it.
2. `tools/ci/vanilla-data.sh` links `.local/` to the runner's copy of the vanilla data and prepares
   `.local/horizon-client` with the merge request's own `horizon-prepare` once per preparer version (its sources, the
   exporters in `mods/horizon/src/test/java` and `research-lock.json`). The game's sounds, which depend only on the
   Minecraft version, are kept once in `shared-local/sounds/<version>/` and cloned into each preparation (not
   linked: vanilla's packs refuse symbolic links), for the audio harnesses.
   `tools/prepare_output.py check` then compares what was prepared with `crates/horizon-prepare/output-versions.txt`:
   launchers keep a player's prepared resources across releases whose preparer declares the same `OUTPUT_VERSION`
   (`crates/horizon-prepare/src/lib.rs`), so a change to the prepared files fails here until it bumps the number
   and appends the new digest (the error gives both lines).
3. `tools/parity.py --changed <base sha>` picks the harnesses whose traced dependencies (their script, Python
   modules, Java oracles and every Rust source their probes compile) changed since the merge base, plus any
   harness nothing is recorded about yet, and runs those that have no pass for their current inputs. A change to
   `Cargo.lock` or `research-lock.json` affects every harness. Each harness has 40 minutes.

Failed harnesses' logs are kept as the job's artifact for 3 days.

**Platform-specific harnesses.** A harness listed under `linux_only` in `tools/parity_hosts.json` gives
different results on macOS for a reason that is not a Horizon bug (the reason is printed). `parity.py` skips it on
other platforms unless it is named on the command line. Today it holds only `save_roundtrip` (it needs `vscreen`):
`options`, `chunk_generation`, `world_border_render` and `mob_ai`, which once differed on macOS through the
platform's libm, pass on the Mac mini since `horizon_core::jmath` computes what HotSpot computes (checked
2026-10-14).

**Merge requests from forks** run their pipeline in the fork, where our runners aren't. A maintainer who has read the
change runs the pipeline in this project (with `run-parity` for the harnesses); it never reaches the Mac mini or a
secret. After new pushes, run it again.

**playhorizon.** The game runner runs on a server a hosting partner lends the project (Ubuntu, 8 AMD EPYC threads,
30 GB, in Detroit). Its containers get CPUs 4-7 and 16 GB; agents' `tools/remote.sh` runs and benchmarks share CPUs
0-3, so they never slow a merge request's job. The partner can reach the machine, so no job with secrets runs there
and none decides a release (`tests/test_ci_runners.py`). It is also a parity host (`playhorizon` in
`tools/parity_hosts.json`, 3 jobs on CPUs 0-3).

## Merging

Merge requests go through the merge train (merged results), squashed into a single commit titled with the merge
request's title and reference (`kind(area): what changes (!123)`). Main is protected: maintainers merge, nobody
pushes, the pipeline must succeed, and a council member's approval (group `council`) is required for the files
`.gitlab/CODEOWNERS` lists (what builds, signs and ships releases). The merge train runs verify again on the exact
result before it lands (parity is not rerun there).

**Who merges.** The Horizon Team (GitLab group `horizon-team`: kacpherek, levzzz5154, rdbtCVS, Online5277, dezer-x,
NikitaMGrimm) and Ludovic. The orchestrator's agents prove only the risky merge requests (below), so a contributor's
ordinary merge request doesn't wait for them.

**An ordinary merge request merges on CI.** A Team member:

1. reads the whole diff (for a fork, before running its pipeline here: that runs the fork's code on our runners);
2. runs a fork's pipeline in the project, with `run-parity` when it touches gameplay; our own branches run `parity`
   by themselves when it applies;
3. merges once the pipeline passed, nobody's request for changes is open, and every thread has been read (a
   "don't merge" from anyone holds it).

Never merge your own merge request: another Team member reviews and merges it. Never push to, force-push or rebase a
contributor's branch.

**A risky merge request gets the `needs-proof` label** and waits for an agent's local proof (both single-player
paths, `lan_e2e`, a screenshot for anything visible) before it merges. Risky means any of:

- it changes what is saved or loaded (`save.rs`, `entity_nbt.rs`, `block_entity_nbt.rs`, `region.rs`, `datafix/`):
  a bug there damages players' worlds;
- the network or the server thread: `horizon-protocol`, `net.rs`, `remote*.rs`, `lan/`, `lan*.rs`,
  `integrated.rs`, `levels.rs`, `dedicated*`;
- world generation (`worldgen/`): seeds must keep generating the same terrain;
- the launcher's installs and updates, or the mod runtime;
- the harnesses themselves (`tools/test_*_parity.py`, the Java oracles): a wrong harness hides regressions;
- over ~3000 lines of code ([what counts](../CONTRIBUTING.md#merge-requests)), or `parity` failed, was skipped or ran no harness for gameplay code.

Unsure? Add `needs-proof`: it costs a few hours, a broken release costs more.

## Parity on main

Most merge requests merge on verify alone and leave the vanilla harnesses to `parity-main` (`.gitlab/ci/parity.yml`,
`tools/ci/gitlab/parity-main.sh`), which runs them on main a batch of merges at a time, on the Mac mini's runner:

- It starts on every push to main, one run at a time (`resource_group: parity-main`). A run that started always
  finishes; the runs of merges that land meanwhile queue, and each one whose commit main has already moved past ends
  at once with exit 3 (an allowed failure that never counts as a pass), so the newest run takes them all.
- `tools/parity_main.py base` gives the newest commit main contains whose parity-main passed (else the last
  merge's parent), and the run is `tools/parity.py --changed <that commit>`: the union of the harnesses every merge
  since then can affect, once, with every earlier pass reused.
- On a failure, `tools/parity_main.py verdict` decides the run: the failed harnesses (known failing ones aside) run
  again at HEAD on the same build, and the run passes only when they all pass then (a flake, counted as a pass). It
  reads only the list this run's `tools/parity.py` recorded (`PARITY_RUN_ID`, the pipeline and job ids): a batch that
  stopped before recording one fails the run instead of judging an earlier run's list. The search for the merge that
  broke a harness is not part of the run. Run it by hand on a machine whose
  `.local/parity-runner/last-run.json` holds the failed harnesses (`python3 tools/parity.py <them>` on the run's
  commit writes it; the verdict report lists them): `python3 tools/parity_main.py bisect <base> [--comment]` reruns
  them at HEAD as the gate did, then checks out the batch's first-parent merges by halves, names the first merge they
  fail on and, with `--comment`, comments on its merge request. It has 90 minutes (`--budget`), then says between
  which merges each harness broke; a later search from the same base goes on from there
  (`.local/parity-runner/bisect.json`).
- Jobs on the Mac take turns at compiling (`tools/compile_lock.py`, flock on files in
  `/Users/Shared/horizon-compile-lock`): parity-main's probe prebuild and the Nightly's, releases' and the launcher's
  Mac compiles. A holder that dies frees the turn at once (the kernel drops its lock). Waits are bounded (parity-main
  20 min and the Mac builds 60, each for all its compiles together), then the job compiles anyway and says who held
  the turn. parity-main's prebuild then has 240 minutes (`PREBUILD_LIMIT`), past which its Cargo process group is
  stopped and the run fails.
- The verdict report, `verdict-<run id>.json` (in the job's artifacts), holds the head, the base, the run id, the
  exit code, each failed harness's tries (the batch's, its retry if `tools/parity.py` gave one, the rerun at HEAD) and
  `repeat_flakers`: harnesses not on `known_flaky` that passed only when run again in 3 or more of the last 10 runs
  (kept in `.local/parity-runner/verdict-history.json` on the runner). The job's log names each; they don't fail it:
  put one on `known_flaky` with its issue, or fix it. Neither the report nor the history can change the verdict.
- The prebuild timings in the job's artifacts (7 days) tell which crates take the probe prebuild's minutes: Cargo's
  `--timings` report of each prebuild run (`cargo-NN.html`, the largest left out above 20 MB in all) and
  `prebuild-calls.txt`, each run's `cargo N/M` line with the change in the machine's sccache hits and misses since
  the reading before it (`HORIZON_PARITY_PREBUILD_TIMINGS=1`).
- Nightlies build only on a commit whose main pipeline passed verify and parity-main (`tools/release_train.py`,
  `tools/ci/nightly.py`, see below), so a broken merge holds them instead of reaching players. They take the
  newest such commit even when a later batch failed: that failure is in merges the green commit doesn't contain, so
  a broken or flaky harness holds only what landed after the last green run, never the whole Nightly (before
  2026-11-03, any later failure held every Nightly until a run passed again: 30 h without one). A forced run
  (`FORCE=true`) doesn't wait for parity-main.
- A harness that keeps failing on main while its issue is open goes on `known_failing` in
  `tools/parity_hosts.json` ([parity-workflow.md](parity-workflow.md)): it still runs and reports, but no longer
  fails parity-main, so main's last green commit moves on and later merges are checked and bisected on their own.
  From 2026-11-15 to 11-17 one batch of regressions kept every run red and no Nightly could ship. Harnesses whose
  difference harms players (crashes, saves, multiplayer) stay off the list: they hold the Nightly until fixed.

## Game releases

`release-decide` (`.gitlab/ci/release.yml`) is the batch train: it decides when a new Nightly goes out and starts the
`nightly-build` pipeline ([Nightly channel](#nightly-channel)) on the commit it decided, which builds, signs and
publishes it. Since 2026-11-15 it runs by hand only (Ludovic's decision):
`glab ci run -b main --variables-env HORIZON_PIPELINE:release,DRY_RUN:false`.

The Nightly is built and published by the `nightly-build` pipeline alone, with the mod SDK of its commit
([Mod SDK](#mod-sdk)).

```mermaid
flowchart LR
    mr(["merge request"]) --> checks{"verify<br/>parity"}
    checks -- green --> merge["merge train<br/>(squash)"]
    merge --> main(["main"])
    main --> mainchecks{"verify and<br/>parity-main"}
    mainchecks -- green --> decide{"release-decide<br/>tools/release_train.py"}
    hand(["run by hand"]) --> decide
    decide -- "5 player-facing MRs settled 5 min,<br/>the oldest waited 6 h, or release-now" --> nightly["nightly-build:<br/>that commit"]
    decide -- otherwise --> wait(["wait"])
    nightly --> gate{"smoke test drew a world,<br/>no release-blocker is open"}
    gate -- no --> nothing(["nothing is published"])
    gate -- yes --> publish["publish the nightly pre-release<br/>notes: what merged since the last one"]
    publish --> launcher(["every launcher and server installs it"])
    publish --> kira(["Kira posts it; the first after<br/>20:00 UTC pings, once a day"])
```

### Mod SDK

The mod SDK of a Nightly is built inside the `nightly-build` pipeline (`.gitlab/ci/sdk.yml`, `tools/ci/gitlab/sdk.sh`),
for the exact main commit `nightly-pick` chose:

1. The `sdk-leg-*` jobs build the commit's prebuilt SDK on the release runners, next to the game's build.
   All four legs must pass: Linux client and server, Windows GNU client and macOS ARM64 client. Each builds two
   native starter mods against the SDK alone, starts their installed executable, and checks Windows export capacity.
   A live run can reuse an existing SDK only after its complete inventory and signed index are authenticated.
   Each leg logs its runner's cores and memory. On a dry run only (which sets `HORIZON_SDK_TIMINGS`), it
   also keeps `sdk-timings-<leg>` (3 days), the `cargo rustc --timings` report of its SDK build, apart from the
   SDK's own artifact: cargo fails a build that can't write the report, so a published SDK's build never makes one. The surface export reuses the `horizon-stage` that
   staging built (`target/prebuilt/tools`).
2. After the game build (including its smoke test), `sdk-index` gathers identical build data and surfaces,
   builds the generated API source, writes `sdk.json`, and checks every slice's commit, host, side, compiler,
   checksums and exact carried registry patches. Publication requires a main pipeline whose verify and `parity-main`
   passed on that exact main SHA, no open `release-blocker`, and `RELEASES_PAUSED` unset.
3. Only `sdk-sign` uses the protected `release` environment, on the Mac mini. It runs the signing script from the
   pipeline's own commit, never the SDK's, checks main ancestry again, and hashes the assets
   without running them. The SDK signature names `sdk-<sha>`, not a game tag. No unsigned SDK is accepted.
   Builders and index jobs have no signing/write credentials and use no shared build caches.
4. A read-only verification job checks the signature and exact asset set, including dry runs. Only a live main
   publication runs the separate write-authorized job (`sdk-publish`, the `publish` environment), which rechecks the exact-main gates and creates the
   immutable GitHub prerelease `sdk-<sha>` (never latest). It never overwrites an existing exact-build SDK.
   `sdk-index` copies its authenticated `sdk.json` into both Nightly signatures and the Nightly release; publication
   checks `require-sdk` again before rotation and before creating the Nightly.

A `prebuilt-game` pipeline is the same SDK build/publication route by hand. It defaults to a full dry run; branch
runs are always dry. Dry runs rebuild all four legs, use a throwaway signing key, and publish no SDK tag or release. Nightly
dry runs consume that run's validated index without requiring a published SDK, and run beside a real Nightly in a
resource group of their own ([When it releases](#when-it-releases)).

```sh
glab ci run -b main --variables-env HORIZON_PIPELINE:prebuilt-game                  # full dry run
glab ci run -b main --variables-env HORIZON_PIPELINE:nightly-build                  # SDK + game dry run
glab ci run -b main --variables-env HORIZON_PIPELINE:prebuilt-game,DRY_RUN:false    # maintainer publication, after review/CI
glab ci run -b main --variables-env HORIZON_PIPELINE:prebuilt-game,NIGHTLY_OFF_MAIN:true,PREBUILT_COMMIT:<full sha>   # dry run of a dry-run/* commit
```

Its `PREBUILT_COMMIT` gets the Nightly's base rule ([Dry runs off main](#dry-runs-off-main): `nightly.py base`,
run from the pipeline's own commit, checked out beside the judged one and never inside it): on main, or, in a dry run
with `NIGHTLY_OFF_MAIN` only, a commit a freshly fetched `dry-run/*` branch holds. A merge request's head, another
branch's commit or a bare SHA is refused, a dry run's too, and so is `NIGHTLY_OFF_MAIN` with a commit on main or in a
real run. The dry run runs the commit's own build scripts on the release runners, which is why the commit must be
one somebody with push rights chose. No job on the route reads or saves a cache: fresh containers and cargo homes, no
compiler cache.

These are publication machinery, not evidence that a candidate has shipped. Activate a candidate only after
code-owner review, green exact-head CI and the real platform/native canaries. A Nightly predating this route may
have no SDK; consumers must report that rather than rebuilding the game per mod.

The Nightly's `wasm-std` job also builds `horizon-wasm-std.wasm` once with the pinned Rust toolchain, `rust-src` and
`wasm32-unknown-unknown`, without credentials or shared caches. Every client archive (including musl) and the Linux
server archive take that same member beside the executable through xtask's required-input preflight.
The dedicated executable is built from `horizon-game --no-default-features --bin horizon-client`.

For `[[native.mixin]]`, delivery currently uses the existing pinned-source tool build when no matching prebuilt
exists. Building that small tool once per pin/patch/platform does not rebuild any game crate. The former unsigned
prebuilt mixins tool publication route is not restored; checksums and identity alone are not release signatures.
The launcher still supports matching existing prebuilts and the explicit `native-build --mixins-from-source` canary.

For the candidate's native canaries, `SDK_BASE` must hold exactly one complete `sdk-<candidate SHA>` folder and
`LAUNCHER` must be the matching launcher for the machine running the command. Use a fresh `SCRATCH` parent;
the script creates isolated game/launcher/XDG homes and checks that the prebuilt game library's hash is unchanged.
Dry-run SDKs additionally require a debug-assertions launcher with `HORIZON_SDK_TRUSTED_KEY` set to that run's
throwaway public key; never pass production private signing material.

```sh
# Linux x86-64: runtime proof with prepared read-only RESOURCES, plus client build/link proof.
FNR_SIDE=server FNR_TARGET=x86_64-unknown-linux-gnu FNR_MIXINS_FROM_SOURCE=1 \
  tools/ci/fn_replace_check.sh "$LAUNCHER" "$SDK_BASE" "$SCRATCH/linux-server" "$RESOURCES"
FNR_SIDE=client FNR_TARGET=x86_64-unknown-linux-gnu FNR_MIXINS_FROM_SOURCE=1 \
  tools/ci/fn_replace_check.sh "$LAUNCHER" "$SDK_BASE" "$SCRATCH/linux-client"
# On Windows x86-64 (Git Bash), then on macOS ARM64:
FNR_SIDE=client FNR_TARGET=x86_64-pc-windows-gnu FNR_MIXINS_FROM_SOURCE=1 \
  tools/ci/fn_replace_check.sh "$LAUNCHER" "$SDK_BASE" "$SCRATCH/windows-client"
FNR_SIDE=client FNR_TARGET=aarch64-apple-darwin FNR_MIXINS_FROM_SOURCE=1 \
  tools/ci/fn_replace_check.sh "$LAUNCHER" "$SDK_BASE" "$SCRATCH/macos-client"
```

The SDK producer's four hosted legs must also complete `prebuilt_game.py build`, `smoke`, `start`, `exports`
and `pack` on their real hosts. A local source check does not substitute for these platform results.

### Tests outside the checks

There is no daily run: the old daily workflows (ignored tests, wasm mods, the function-replacement check, the native
dylib probe, the launcher's Windows check, hot paths, Paper parity, wasm coverage) are gone. The jobs that run Rust
tests now:

| Job (`.gitlab/ci/`) | When | What it tests |
|---|---|---|
| `verify-test` (`checks.yml`) | A merge request that `tools/ci/rust_changes.py` selects (any change except `docs/`, Markdown, and Python under `tools/` and `tests/`; `rust_changes.py` and `release_train.py` themselves count); every merge train entry, try run and push to main | On Linux: the workspace's unit, binary, integration and doc tests, and the `#[ignore]`d `mod_content::tests::` (they pass at once without the vanilla data, which the checks runners don't hold) |
| `verify-launcher` (`checks.yml`) | A merge request or push to main that `rust_changes.py --launcher` selects, or whose earlier commit can't be read; every try run. Not in the merge train | On Linux: the launcher's library and binary tests |
| `verify-mod-api` (`checks.yml`) | A merge request that `rust_changes.py` selects for the mod API (see `needs_mod_api`: crate manifests count, for example) | On Linux: the generated mod API against the base (`tools/check_mod_api_unchanged.py`) and the surface report |
| `try-windows-arm64` (`checks.yml`) | A try run with `TRY_ARM64=true` only | The launcher's library tests and the `#[ignore]`d `rust_toolchain::tests::managed_arm64_toolchain_builds_the_game` |
| `try-windows-x64` (`checks.yml`) | A [try run](ci-runners.md#try-runs) with `TRY_WINDOWS=true` only | On Windows x64: the launcher's tests; the game's release build, kept for 3 days |
| `launcher-*` (`launcher.yml`) | Pushes to `main`, `launcher` and `launcher-*` that change the launcher's paths, its schedule, by hand; `launcher-decide` builds when a launcher release is due, and on every dry run (every run off main, and any run without `DRY_RUN=false`), which publishes nothing | The launcher's tests on Linux, macOS (two builds, one for x86-64) and Windows (x64, ARM64) |
| `nightly-polytone-windows` (`nightly.yml`) | Each Nightly build | On Windows x64, in release, beside the Windows build, which `nightly-sign` and `nightly-publish` wait for as for the builds: `horizon-client-render`'s `particles::polytone::tests::` |
| `perf-wasm` (`crates.yml`) | Merge requests and pushes to main that change `crates/horizon-perf/`, `crates/horizon-perf-format/`, `crates/horizon-bench/`, `xtask/`, `Cargo.lock`, `Cargo.toml` or the job's file | On Linux: `horizon-perf`'s `wasm` test |
| `mod-registry` (`crates.yml`) | Merge requests and pushes to main that change `crates/horizon-mod-package/`, `crates/horizon-mod-registry/` or the job's file | On Linux: `horizon-mod-registry`'s tests |
| `telemetry-server` (`crates.yml`) | Merge requests and pushes to main that change `crates/horizon-telemetry/`, `crates/horizon-telemetry-server/` or the job's file | On Linux: `horizon-telemetry-server`'s tests |
| `parity` (`parity.yml`) | A merge request that changes a harness, an oracle, a probe or the runner, or carries the `run-parity`, `frame-identity` or `full-parity` label | On playhorizon's `horizon-game` runner: the harnesses the change can affect (`tools/parity.py --changed`) |
| `parity-main` (`parity.yml`) | Pushes to main; by hand (`HORIZON_PIPELINE=parity-main`) | On the Mac mini's `horizon-parity-main` runner: the harnesses the push can affect |
| `nightly-audit` (`parity.yml`) | Once a day (03:07 in Paris, a pipeline schedule); by hand | On the Mac mini: every harness (`tools/parity.py --all`) |

An `#[ignore]`d test also runs when something else starts it:

- An ordinary test can start it as a child process, as `processes_sharing_the_secrets_file_lose_nothing` starts
  `secrets_file_writer` (`launcher/src/account/tests.rs`).
- A parity harness can run it with its oracle's output: the tests in `tools/ci/ignored-tests/parity-harness.txt`, such
  as `vanilla_bed_poi_states`, which `tools/test_bed_poi_parity.py` (`bed_poi`) runs with `HORIZON_BED_POI_ORACLE` set.
  Run these through their harness (`python3 tools/parity.py bed_poi`), not with `-- --ignored`: without the
  oracle's file the test panics.

Run by no job: the other `#[ignore]`d tests (many are marked `daily`), the launcher's tests on Windows between
the runs above (a try run with `TRY_WINDOWS=true` runs them on a protected branch), and `horizon-mod-package`'s tests on Windows
with its `runtime-process` feature. Run them by hand when a change reaches them:

- A crate's ignored tests: `cargo test -p <crate> -- --ignored`, naming the test to run one. In `launcher/`, a
  separate workspace, `cargo test -- --ignored`.
- The launcher on Windows: `cargo test` in `launcher/`.
- `horizon-mod-package` on Windows: `cargo test -p horizon-mod-package --features runtime-process`, and its ignored
  tests with `-- --ignored` added.
- Tests that read the vanilla data need resources prepared with `horizon-prepare`; without them they prove nothing.

The function-replacement check above is run by hand too. It compares hashes with `sha256sum`
(`tools/ci/fn_replace_check.sh`), so on macOS put a `sha256sum` on `PATH` first (GNU coreutils has one).

### When it releases

`tools/release_train.py decide --kind game` looks at the merge requests merged into main (first-parent merge
commits) since the commit the published Nightly was built on:

- A merge request counts when it changed what players run: `crates/` (not `examples/`, `tests/`, `benches/`),
  `xtask/`, `packaging/`, `Cargo.toml`, `Cargo.lock`, `research-lock.json`, or an exporter `horizon-prepare`
  compiles (the `mods/horizon/src/test/java/dev/horizonlab/parity/*.java` files its sources name). Markdown never
  counts.
- It goes in batches, so players get a few Nightlies a day rather than one per merge: once 5 merge requests count
  and the newest of them merged at least 5 minutes ago (a wave of merges becomes one Nightly), or once the oldest has
  waited 6 hours, however few they are.
- A merge request labelled `release-now` (a crash or a blocker) goes out at once.
- A merge request labelled `skip-release` (work players don't see) doesn't count and isn't listed in the notes.
- An open issue labelled `release-blocker` holds every Nightly, forced ones too (`held by release-blocker #N`);
  `nightly-publish` checks again right before publishing.
- One Nightly build at a time: while a `nightly-build` pipeline runs or waits, dry runs included, the train starts
  none. Real builds' picking and publishing jobs share resource groups (`nightly-pick`, `nightly-publish`), and no
  Nightly job is interruptible, so a new pipeline never cancels a running build. A dry run never publishes, so it
  can run while a real one waits. The pipeline's name says `(dry run)` or `(real)`. At most 12 builds a UTC day:
  past that the train waits for the next day, except for `release-now` and `FORCE=true`.
- The train takes main's newest commit whose pipeline passed verify and `parity-main` (a later failed parity-main
  batch doesn't change it).

### Nightly only

Ludovic decided on 2026-10-28 that Horizon ships only the Nightly. No `vX.Y.Z` game release is made any more:
the last one stays GitHub Releases' *latest*, so launchers and servers from before the switch (which don't read Nightlies)
keep a working build until they update themselves. `.gitlab/release-line.txt` still numbers the launcher's releases
(`launcher@X.Y.Z`).

- **Launchers** (#3342) install the current `nightly` pre-release as their update, as the version
  `nightly-<date>-<commit>`, after checking its checksums signed for the Nightly channel. A player on the newest
  release, on a Nightly or on nothing moves to it at the next check; a version picked by hand or pinned by an
  instance stays. Worlds are in the game's folder, never in a version's, so nothing touches them. The "Nightly
  builds" setting is gone. The last week's Nightlies (`nightly-<date>`) and the old releases stay on the Versions
  page. An instance on Stable set to Latest is offered the newest Nightly of each week and plays an installed
  Nightly, never one of the old releases (up to `v0.2.97`) unless no Nightly is installed yet: they stay full
  releases for `releases/latest`, but Stable skips them. A newer game release, not a pre-release, with a build for the player's platform replaces
  that weekly Nightly.
- **Servers** (#3331): `horizon-server update`, `install.sh` and `install.ps1` follow the Nightly the same way.
- **Kira** posts each Nightly in #releases; the bug template asks for the version the game shows.
- **A Nightly is main's commit.** The trusted reviewers' picks (`/nightly`) went with the GitHub bots: what players
  get is what merged.

### Labels

| Label | Effect |
| --- | --- |
| `feature` | Listed under **New** in the Nightly's and the launcher's notes |
| `release-now` | A Nightly as soon as main's checks and parity-main pass, past the batch rule and the day's cap |
| `skip-release` | Doesn't trigger a Nightly or a launcher release and isn't listed in the notes |
| `run-parity` | Runs the parity job in a merge request's pipeline (a fork's: when a maintainer runs it in the project) |
| `full-parity` | Runs the merge request's parity job: a change every harness reaches, hours on playhorizon |
| `parity-regression` | Opened by the nightly audit for a harness that fails on main |
| `release-blocker` | On an issue: no Nightly is published while it is open ([When it releases](#when-it-releases)) |

Merge requests without `feature` are listed under **Fixed**. Titles are written for players, since they become
the notes.

### Builds

| Archive | Runs on | Checks |
| --- | --- | --- |
| `horizon-linux-x86_64.tar.gz` | `nightly-linux`: a fresh `ubuntu:22.04` container on the VPS's protected release runner (an older glibc, so it runs on any recent distribution) | the standard loader and libraries only (`tools/check_imports.py`) |
| `horizon-linux-musl-x86_64.tar.gz` | `nightly-linux-musl`: a fresh `rust:alpine3.22` container on the same runner, targeting `x86_64-unknown-linux-musl` | musl loader and libraries only (`tools/check_imports.py --musl`), CPU baseline and every program's startup checked inside Alpine |
| `horizon-server-linux-x86_64.tar.gz` | the same Linux job, after the client archive: `horizon-server`, `horizon-prepare` and the game built with `--no-default-features` as `horizon-engine` (docs/server.md) | as above, and neither `libasound.so.2` nor `libudev.so.1` (`tools/check_imports.py --server`) |
| `horizon-windows-x64.zip` | `nightly-windows`: the Windows box's protected release runner, C runtime linked in | system DLLs only (`tools/check_imports.py`); PE machine is x64 |
| `horizon-windows-arm64.zip` | `nightly-windows-arm64`: the same runner, built for `aarch64-pc-windows-msvc`, C runtime linked in; optional (a missing archive is left out with a warning) | system DLLs only (`tools/check_imports.py`); PE machine is ARM64 |
| `horizon-macos-arm64.zip` | `nightly-macos`: the Mac mini's `horizon-nightly` runner | system libraries only (`otool -L`); a 1500-frame offscreen run of a new world (about 12 s; 300 frames end before the world has loaded) with resources prepared from the runner's own Minecraft (`--offscreen --world smoke --frames 1500 --smoke-report`: frames drawn, chunks generated and meshed, a player, no error) |
| `horizon-macos-x64.zip` | `nightly-macos-x64`: the same runner, cross-built for `x86_64-apple-darwin` (#1161); optional | as `horizon-macos-arm64.zip`, every program and the 1500-frame run under Rosetta 2; only the arm64 build's `smoke-test.json` is published |

Each builds `horizon-client`, `horizon-ctl`, `horizon-prepare` and `horizon-server` in release mode, checks they
exist, verifies Windows PE architectures, checks the `--help` and `--version` entry points, packages the folder with
`cargo run -p xtask -- package` and archives it. No
release build reads or saves a cache: fresh containers on Linux, a fresh cargo home and no compiler cache on the Mac
and Windows. Only the Mac runs the game: the other release runners have neither a GPU worth the name nor the game
files.

The musl archive is an optional manual download for musl-based Linux desktops; see
[installation and updates](native-client.md#musl-linux-manual-installation). The launcher still selects the
standard glibc archive. The musl client and tools keep audio and controllers enabled and link musl dynamically
(`-C target-feature=-crt-static`) to load graphics and window libraries at runtime. A failed musl build does
not block other platforms: signing and publication omit the missing archive with a warning. The dedicated
server archive remains glibc; the bundled musl `horizon-server` refuses automatic updates to glibc archives.

Musl gameplay parity is not yet validated. On x86-64, `horizon-core::jmath` uses the platform libm for several
functions, so musl may round differently from glibc or HotSpot. Values near a simulation threshold could
therefore change world generation or mob behaviour for the same seed. This build has no musl parity results;
CLI startup checks do not establish gameplay parity. Before merging the platform support, record a successful
Nightly dry run and a musl-desktop launch covering the title screen, a new world, sound and a controller.

Building Windows ARM64 locally: [Windows ARM64](windows-arm64.md).

### Notes

`tools/ci/nightly.py pick` writes them: what reached main since the previous Nightly (`### New`, label `feature`,
and `### Fixed`, one line per merge request: its title, its number, the issues it closes; `release_train.bullet`),
then `### Known issues` (the bullets of
[docs/known-issues.md](known-issues.md)), thanks to outside contributors, the source commit and the disclaimer. The
title stays `Nightly <date> · <commit>`, which launchers and servers read the version from. Merge request titles
are written for players, since they become the notes.

Kira posts every Nightly once in Discord's #releases. It pings the releases role at most once a day: the first
Nightly published after 20:00 UTC, with a short list of what came out since its last ping. Every other post is
silent (no ping and Discord's @silent flag). Launcher releases post without a ping.

### One channel

Before 2026-10-28 game releases were `vX.Y.Z` (numbering: [versioning.md](versioning.md)), each published by the
release workflow as the release and GitHub's *latest*. From 2026-10-23 there was one channel (the Alpha pre-releases and the
daily promotion at 20:00 UTC ended: `promote.yml` and `tools/release_channels.py` are gone), and from 2026-10-27 the
Nightly was opt-in beside it. Since 2026-10-28 the one channel is the Nightly ([Nightly only](#nightly-only)).

### Signed checksums

Every game and launcher release carries `SHA256SUMS` (the archives' SHA-256, `sha256sum`'s format) and
`SHA256SUMS.sig`: one base64 Ed25519 signature per line over `horizon release <tag>\n` followed by SHA256SUMS,
so a signed list can't be reused under another tag.

- A `sign` job of its own makes them (`nightly-sign`, `sdk-sign`, `launcher-sign`): `tools/ci/sign_release.sh` runs
  the runner's `sha256sum` and OpenSSL and nothing else. It is the only job that holds the private key, the
  `RELEASE_SIGNING_KEY` variable of the project's `release` environment (protected, masked, hidden), which only real
  releases from main enter, on the Mac mini (dry runs use the `-dry` twin, which has no environment and signs with a
  throwaway key). No code from the repository runs beside the key, so no merge request
  can read it by changing what a build compiles; the key is in no file, no log and no password vault, and nobody
  needs to read it.
- The publish job then checks the signature the way launchers do (`horizon-release-sign verify --publishing`,
  crates/horizon-release-sign), against the public keys built in from
  `crates/horizon-release-sign/release-keys.txt`. While that file lists no key, releases go out with SHA256SUMS
  alone and a warning (today's releases keep working). Once it lists one, a missing secret or a key it doesn't
  list fails the release before anything is published, instead of publishing something launchers would refuse.
- Making the key: `tools/ci/new_release_key.sh` pipes a new key from `horizon-release-sign keygen` straight into
  `glab variable set RELEASE_SIGNING_KEY --scope release --protected --masked --hidden` and prints only the public
  key, which then goes into release-keys.txt by merge request.

**Releases from before signing.** The launcher and `horizon-server update` install only signed releases, with
one exception, so a player or a server can still go back to an older version: every release published before
signing began has its archives' SHA-256 pinned in `crates/horizon-release-sign/legacy-releases.txt`, built into
both. Those releases install only with exactly those files, whatever GitHub serves for them later. The file was
written once by `tools/ci/legacy_releases.py` from the SHA-256s GitHub computed at upload; it lists no signed
release and never changes again (`--check` says whether it is complete).

**Rotating the key** (a new key every year, or at once if the old one may have leaked). The publish job signs
with every key the environment holds, `RELEASE_SIGNING_KEY` and `RELEASE_SIGNING_KEY_NEXT`, and the two names take
turns:

1. `tools/ci/new_release_key.sh <the empty name>` makes the next key; add its public key to release-keys.txt
   beside the old one. From then on every release is signed with both keys (one line each).
2. Wait until launchers and servers built with both keys are in use (a few weeks: launchers update themselves).
3. Delete the old key's variable (`glab variable delete <its name> --scope release`) and its line in release-keys.txt.
   The next rotation makes its new key under the name just freed.

If the old key may have leaked, skip the wait: remove its public key from release-keys.txt at once and delete
its secret. Launchers built before the new key cannot check releases signed only with it: they refuse to install
them with a clear message, and players download the launcher again from the website once.

### Starting one by hand

```sh
glab ci run -b main --variables-env HORIZON_PIPELINE:release                        # dry run: decides and says why, starts nothing
glab ci run -b main --variables-env HORIZON_PIPELINE:release,DRY_RUN:false          # the usual decision, now
glab ci run -b main --variables-env HORIZON_PIPELINE:release,DRY_RUN:false,FORCE:true   # a Nightly now, whatever the rules (even while paused)
```

### Pausing

```sh
glab variable set RELEASES_PAUSED 1      # no automatic Nightly or launcher releases
glab variable delete RELEASES_PAUSED     # back on; the next run catches up
```

While paused, runs still decide and say why in their log; `FORCE=true` still starts a Nightly, but never past an
open `release-blocker`.

### Rolling back

To stop the next Nightlies while a problem is fixed, label an issue about it `release-blocker`. The way out is
forward: revert the merge request, label the revert `release-now`, and a fixed Nightly
is out as soon as main's checks and parity-main pass. Meanwhile a player can pick an earlier build on the launcher's
Versions page (the last week's `nightly-<date>`, or a `vX.Y.Z`), and `horizon-server update --version <tag>` does
the same for a server.

## Prebuilt SDK retention design (horizon-rust/horizon, arismoko/horizon#3011)

**Proposed for review, not enabled.** This is an availability policy, not an implementation or an instruction to
build an SDK. Automated SDK pruning stays removed until this design is reviewed. SDK signing and authentication
of downloads or caches belong to arismoko/horizon#3009; retaining a release does not authenticate it.

### Current publication contract

The [Nightly pipeline](../.gitlab/ci/nightly.yml) builds the SDK of its source commit, publishes it as
`sdk-<sha>` ([sdk.yml](../.gitlab/ci/sdk.yml)), and calls `require-sdk`
([`tools/ci/nightly.py`](../tools/ci/nightly.py)) before rotation and again before publication. A complete SDK means a
published, non-draft `sdk-<40 lowercase hex SHA>` release holding every asset
`nightly.py sdk-assets` names: `sdk.json`, `SHA256SUMS` signed for `sdk-<sha>` (`SHA256SUMS.sig`), `surface.json`,
`api-source.tar.xz`, `build-data.tar.xz` and the `runtime`, `api` and `engine` slices of the four packages (Linux client, Linux server,
Windows GNU and macOS ARM64); its `sdk.json` must match those sums and name that build and this package format. The
Nightly carries that `sdk.json` in its own signed sums. The SDK signature's message names `sdk-<sha>`, so it never
passes for a game release, nor a game release's for an SDK (`horizon-release-sign`: `signed_digest`, `sdk_digest`).
One publish job (`sdk-publish`, [sdk.yml](../.gitlab/ci/sdk.yml)), in the Nightly pipeline and in the
hand-run `prebuilt-game` pipeline, publishes those exact-SHA releases without
pruning; it signs through the `release` environment on main only, and any other run signs with a throwaway key and
publishes nothing. Older `prebuilt-<sha>` releases are outside it and are removed by hand.
These pipelines currently serialize only single jobs (resource groups such as `nightly-pick`): the two
publication-time checks alone would not make concurrent deletion safe.

Nightly publication rotates `nightly` to `nightly-YYYY-MM-DD`, replacing a previous dated release for the same
day. It prunes dated releases whose date is strictly older than UTC today minus seven days; it never expires
the current `nightly`. `nightly.py source_line` writes the full source commit into release notes, and
`keep-source` preserves it under `nightly-source/<date>-<short>`. Those permanent source tags preserve source
availability, not a promise to retain compiled SDKs forever.

### What pruning deletes

Once SDKs publish as `sdk-<sha>` releases, each asset's `kind` is listed in the release's signed `sdk.json`.
Pruning deletes only assets whose `kind` is `runtime`, `api` or `engine`, never the release, its small files or
its signature. An evicted build keeps `sdk.json`, `surface.json`, `build-data.tar.xz`, `api-source.tar.xz`,
`SHA256SUMS` and `SHA256SUMS.sig`, so `cargo horizon-mod sdk diff` and the fit test keep working for it; only
building against it needs the compiled assets back.

### Keep set and bound

At one UTC instant T, let R be **all actually existing** current and dated Nightly releases, including drafts,
plus matching Nightly tags without a release. Protect each one's resolved full source SHA, regardless of age.
Do not assume a dated Nightly is gone just because its date is outside the usual seven-day window. A failed or
stalled Nightly cleanup must not turn a still-downloadable game into an unpaired game.

Keep every exact-SHA SDK referenced by R, and the **10 newest unreferenced exact-SHA SDK releases**, ordered by
publication time (`published_at`) descending, then release ID descending as a deterministic tie-breaker.
For drafts without `published_at`, use draft `created_at` as the provisional ordering timestamp;
publication replaces that timestamp. Never use a published release's `created_at` for publication order:
GitHub derives it from the target commit's date. Delete only the
remaining unreferenced SDK releases. Count incomplete and draft SDK releases toward those 10 too: neither is
an excuse to delete a referenced release. There is no age exemption or accumulating grace-period queue.
The reserve covers SDKs published since the last Nightly pick that no Nightly references yet.
Never delete unrelated tags, release families, permanent source tags or build branches in this operation.

After a successful complete sweep the SDK release count is at most `distinct protected SHAs + 10` (assuming
one exact-SHA release per SHA). Under normal dated-Nightly cleanup this is at most 19: eight inclusive UTC
date buckets and one current Nightly, often fewer because pins overlap. This is a count bound, not a byte
quota. If older Nightlies remain, the bound grows with their distinct pins; a hard global cap cannot coexist
with preserving every retained Nightly. Report excess retained Nightlies for repair rather than overriding
their protection. API failures likewise favor availability over the target bound.

Installed games whose Nightly release has already expired are not additional server-side roots: their source
tag stays, but their SDK may eventually be evicted. Keeping their SDK indefinitely would require an additional
reference-registration contract and would defeat this bound. Do not delete a player's local SDK cache.

### Complete source discovery, or no deletion

1. While holding the shared publication lock below, enumerate the repository's entire releases API history,
   following every pagination link to normal exhaustion, and enumerate every matching Git tag. A fixed limit
   such as the existing Nightly pruner's `--limit 200`, the latest release, workflow run history, or a cached
   release list is not sufficient. Record release IDs, names, draft status, timestamps and tag identities.
2. For each `nightly` or valid `nightly-YYYY-MM-DD` root, resolve its actual Git tag to a commit. Recursively
   peel annotated tags; require a full 40-digit lowercase commit SHA. Never interpret `target_commitish`
   as the source pin: it can be a branch name, not the commit the built game used.
3. For each Nightly release, require its notes' full `Source: commit <SHA>` pin and require equality with the
   resolved tag commit. Cross-check any named permanent source tag against that same commit. A short SHA in
   the title, today's main head, a date or the suffix of a source tag cannot substitute for the full pin.
   A tag-only root is conservatively protected by its resolved commit; a release whose tag is missing or whose
   pin is missing, ambiguous or inconsistent aborts the sweep, rather than guessing that it is obsolete.
4. Build a deduplicated protected set and a reverse map of SHA to all roots for the review summary. Discover
   SDK candidates only by the exact `prebuilt-[0-9a-f]{40}` release tag-name pattern. Resolve each candidate's tag
   and require it to agree with the SHA in its name. An unreferenced draft whose exact-SHA tag is absent
   (for example, a failed upload) still counts toward the reserve and is eligible for release-only deletion
   outside it; do not invent or delete a tag for that draft. A referenced draft or missing tag still fails
   closed. Other malformed SDK-family names or mismatches abort the sweep
   for manual review. For every protected SHA require the corresponding SDK to exist and be complete under
   the publication contract above. A missing pair is an availability incident: delete nothing and report it;
   pruning neither rebuilds it nor silently removes its Nightly.
5. Finish all discovery and validation before the first destructive request. Any missing page, truncated or
   malformed response, permission/rate-limit/network error, unresolved tag (except the unreferenced SDK draft
   exception above) or incomplete asset listing means
   **zero deletions**, a failed run and an actionable summary. An empty result is accepted only after successful
   exhaustive queries and tag reconciliation; a 404 or an API exception is not an empty history.

### Publication/deletion exclusion

Retention defaults to dry-run: it issues zero release or tag mutations and reports the protected roots,
reserve and proposed deletions. Review a complete dry-run summary before enabling pruning. Mutation
requires an explicit `--apply` switch; neither a schedule nor a saved plan implicitly enables it.
On apply, acquire the shared lock and repeat complete discovery and validation to compute a fresh plan,
not replay the earlier dry-run inventory. Keep the lock through deletion.

Before enabling pruning, add one project-wide lock, `nightly-sdk-publication`, held by the **entire** real Nightly
pipeline, SDK pipeline and retention pipeline (a resource group on a child pipeline, or a lock of its own). Acquire it before Nightly source selection and SDK readiness checks, not just before
`gh release create`, and retain it through rotation, publication and cleanup. Entire-pipeline serialization
deliberately trades throughput for a simple invariant; do not nest a job lock inside that pipeline lock.
All dispatch, scheduled, retry and recovery paths that mutate these releases/tags must honor this exclusion.
Manual operations must use the same serialized maintenance path, not out-of-band API writes.
With `auto_cancel` and `interruptible` jobs, a newer pipeline can cancel an older pending one. Treat a canceled pending publication or retention run as not executed; surface it
and retry it, or use a supported durable queue. Never infer that every requested publication or sweep ran.

A Nightly that wins the lock first publishes before retention discovers its roots; retention therefore keeps
its pair. Retention that wins first finishes before Nightly selects and freshly checks an available pair.
If a requested historical SDK was evicted, the later explicit Nightly request fails before rotating current;
it does not publish a missing pair. SDK publishing cannot interleave with discovery either. Rechecking readiness
without this exclusion leaves a check/delete/create race and is not an alternative.

Within the lock, re-read root IDs and resolved pins and each candidate's release ID/tag immediately before
deletion; unexpected changes abort remaining work. Delete by the inventoried release ID, never a newly looked-up
name; remove its exact SDK tag only after successful release deletion and confirming the tag still has the
inventoried value. Stop on a failed mutation and report completed deletions; an interrupted sweep may leave an
unreferenced SDK tag, which a later sweep may remove only after the same full discovery and SHA checks.
Do not claim transactional rollback. Concurrent manual writes bypassing the lock invalidate the guarantee,
so pruning must remain disabled unless every authorized writer follows it.

### Review cases

| Case | Required outcome |
| --- | --- |
| Current `nightly` is months old while SDKs keep publishing | Keep its exact SDK regardless of count or date, plus the bounded unreferenced reserve. |
| Current and several dated Nightlies share a SHA | One protected SDK; deleting one Nightly never releases the other roots' protection. |
| Dated Nightly expires or is replaced by another on the same day | Its SDK becomes eligible only once no current, dated or tag-only root references it; the 10-release reserve still applies. |
| An old dated Nightly remains after failed cleanup | Keep its SDK; report the larger protected set instead of inferring deletion from age. |
| API history stops after a page, a source tag cannot resolve, or a release lacks its full source pin | No deletions; fail closed, even if known roots appear safe. |
| A referenced SDK is missing assets or absent | No deletions; report the broken pair for recovery. |
| Nightly and retention start together, including a retry using an old explicit base | Shared lock orders them; discovery protects an already published pair, or selection refuses the evicted base before rotation. |
| A sweep dies after deleting a release but before its tag | No protected pair was eligible; rediscover everything before cleaning the orphan tag or resuming. |

Implementation review must exercise these outcomes with synthetic paginated release/tag inventories and
controlled publication/deletion interleavings, including annotated tags, API errors and partial mutation failure.
No SDK compilation is needed to evaluate this design.

## Launcher releases

The launcher pipeline (`.gitlab/ci/launcher.yml`, `tools/ci/gitlab/launcher.sh`) releases the launcher the same way.
It starts on a push to main that changes `launcher/`, `crates/horizon-prepare/` or `crates/horizon-theme/` (what the
launcher builds in), every 10 minutes (a pipeline schedule with `HORIZON_PIPELINE=launcher`), and by hand; pushes to
`launcher` and `launcher-*` branches only build. Branch builds of the launcher (any run off main) are dry runs,
signed with a throwaway key; the real key stays on main. The notes and the signature check run on every run without
a token; a separate publish job (`launcher-publish`), only for main's real release, creates the release.

- `tools/release_train.py decide --kind launcher` counts the merge requests merged since the last published
  launcher release that changed those paths (not `launcher/links.json`, which the launcher reads from main, nor
  tests or Markdown), with the same batching rule except that the oldest waits 1 hour, not 6 (5 merge requests settled
  5 minutes, or the oldest 1 hour: a fix to installs or updates starts its release at most ~70 minutes after it
  merges, as the decision runs every 10 minutes, then builds and publishes), `release-now`, `skip-release` and
  `RELEASES_PAUSED`.
- A fix merged without a merge request (a confidential security fix) isn't counted by the decision. Release it by
  hand: `glab ci run -b main --variables-env HORIZON_PIPELINE:launcher,DRY_RUN:false,FORCE:true`, but only after
  main's pipeline on the fix's commit has passed. The run releases the newest commit on `main` whose pipeline
  passed, so one started earlier ships a commit without the fix. Confirm the release's commit contains the
  fix, then publish the advisory.
- The tag is `launcher@X.Y.Z` on the release line (`launcher@0.2.0` first; the game and the launcher count their
  patches separately). Without `.gitlab/release-line.txt`, `launcher-vX.Y.Z`: the patch after the last launcher tag,
  or the next minor (`X.Y+1.0`) when one of those merge requests is labelled `feature`. `launcher-v0.2.0` was taken
  long before 0.2, hence the new prefix.
- No version-bump commits: the build gets the version in `HORIZON_LAUNCHER_VERSION` and the tag in
  `HORIZON_LAUNCHER_TAG`, which `launcher/src/backend.rs` reads with `option_env!` (falling back to `Cargo.toml`'s),
  so `--version`, the window, the User-Agent and the self-update comparison all use them. Each build checks
  `--version` says it.
- Linux in a fresh `ubuntu:22.04` container on the VPS's protected release runner, Windows x64 and ARM64 on the
  Windows box's release runner, and macOS on the Mac mini's runner; each runs the launcher's tests and checks its libraries. The smoke test installs
  the newest game build for that platform; Intel macOS skips only the install step while no matching build is
  available yet, and Windows ARM64 installs the x64 build (under emulation) from a Nightly without an ARM64 one.
- Published with `--latest=false`: the repository's latest release stays a game release. Notes list the merge
  requests under New and Fixed; Kira posts launcher releases without pinging.
- Windows also publishes `horizon-launcher-setup.exe` (x64) and `horizon-launcher-setup-arm64.exe`, the launcher's
  binary under another name: with no
  arguments it opens the per-user setup (`launcher/src/installer.rs`) instead of Home, and
  `horizon-launcher.exe uninstall` removes it again. Both files are in the release's signed `SHA256SUMS`.

Making a launcher release GitHub's latest instead would break servers: every `horizon-server` already installed,
`install.sh` and `install.ps1` ask for `releases/latest` and expect the game's archives there, and a server that
can't update can't fetch the fix either. So the game release stays the latest, and it sends people to the launcher
(#1647): its notes open with a "Want to play? Download the Horizon launcher" block (`PLAYERS` in
`tools/release_train.py`: raw HTML, which GitHub shows and launchers' notes skip; the site's Releases page leaves
it out too), which `PLAYERS_FOOTER` repeats above the disclaimer at the end, and its archives carry labels ("Game files the
launcher installs: Linux (…)") that GitHub shows in place of the file names. Everything that downloads matches
the asset's name, which is unchanged.

Starting by hand, pausing and rolling back work as for the game (`glab ci run -b main --variables-env
HORIZON_PIPELINE:launcher,…`, `RELEASES_PAUSED`, `gh release edit launcher@X.Y.Z --draft -R horizon-rust/horizon`). Launchers older than the withdrawn release then
see the previous one as the newest; launchers that already updated keep running.

With several game releases a day, the newest launcher release soon falls out of the newest 100 releases the
launcher and the website read: both then look the newest launcher tags up one by one
(`git/matching-refs/tags/launcher@`, then `launcher-v` if there is none, then `releases/tags/<tag>`).

## Nightly channel

The `nightly-build` pipeline (`.gitlab/ci/nightly.yml`, `tools/ci/gitlab/nightly.sh`) builds and publishes the
Nightly, the only build players get since 2026-10-28: when the batch train decides ([Game releases](#game-releases),
with the commit as `NIGHTLY_BASE`) and by hand. It builds main's newest commit whose pipeline passed verify and
`parity-main`, as a release does (or `NIGHTLY_BASE`): exactly that commit (`tools/ci/nightly.py pick`). No green
commit builds nothing, and an unchanged commit publishes nothing.

Every Nightly ships its exact source. Its notes name the commit; `horizon-source.tar.gz` on the release is that
commit's `git archive`, signed with the builds in `SHA256SUMS`; and `nightly.py keep-source` tags the commit
`nightly-source/<date>-<short>` on GitHub. That tag is never pruned, unlike the `nightly-<date>` release and the
`nightly/build-*` branch (7 days each), because native mods pin a Nightly's commit and the launcher downloads that
commit's source to build them ([modding/src/how-to/native-mods.md](modding/src/how-to/native-mods.md)).

- **Jobs.** `nightly-pick` chooses the commit and writes the notes: what reached main since the previous Nightly (New
  and Fixed, as a release's notes), the known issues and the thanks. The build legs (`nightly-linux`,
  `nightly-linux-musl`, `nightly-windows`, `nightly-windows-arm64`, `nightly-macos`, `nightly-macos-x64`, with
  `nightly-wasm-std` and `nightly-exporters` before them) run `tools/ci/gitlab/game-build.sh`: the same builds and
  smoke test as a release, with the version `nightly-<date>` and `HORIZON_NIGHTLY="<date> <short sha>"` built in,
  macOS signed ad hoc. `nightly-sign` signs SHA256SUMS for the channel (the message says `horizon release nightly`,
  so a nightly's signature never passes for a release's). `nightly-publish` checks the signature, the smoke test and
  that no `release-blocker` is open (a dry run's `nightly-publish-dry` only warns), renames the previous `nightly`
  pre-release to `nightly-<its date>`, publishes the new one as the `nightly` pre-release on GitHub Releases (never
  the latest), and deletes the `nightly-<date>` pre-releases and tags older than 7 days, nothing else.
- **The signing key never meets code it hasn't reviewed.** Every job runs the pipeline's own commit, main's. The
  build legs hold no secret and run on the release runners, which take no merge request's job: Linux in fresh
  containers, macOS on the Mac mini's `horizon-nightly` runner with a fresh cargo home, no sccache
  (`HORIZON_NO_SCCACHE`, `tools/ci/runner-env.sh`) and no cargo configuration from outside the checkout
  (`tools/ci/cargo_isolation.py` fails the job and names it); the Developer ID keychain stays locked. `nightly-sign`
  is the only job with the key, and runs only `tools/ci/sign_release.sh`, which hashes the archives with the
  machine's `sha256sum` and signs with its OpenSSL: it never runs what the builds made. `nightly-publish` runs
  main's `horizon-release-sign`, never the archives.
- **Old builds.** A real run deletes the `nightly/build-*` branches older than 7 days (Ludovic, 2026-10-27). It
  never deletes the newest build, a build a published `nightly` or `nightly-<date>` release points to, or any other
  branch (`nightly.py prune-builds`).
- **Players.** Every launcher and `horizon-server update` install the `nightly` pre-release
  ([Nightly only](#nightly-only)). It is never GitHub's latest: the last `vX.Y.Z` stays that, for launchers,
  servers and `install.sh` from before the switch.

```sh
glab ci run -b main --variables-env HORIZON_PIPELINE:nightly-build,DRY_RUN:false             # now; skips an unchanged commit
glab ci run -b main --variables-env HORIZON_PIPELINE:nightly-build,DRY_RUN:false,FORCE:true  # build and publish anyway
glab ci run -b main --variables-env HORIZON_PIPELINE:nightly-build                           # dry run: throwaway key, publishes nothing
```

### Dry runs off main

A dry run can build a commit that is not on main yet, so a fix is tried before it merges. Push the commit to a
branch under `dry-run/` (the one prefix reserved for this, protected: pushing there is a maintainer saying "this
commit may be dry-run built"), run the pipeline on main with the full SHA, and delete the branch afterwards:

```sh
git push origin <sha>:refs/heads/dry-run/<name>
glab ci run -b main --variables-env HORIZON_PIPELINE:nightly-build,NIGHTLY_OFF_MAIN:true,NIGHTLY_BASE:<full sha>
git push origin --delete dry-run/<name>          # once the pipeline is over
```

`nightly-pick` takes such a base only in a dry run with `NIGHTLY_OFF_MAIN=true`, and only when a `dry-run/*` branch,
fetched fresh, holds it. Any other branch doesn't count (some hold code nobody reviewed), nor does a merge request's
`refs/merge-requests/*` head: having the commit proves nothing. `NIGHTLY_OFF_MAIN` with a base on main stops too.
Such a run's build, signing and publishing jobs hold no secret (they name no environment, and the signature uses a
throwaway key), and nothing publishes. Two jobs do hold the `gitlab-write` token: `nightly-pick` (it pushes the build
branch) and `nightly-dry-run-cleanup` (it deletes it). Both run the pipeline's own scripts on a protected ref, as the
Mac mini's `horizon-release` account, never the candidate's code. Every dry run's own
`nightly/dry-run-<pipeline id>` branch is deleted when it ends, failed or cancelled too (`nightly-dry-run-cleanup`,
by that exact name).

What it proves: the candidate's build, smoke test and SDK indexing. It still runs main's pipeline files and
`nightly.py pick`, so a fix to those can't be proven this way.

## The GitHub bots (dormant)

The comment and triage bots stopped with the move to GitLab (2026-12). Their workflows and scripts stay in `.github/`
and `tools/ci/`, not active ([ci-runners.md](ci-runners.md#the-github-ci-dormant)). What each did, and what does it
now:

| Was | Did | Now |
| --- | --- | --- |
| `/claim`, `/unclaim` (`claim-command.yml`) | Assigned an issue to whoever asked; released claims after 5 days | Assign yourself; GitLab's assignees ([CONTRIBUTING.md](../CONTRIBUTING.md#take-an-issue-before-you-start)) |
| Trusted reviewers' triage (`triage-command.yml`) | `/close`, `/reopen`, `/label`, `/unlabel` for people without a repository role | The Reporter role on GitLab, and GitLab's own quick actions |
| Merge reviewers' `/merge` (`merge-command.yml`) | Enqueued someone else's pull request inside granted folders, until a date | Developer role with "Allowed to merge" on protected branches, and code owner approval for the guarded paths |
| `/nightly` (`nightly-command.yml`) | Picked pull requests into the Nightly (refused on this repository since the SDK pairing) | Nothing: a Nightly is main's commit |
| `pr-labels.yml` | Kind, area and size labels from the template and paths | Labels set by hand when opening ([CONTRIBUTING.md](../CONTRIBUTING.md#merge-requests)) |
| `overlap-note.yml` | A comment naming open pull requests that touch the same functions | `glab mr list --search` before you start |
| `cancel-on-close.yml` | Cancelled a closed pull request's runs | GitLab's `interruptible` jobs and `auto_cancel` |
| `stale-prs.yml`, `needs-info.yml` | Labelled and closed waiting pull requests and issues | Done by hand in review; nothing closes automatically |
| `runner-watch.yml` | An issue when self-hosted GitHub runners stopped taking jobs | Settings → CI/CD → Runners, each setup script's `status` |

## Nightly audit

The `nightly-audit` job (`.gitlab/ci/parity.yml`, `tools/ci/gitlab/nightly-audit.sh`) runs every harness from scratch
(`tools/parity.py --all`) on main at 03:07 Paris time (a pipeline schedule:
[ci-runners.md](ci-runners.md#schedules)), on the Mac mini, after preparing the resources again if the preparer or
its exporters changed. `tools/ci/parity_issues.py` then compares the results with the previous audit
(`.local/parity-runner/audit.json` in the runner's checkout):

- a harness that fails now and passed last night, or is in its first audit, gets an issue labelled
  `parity-regression`, titled `Parity regression: <harness>`, with the commit, the pipeline and the end of its log
  (one issue per harness: an open one gets a comment instead);
- a harness with an open issue that passes again gets its issue closed.

The bugs session picks the issues up. The audit's logs are the job's `nightly-parity-logs/` artifact; harnesses
listed `linux_only` are skipped there (see above). By hand:
`glab ci run -b main --variables-env HORIZON_PIPELINE:nightly-audit,DRY_RUN:false` (without `DRY_RUN:false` it leaves
issues alone).

## Disk

Releases ship often, so nothing they leave behind may grow without bound.

- **Artifacts:** most jobs keep theirs 3 days (parity-main's and the nightly audit's 7, release decisions 30); a
  release's assets live on the release itself.
- **Mac runners:** `tools/ci/runner-gc.sh` runs every 30 minutes from launchd (plist `dev.horizon.runner-gc`) on the
  Mac mini, as a copy `tools/ci/gitlab-runner-macmini.sh install` took into `~/.horizon-ci`, never from a job's
  checkout. It skips a checkout with a job in it, removes a checkout's cargo build folders past 12 GB
  (`MAX_TARGET_GB`) and harness work folders under `.local/` untouched for 3 days (`STALE_DAYS`), and keeps the 2
  newest prepared resources (`KEEP_PREPARED`). It also stops harness JVMs (vanilla servers, oracles) left orphaned
  for 3 hours (`ORPHAN_HOURS`): parent gone, command line under a runner's checkout or a worktree's `.local/`.
  `tools/parity.py` stops its own harnesses on SIGTERM and SIGHUP (a cancelled job), so these come only from a
  SIGKILL or a harness run by hand. Runner builds go through the machine's sccache (`tools/ci/runner-env.sh`), so
  what it removes comes back from the cache.
- **git-slim:** the Mac's and the Windows box's runners keep their checkouts and fetch into them at every job, so
  packs pile up (1051 of them, 111 GB, in one desktop checkout on 2026-11-09). Before each fetch the runner runs
  `tools/ci/git-slim.sh` (a copy taken at install): it removes the leftovers of cut-short fetches, collects a `.git`
  over 5 GB (`MAX_GIT_MB`) with `git gc --prune=now` and folds more than 40 packs (`MAX_PACKS`) into few. After
  changing either script, run the machine's setup script's `install` again to update the copies.
- **Docker machines:** jobs run in containers; the build caches live in `/srv/horizon-ci/{mr,main,game}`, where
  `tools/ci/build_folder.sh` empties a build folder that grows too big ([ci-runners.md](ci-runners.md)).

Guest-stack release note (arismoko/horizon#3232): game and server executables reserve 136 MiB
(144 MiB on macOS) for their main stack through MSVC `/STACK` or Apple `-stack_size` linker arguments;
Linux raises RLIMIT_STACK and re-execs before initialization. Rosetta 2 ignores `-stack_size`, so an
Intel macOS program there runs its `main` on a stack its main thread allocates (`run_main`).
