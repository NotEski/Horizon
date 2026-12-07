# CI runners

Horizon's CI runs on GitLab (`.gitlab-ci.yml` and `.gitlab/ci/`), every job on our own runners: there is no hosted
fallback. This page is the runbook: which machine takes what and why, how to set each one up, the project settings
and variables to create, the pipeline schedules, try runs, and the dormant GitHub CI. Setting it all up for the first
time, click by click: [gitlab-setup.md](gitlab-setup.md).

The GitHub workflows in `.github/` are **not active**: ignore them, and change only the GitLab CI
([below](#the-github-ci-dormant)).

## Machines and tags

A job names one runner template (`.gitlab/ci/templates.yml`), so its single tag says which machine takes it.
`tests/test_ci_runners.py` checks every job against the rules below, and that the setup scripts register each tag
once, protected where it must be.

| Machine | Runner (setup script) | Tags | Executor | Protected | Takes |
| --- | --- | --- | --- | --- | --- |
| CI VPS (14 vCPU, 62 GB, no GPU) | `vps-checks` (`tools/ci/gitlab-runner-vps.sh`) | `horizon-checks` | Docker, `horizon-ci/checks:1` | no | merge requests' and unprotected try runs' checks: verify's parts, mod registry, telemetry server, perf wasm, the pack load bench, the wasm std and cargo-horizon-mod checks |
| | `vps-main` | `horizon-checks-main` | Docker, `horizon-ci/checks:1` | **yes** | the same checks for main and the other protected refs, with a cache and checkouts of their own |
| | `vps-light` | `horizon-light` | Docker, `python:3.13` | no | small Python and git jobs (the wasm std comparison); nothing kept between jobs |
| | `vps-release-linux` | `horizon-release-linux` | Docker, fresh `ubuntu:22.04` / `rust:alpine3.22` | **yes** | the Linux builds players download: the Nightly's, the launcher's, the SDK's, cargo-horizon-mod's |
| playhorizon (partner's server, 8 vCPU) | `playhorizon-game` (`tools/ci/gitlab-runner-playhorizon.sh`) | `horizon-game` | Docker, `horizon-ci/game:1` | no | parity on merge requests, try runs' JFR analysis, the parity fuzzer |
| | `playhorizon-light` | `horizon-light` | Docker, `python:3.13` | no | as `vps-light` |
| Mac mini | `macmini-builds` (`tools/ci/gitlab-runner-macmini.sh`), the maintainer's account | `horizon-macos`, `horizon-parity-main`, `horizon-nightly` | shell | **yes** | macOS builds, parity-main, the nightly audit, the Nightly's macOS and exporter legs |
| | `macmini-release`, account `horizon-release` | `horizon-release` | shell | **yes** | every job that holds a secret or signs, publishes, tags or decides a release |
| Windows box (to come) | `windows-main` (`tools/ci/gitlab-runner-windows.ps1`), account `horizon-main` | `horizon-windows-main` | shell (PowerShell 7) | **yes** | the Windows checks (native clippy, the wasm cache tests) and try runs' Windows builds, for main and the protected refs |
| | `windows-release`, account `horizon-release` | `horizon-windows-release` | shell | **yes** | the Windows x64 and ARM64 release builds |

The checks jobs name their runner through a variable: `HORIZON_CHECKS_TAG` and `HORIZON_WINDOWS_TAG` are the merge
requests' pools by default, and `.gitlab-ci.yml`'s workflow sets the protected ones for every protected ref. No runner
takes `horizon-windows`: a shell job runs as its runner's account, which must read the runner's token, so a merge
request's job could take that token and pull other jobs. The Windows jobs run only where `HORIZON_WINDOWS_TAG` is
`horizon-windows-main`; merge requests and unprotected try runs skip them until the box runs jobs as an account
apart from its runner's.

The trust rules:

- **Only the Mac mini holds secrets.** Every secret is a CI/CD variable that is *protected*, *masked* (and hidden
  where GitLab allows) and scoped to one environment; only a job that names that environment receives it, and every
  such job runs on a Mac tag. The Mac's runners are protected, so they take jobs of protected branches and tags
  only. The one named exception is the launcher's CurseForge key (`launcher-build`): it ships inside every launcher
  binary, so the five launcher release builds take it, on the release runners only.
- **Signing is its own account.** On the Mac, `macmini-release` runs as the standard account `horizon-release`, with
  its config and scripts owned by root, so a build job (the maintainer's account) can't read its token, change its
  scripts or leave anything it runs. Homebrew, whose programs both run, belongs to a third account (`horizon-brew`):
  neither runner's jobs can replace one.
- **A merge request's code never reaches a protected runner, nor anything main runs.** Merge request pipelines (a
  fork's merge request runs in the fork's project unless a maintainer runs its pipeline here, and then it still sees
  no protected variable) and try runs of unprotected branches take only `horizon-checks`, `horizon-light`,
  and `horizon-game`. Main's checks, whose verdicts the release train reads, run on `vps-main` and
  `windows-main`: no cache, checkout or config a merge request's job could have left. What players download is built
  on `horizon-release-linux`, `horizon-windows-release` and the Mac. The light pool keeps nothing between jobs. The
  release pipelines (`HORIZON_PIPELINE` other than `parity-fuzz` and `pack-bench`) start on protected refs only.
- **playhorizon never holds a secret and never decides a release**: the partner can reach it. Its runners are
  unprotected, take no job that names an environment and run none of the release scripts. The game files mounted
  there are the jars, never Mojang's decompiled source: merge requests' code reads them.
- **Jobs reach the internet, not the machine.** On the Docker machines every job runs on the `horizon-ci` network,
  which a firewall keeps off the host, every private address and IPv6: an nftables table of its own that Docker,
  ufw, firewalld and `iptables-restore` leave alone, and without which `gitlab-runner` doesn't start (it stops with
  the firewall unit). Caches and checkouts sit on file systems of their
  own, fully allocated (an image that turns sparse fails `install`), so a job that fills one fills only it. Images built on the machine (`horizon-ci/*`) are never pulled.
- **Only maintainers set pipeline variables** (step 3 of [gitlab-setup.md](gitlab-setup.md)): a variable picks the
  runner and the pipeline kind.

## Setting up a machine

**Don't register runners before the runner setup's security review has signed off.**

Each script lists its runners once. `create` prints the `glab api` commands that create them in the project (tags,
protection, `run_untagged=false`, locked to this project) and write each runner's authentication token to
`<runner>.token`: run them where `glab` is signed in as a maintainer, copy the files to the machine with mode 600, and
run `install` with that folder. The token is read from its file and handed to `gitlab-runner` in its environment,
never on a command line, and never printed (`status` shows names only); `install` refuses a file other users can
read. Running `install` again rewrites the runner's `config.toml` (limits, volumes) and registers the same tokens
again.

```sh
# CI VPS (Ubuntu, Docker installed, /var/lib/docker on a partition of its own): four runners. As root.
bash tools/ci/gitlab-runner-vps.sh create            # on a maintainer's machine; copy the 4 .token files over
sudo bash tools/ci/gitlab-runner-vps.sh install ~/runner-tokens
sudo bash tools/ci/gitlab-runner-vps.sh images       # after a change to tools/ci/docker/Dockerfile or rust-version

# playhorizon (Docker installed; the game's jars in /srv/horizon-ci/shared-source: `minecraft/` and `tools/` of a
# .local made with `python3 tools/lab.py`, without decompiled sources): two runners. As root.
sudo bash tools/ci/gitlab-runner-playhorizon.sh install ~/runner-tokens

# Mac mini: Homebrew owned by horizon-brew with the packages installed, the standard account horizon-release, the
# signing keychain set up (packaging/macos/README.md)
bash tools/ci/gitlab-runner-macmini.sh install-builds ~/runner-tokens          # as the maintainer's own account
sudo bash tools/ci/gitlab-runner-macmini.sh install-release ~/runner-tokens    # as an administrator

# Windows box, PowerShell 7 as an administrator; the local accounts horizon-main and horizon-release exist, and the
# folder (administrators only) also holds horizon-main.password and horizon-release.password
pwsh tools/ci/gitlab-runner-windows.ps1 install -TokenDir C:\runner-tokens
```

Each script's `status` prints its runners and free disk space. Delete the token files once `install` has run: the
runner keeps its token in its own `config.toml` (mode 600, readable by its account only).

- **Images** (`tools/ci/docker/Dockerfile`): `horizon-ci/checks:1` (Python 3.13, the libraries the game and the
  launcher link against, Rust stable and the pinned toolchain) and `horizon-ci/game:1` (that plus the JDK
  `research-lock.json` pins, Mesa's lavapipe and Xvfb). They are built on the machine, never pulled (pull policy
  `never`). Bump the tag in the Dockerfile's comment and in `templates.yml` when a job needs something new.
- **Caches.** On the VPS, `/srv/horizon-ci/mr` (merge requests) and `/srv/horizon-ci/main` (protected refs) are two
  file systems (loop-mounted images, sizes `MR_DISK` and `MAIN_DISK`), each with the runner's `/cache` (one cargo home
  and a Cargo build folder per job name and runner slot: `tools/ci/build_folder.sh`, so verify's parts rebuild only
  what changed) and its checkouts. playhorizon's game runner has `/srv/horizon-ci/game` (`GAME_DISK`): its checkouts
  keep `.local/` (parity state, probe builds), `/cache/prepared` the prepared resources. The Mac keeps each account's
  checkouts in its `~/.horizon-ci/builds` and builds through its sccache (`tools/ci/runner-env.sh`), except release
  builds (`HORIZON_NO_SCCACHE=1`). Release Linux builds and the light pool keep nothing: a fresh container and clone.
- **Disk.** The Mac's and the Windows box's runners run `git-slim.sh` before each fetch (a copy taken at install), and
  on the Mac launchd runs `runner-gc.sh` every 30 minutes for each account (build folders over 12 GB, stale harness
  folders, old prepared resources, orphaned Java processes). On the Docker machines a weekly cron removes stopped
  containers, dangling images and the build cache, never the images built there; `build_folder.sh` empties a build
  folder that grows too big. Docker's own storage (`/var/lib/docker`: containers' files) should be a partition of its
  own on the VPS; on playhorizon, ask the partner. Either way, `horizon-ci-disk-guard` stops every CI job's containers
  when that disk has under 30 GB free (`DISK_FLOOR_GB` at install), so a full disk fails the jobs, not the host.

## Project settings

Settings that live in GitLab, not in the repository. Create them before the first pipeline runs.

- **Protected branches**: `main` (maintainers merge, nobody pushes; code owner approval required: `.gitlab/CODEOWNERS`),
  `dry-run/*`, `launcher`, `launcher-*`, `l10n/crowdin` (maintainers push; the crowdin job pushes it with its own
  token). **Protected tags**: `cargo-horizon-mod-v*`, created by maintainers only (the only tags that start a pipeline; the other release tags live on GitHub).
- **Merge requests**: merged results pipelines on, merge trains on, "Pipelines must succeed" on, squash commits with
  the merge request's title (`%{title} (%{reference})`), "Delete source branch" on, default template
  `.gitlab/merge_request_templates/Default.md`. Forks' merge request pipelines run in the fork; a maintainer runs one
  here from the merge request's Pipelines tab when the change needs our runners (parity).
- **Groups for code owners**: `@horizon-rust/council` and `@horizon-rust/horizon-team` as subgroups with the same
  members as the GitHub teams.
- **Pipeline variables: Maintainers only** (Settings > CI/CD > Variables, "Minimum role to use pipeline
  variables"): `HORIZON_PIPELINE`, `DRY_RUN` and the runner tags are variables, and so are `git push -o ci.variable`
  push options. Developers still start plain try runs.
- **Instance runners off** (Settings > CI/CD > Runners): every job is tagged for our machines, so GitLab's hosted
  runners would never match one; turning them off keeps it that way for an untagged job too.
- **Labels**: the ones the old bots set and people now set by hand (`feature`, `skip-release`, `release-now`,
  `release-blocker`, `run-parity`, `frame-identity`, `full-parity`, `needs-info`, `stale`, `in progress`), and the
  ones the jobs and the issue filter use (`parity-regression`, `tracker`, `proposal`, `not claimable`).

### Environments and their variables

Every secret is a project CI/CD variable: **protected**, **masked and hidden**, **environment scope** as below. Create
the environments first (Operate > Environments), then the variables (Settings > CI/CD > Variables, or
`glab variable set NAME --scope ENV --protected --masked --hidden < file`).

| Environment | Variables | Who uses them |
| --- | --- | --- |
| `release` | `RELEASE_SIGNING_KEY`, `RELEASE_SIGNING_KEY_NEXT` (base64 PKCS#8, made by `tools/ci/new_release_key.sh`) | `nightly-sign`, `sdk-sign`, `launcher-sign` |
| `publish` | `GITHUB_RELEASE_TOKEN`: a fine-grained GitHub token for `horizon-rust/horizon` with Contents read and write, nothing else | `nightly-publish`, `sdk-publish`, `launcher-publish`, `cargo-horizon-mod-publish`: they push the release's tag to GitHub and make the release there |
| `gitlab-write` | `GITLAB_TOKEN`: a project access token (role Developer, scopes `api`, `write_repository`) | `nightly-pick` (pushes `nightly/*` build branches, saves the Nightly's set), `nightly-dry-run-cleanup`, `nightly-audit` and `mojang-republish` (open issues) |
| `crowdin` | `CROWDIN_PROJECT_ID`, `CROWDIN_PERSONAL_TOKEN`, and its own `GITLAB_TOKEN` (a second project access token, Maintainer: `l10n/crowdin` is protected and force-pushed; `api` and `write_repository`) | `crowdin` (pushes `l10n/crowdin`, opens its merge request) |
| `launcher-build` | `HORIZON_CURSEFORGE_API_KEY` | the five launcher release builds, which embed it |

Plain variables (not protected, not masked; every job sees them): `RELEASES_PAUSED` (`1` stops the release train),
`CROWDIN_ENABLED` (`true` turns the crowdin job on), `MACOS_SIGN_IDENTITY` (the launcher's Developer ID; empty: unsigned),
`HORIZON_MSA_CLIENT_ID` (the launcher's Microsoft sign-in app). `GH_REPO` (where releases go: `horizon-rust/horizon`
on GitHub) is set in `.gitlab-ci.yml`.

Downloads and self-updates still come from GitHub Releases: the publishing jobs push the tag to GitHub
(`tools/ci/nightly.py push-tag`) and make the release there with `gh`. Reads (the Nightly's previous assets, the
release list) need no token. Moving downloads to GitLab is follow-up work.

## Schedules

Made in Build > Pipeline schedules (or `glab schedule create`), all on `main`, owned by a maintainer (a schedule runs
as its owner: give it to a new owner when one leaves).

| Schedule | Cron (time zone) | Variables |
| --- | --- | --- |
| nightly audit | `7 3 * * *` (Europe/Paris) | `HORIZON_PIPELINE=nightly-audit`, `DRY_RUN=false` |
| launcher release | `*/10 * * * *` (UTC) | `HORIZON_PIPELINE=launcher`, `DRY_RUN=false` |
| crowdin download | `23 4 * * *` (UTC) | `HORIZON_PIPELINE=crowdin` |
| mojang republish | `23 * * * *` (UTC) | `HORIZON_PIPELINE=mojang-republish`, `DRY_RUN=false` |

The game's release train (`HORIZON_PIPELINE=release`) runs by hand only, as it has since 2026-11-15
([release-flow.md](release-flow.md)).

## Pipelines

`.gitlab-ci.yml`'s `workflow:` says which pipeline runs:

- a **merge request** (merged results, and the merge train): verify's parts (`.gitlab/ci/checks.yml`), the parity a
  change to a harness or a `run-parity`/`frame-identity`/`full-parity` label asks for (`parity.yml`), and the checks
  of the crates it touches (`crates.yml`). A part with nothing to do ends green at its first line
  (`tools/ci/gitlab/part.sh`), so "Pipelines must succeed" is the gate;
- a **push to main**: verify's parts, native clippy on Windows and macOS, parity-main, the launcher when its paths
  changed, crowdin's upload;
- a **`cargo-horizon-mod-v*` tag**: cargo-horizon-mod's archives, attached to that release;
- a **push to `launcher` or `launcher-*`**: a launcher dry run; to `pack-bench/*`: the pack load bench;
- **`HORIZON_PIPELINE`** (a schedule, "Run pipeline", the API, or the release train's trigger): `release`,
  `nightly-build`, `prebuilt-game`, `launcher`, `parity-main`, `nightly-audit`, `mojang-republish`, `crowdin`,
  `parity-fuzz`, `pack-bench`. `DRY_RUN` defaults to `true`; only `DRY_RUN=false` on `main` publishes. A dry run
  signs with a throwaway key, publishes nothing and pushes only `nightly/dry-run-*` branches, which it deletes.

## Try runs

The way to compile and test a branch without a merge request, and without building on your own PC: push the branch,
then start a pipeline on it with no `HORIZON_PIPELINE`. Only who can push here can start one; a fork can't. The
`TRY_*` switches are pipeline variables, so maintainers only.

```sh
git push origin HEAD:try/<name>
glab ci run -b try/<name>                                          # verify's parts
glab ci run -b dry-run/<name> --variables-env TRY_WINDOWS:true     # and the game for Windows x64 (protected refs only)
glab ci run -b try/<name> --variables-env TRY_ARM64:true,TRY_JFR:true
glab ci view try/<name>                                             # follow it; artifacts: glab job artifact try/<name> try-windows-x64
git push origin --delete try/<name>
```

- **Linux**: verify's parts on the checks runners, as for a push to main: the whole workspace's tests, clippy, the
  server build, the launcher, the Python tests and the history's tree check. Not the mod API comparison (merge
  requests only).
- **Windows x64** (`TRY_WINDOWS=true`, on a protected branch such as `dry-run/<name>`, on `horizon-windows-main`):
  the game as the Nightly builds it, kept as the job's artifact for 3 days (`horizon-client.exe`, `horizon-ctl.exe`, `horizon-prepare.exe`, `horizon-server.exe`, the wasm
  std member and DXC), then the Wasm cache and launcher tests. No exporters: point it at resources an installed
  Horizon already prepared (`--resources`). The project is public: anyone can download the artifact for its 3 days.
- `TRY_ARM64=true` adds the Windows ARM64 job (about 90 minutes, protected branches too), `TRY_JFR=true` the JFR
  analysis on playhorizon.
- No job of a try run holds a secret, and a try run of an unprotected branch never reaches the Mac (its runners are
  protected); a branch under `dry-run/` is protected and also runs macOS native clippy.

## When a runner is offline

A job whose runner is offline waits in `pending`; nothing falls back to another machine. The Windows box doesn't exist
yet. Its checks (native clippy, the wasm cache tests, the wasm std build and its comparison) run on main and the
protected refs only, and only when the project variable `WINDOWS_RUNNER` is `on`; set it once the `windows-main`
runner is online. The release legs have no such switch: the Nightly's and the launcher's Windows builds and
`cargo-horizon-mod`'s Windows archive stay pending, so a Nightly or launcher release can't finish without the box.
Check runners with each script's `status`, and in Settings > CI/CD > Runners.

## The GitHub CI (dormant)

`.github/` keeps the GitHub Actions workflows, the bots' lists, `CODEOWNERS` and the pull request template as they
were on 2026-12-05 (main at `8c402229c9`), so Horizon can go back to GitHub and keep GitLab as a mirror. **They are
not active**: Actions is turned off in the GitHub repository, nothing in them runs, and nobody changes them with a
CI change. GitLab ignores the folder. Each workflow says so in its first line, and so does `.github/DORMANT.md`.

What still runs from it: nothing. What still checks it: the Python tests of the GitHub bots and workflows (`tests/`,
in verify), so the copies stay loadable; `tools/ci/github_accounts.py` holds the account rules the `/claim`,
`/triage` and `/merge` bots shared with `/nightly`. The shared tools accept GitHub's environment where that was a
few lines (`compile_lock.py`, `cargo_isolation.py`, `check_mod_api_unchanged.py`, `parity_shim.py`); the rest speak
GitLab only.

**Parking it** (once GitLab's pipelines pass on main; [gitlab-setup.md](gitlab-setup.md#11-park-the-github-ci) has
the clicks):

1. GitHub repository: Settings > Actions > General > "Disable actions". Dependabot's version updates are off in
   `.github/dependabot.yml` (`open-pull-requests-limit: 0`).
2. Stop the GitHub runners, keep them installed: Mac mini `cd ~/.actions-runners/<name> && ./svc.sh stop` for each;
   playhorizon `systemctl --user disable --now 'horizon-*'` (keep `~/.actions-runners/horizon/{.env,.path,display}`:
   `tools/remote.sh` and the playhorizon parity host read them); CI VPS
   `sudo systemctl disable --now 'actions.runner.*'`. GitHub deletes a runner that hasn't connected for 14 days:
   bringing one back means registering it again (`tools/ci/linux-runner.sh`, `tools/ci/checks-runners.sh`).
3. Keep GitHub's secrets, variables and environments as they are. The fine-grained token GitLab's `publish`
   environment uses stays valid.

**Turning it back on**, if Horizon moves back to GitHub:

1. Bring back the GitHub side of the tools the workflows call; they were rewritten for GitLab:
   `git diff 8c402229c9 main -- tools/ci/nightly.py tools/ci/nightly_set.py tools/release_train.py tools/parity_main.py
   tools/parity.py tools/ci/parity_issues.py tools/parity_fuzz_probe.py tools/ci/surface_report.py
   tools/ci/mojang_republish.py tools/horizon_mod_binstall.py tools/ci/rust_changes.py tools/ci/cargo_jobs.py
   tools/ci/build_folder.sh tools/ci/runner-env.sh tools/ci/load_probe.sh` shows what changed, with their tests.
2. Copy over what changed in `.gitlab/CODEOWNERS` and the merge request template since the move.
3. Register the runners again, enable Actions, remove the dormant line from each workflow and `dependabot.yml`'s
   limit, and update the docs' "GitLab" sections. Then GitLab can stay as a push mirror
   ([gitlab-setup.md](gitlab-setup.md#12-optional-mirror-to-github)) with its own runners paused.
