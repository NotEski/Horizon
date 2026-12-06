# CI runners

Horizon's CI runs on GitLab (`.gitlab-ci.yml` and `.gitlab/ci/`), every job on our own runners: there is no hosted
fallback. This page is the runbook: which machine takes what and why, how to set each one up, the project settings
and variables to create, the pipeline schedules, try runs, and how to retire the old GitHub runners.

## Machines and tags

A job names one runner template (`.gitlab/ci/templates.yml`), so its single tag says which machine takes it.
`tests/test_ci_runners.py` checks every job against the rules below, and that the setup scripts register each tag
once, protected where it must be.

| Machine | Runner (setup script) | Tags | Executor | Protected | Takes |
| --- | --- | --- | --- | --- | --- |
| CI VPS (14 vCPU, 62 GB, no GPU) | `vps-checks` (`tools/ci/gitlab-runner-vps.sh`) | `horizon-checks` | Docker, `horizon-ci/checks:1` | no | verify's parts, mod registry, telemetry server, perf wasm, the pack load bench, the wasm std and cargo-horizon-mod checks of merge requests |
| | `vps-light` | `horizon-light` | Docker, `python:3.13` | no | small Python and git jobs (the wasm std comparison) |
| | `vps-release-linux` | `horizon-release-linux` | Docker, fresh `ubuntu:22.04` / `rust:alpine3.22` | **yes** | the Linux builds players download: the Nightly's, the launcher's, the SDK's, cargo-horizon-mod's |
| playhorizon (partner's server, 8 vCPU) | `playhorizon-game` (`tools/ci/gitlab-runner-playhorizon.sh`) | `horizon-game` | Docker, `horizon-ci/game:1` | no | parity on merge requests, try runs' JFR analysis, the parity fuzzer |
| | `playhorizon-light` | `horizon-light` | Docker, `python:3.13` | no | as `vps-light` |
| Mac mini | `macmini-builds` (`tools/ci/gitlab-runner-macmini.sh`) | `horizon-macos`, `horizon-parity-main`, `horizon-nightly` | shell | **yes** | macOS builds, parity-main, the nightly audit, the Nightly's macOS and exporter legs |
| | `macmini-release` | `horizon-release` | shell | **yes** | every job that holds a secret or signs, publishes, tags or decides a release |
| Windows box (to come) | `windows` (`tools/ci/gitlab-runner-windows.ps1`) | `horizon-windows` | shell (PowerShell 7), account `horizon-ci` | no | merge requests' and main's Windows jobs: native clippy, the wasm cache tests, try runs |
| | `windows-release` | `horizon-windows-release` | shell, account `horizon-release` | **yes** | the Windows x64 and ARM64 release builds |

The trust rules:

- **Only the Mac mini holds secrets.** Every secret is a CI/CD variable that is *protected*, *masked* (and hidden
  where GitLab allows) and scoped to one environment; only a job that names that environment receives it, and every
  such job runs on a Mac tag. The Mac's runners are protected, so they take jobs of protected branches and tags
  only. The one named exception is the launcher's CurseForge key (`launcher-build`): it ships inside every launcher
  binary, so the five launcher release builds take it, on the release runners only.
- **A merge request's code never reaches a protected runner.** Merge request pipelines (a fork's merge request runs
  in the fork's project unless a maintainer runs its pipeline here, and then it still sees no protected variable)
  and try runs of unprotected branches take only `horizon-checks`, `horizon-light`, `horizon-game` and
  `horizon-windows`. What players download is built on `horizon-release-linux`, `horizon-windows-release` and the Mac:
  runners no merge request's job ever ran on, so nothing it left in a build folder, a cache volume or a `.git/config`
  reaches a release.
- **playhorizon never holds a secret and never decides a release**: the partner can reach it. Its runners are
  unprotected, take no job that names an environment and run none of the release scripts.

## Setting up a machine

Each script lists its runners once. `create` prints the `glab api` commands that create them in the project (tags,
protection, `run_untagged=false`, locked to this project) and write each runner's authentication token to
`<runner>.token`: run them where `glab` is signed in as a maintainer, copy the files to the machine with mode 600, and
run `install` with that folder. The token is read from its file, never typed on a command line or printed; `install`
refuses a file other users can read. Running `install` again rewrites the runner's `config.toml` (limits, volumes) and
registers the same tokens again.

```sh
# CI VPS (Ubuntu, Docker installed): the checks image, three runners. As root.
bash tools/ci/gitlab-runner-vps.sh create            # on a maintainer's machine; copy the 3 .token files over
sudo bash tools/ci/gitlab-runner-vps.sh install ~/runner-tokens
sudo bash tools/ci/gitlab-runner-vps.sh images       # after a change to tools/ci/docker/Dockerfile or rust-version

# playhorizon (Docker installed; the maintainer's imported Minecraft in /srv/horizon-ci/shared-source, made once with
# `python3 tools/lab.py` and copied there, or HORIZON_SHARED_SOURCE): the game image, two runners. As root.
sudo bash tools/ci/gitlab-runner-playhorizon.sh install ~/runner-tokens

# Mac mini, as the maintainer's own account (Homebrew installed, the signing keychain set up: packaging/macos/README.md)
bash tools/ci/gitlab-runner-macmini.sh install ~/runner-tokens

# Windows box, PowerShell 7 as an administrator; the local accounts horizon-ci and horizon-release exist, and the
# folder also holds horizon-ci.password and horizon-release.password
pwsh tools/ci/gitlab-runner-windows.ps1 install -TokenDir C:\runner-tokens
```

Each script's `status` prints its runners and free disk space. Delete the token files once `install` has run: the
runner keeps its token in its own `config.toml` (mode 600, readable by its account only).

- **Images** (`tools/ci/docker/Dockerfile`): `horizon-ci/checks:1` (Python 3.13, the libraries the game and the
  launcher link against, Rust stable and the pinned toolchain) and `horizon-ci/game:1` (that plus the JDK
  `research-lock.json` pins, Mesa's lavapipe and Xvfb). They are built on the machine, never pulled. Bump the tag in
  the Dockerfile's comment and in `templates.yml` when a job needs something new.
- **Caches.** The checks runners mount `/srv/horizon-ci/cache` at `/cache`: one cargo home and a Cargo build folder per
  job name and runner slot (`tools/ci/build_folder.sh`), so verify's parts rebuild only what changed. The game
  runner keeps its checkout (with `.local/`: parity state, probe builds) in its build volume and the prepared
  resources under `/cache/prepared`. The Mac keeps its checkouts in `~/.horizon-ci/builds` and builds through its
  sccache (`tools/ci/runner-env.sh`), except release builds (`HORIZON_NO_SCCACHE=1`). Release Linux builds have no
  cache at all: a fresh container and a fresh clone each time.
- **Disk.** The Mac's and the Windows box's runners run `git-slim.sh` before each fetch (a copy taken at install), and
  on the Mac launchd runs `runner-gc.sh` every 30 minutes (build folders over 12 GB, stale harness folders, old
  prepared resources, orphaned Java processes). On the Docker machines, `docker system prune` from cron and an eye on
  `/srv/horizon-ci/cache` are enough: `build_folder.sh` empties a build folder that grows too big.

## Project settings

Settings that live in GitLab, not in the repository. Create them before the first pipeline runs.

- **Protected branches**: `main` (maintainers merge, nobody pushes; code owner approval required: `.gitlab/CODEOWNERS`),
  `dry-run/*`, `launcher`, `launcher-*`, `l10n/crowdin` (maintainers push; the crowdin job pushes it with its own
  token). **Protected tags**: `cargo-horizon-mod-v*` (the only tags that start a pipeline; the other release tags live on GitHub).
- **Merge requests**: merged results pipelines on, merge trains on, "Pipelines must succeed" on, squash commits with
  the merge request's title (`%{title} (%{reference})`), "Delete source branch" on, default template
  `.gitlab/merge_request_templates/Default.md`. Forks' merge request pipelines run in the fork; a maintainer runs one
  here from the merge request's Pipelines tab when the change needs our runners (parity, Windows).
- **Groups for code owners**: `@horizon-rust/council` and `@horizon-rust/horizon-team` as subgroups with the same
  members as the GitHub teams.
- **Labels**: the ones the old bots set by hand (`feature`, `skip-release`, `release-now`, `release-blocker`,
  `run-parity`, `frame-identity`, `full-parity`, `needs-info`, `stale`, `in progress`). The importer brings them.

### Environments and their variables

Every secret is a project CI/CD variable: **protected**, **masked and hidden**, **environment scope** as below. Create
the environments first (Operate > Environments), then the variables (Settings > CI/CD > Variables, or
`glab variable set NAME --scope ENV --protected --masked --hidden < file`).

| Environment | Variables | Who uses them |
| --- | --- | --- |
| `release` | `RELEASE_SIGNING_KEY`, `RELEASE_SIGNING_KEY_NEXT` (base64 PKCS#8, made by `tools/ci/new_release_key.sh`) | `nightly-sign`, `sdk-sign`, `launcher-sign` |
| `publish` | `GITHUB_RELEASE_TOKEN`: a fine-grained GitHub token for `horizon-rust/horizon` with Contents read and write, nothing else | `nightly-publish`, `sdk-publish`, `launcher-publish`, `cargo-horizon-mod-publish`: they push the release's tag to GitHub and make the release there |
| `gitlab-write` | `GITLAB_TOKEN`: a project access token (role Developer, scopes `api`, `write_repository`) | `nightly-pick` (pushes `nightly/*` build branches, saves the Nightly's set), `nightly-dry-run-cleanup`, `nightly-audit` and `mojang-republish` (open issues) |
| `crowdin` | `CROWDIN_PROJECT_ID`, `CROWDIN_PERSONAL_TOKEN`, and its own `GITLAB_TOKEN` (a second project access token, Developer, `api` and `write_repository`) | `crowdin` (pushes `l10n/crowdin`, opens its merge request) |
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
then start a pipeline on it with no `HORIZON_PIPELINE`. Only who can push here can start one; a fork can't.

```sh
git push origin HEAD:try/<name>
glab ci run -b try/<name>                                          # verify's parts
glab ci run -b try/<name> --variables-env TRY_WINDOWS:true         # and the game for Windows x64, its launcher tests
glab ci run -b try/<name> --variables-env TRY_ARM64:true,TRY_JFR:true
glab ci view try/<name>                                             # follow it; artifacts: glab job artifact try/<name> try-windows-x64
git push origin --delete try/<name>
```

- **Linux**: verify's parts on the checks runners, as for a push to main: the whole workspace's tests, clippy, the
  server build, the launcher, the Python tests and the history's tree check. Not the mod API comparison (merge
  requests only).
- **Windows x64** (`TRY_WINDOWS=true`, on `horizon-windows`): the game as the Nightly builds it, kept as the job's
  artifact for 3 days (`horizon-client.exe`, `horizon-ctl.exe`, `horizon-prepare.exe`, `horizon-server.exe`, the wasm
  std member and DXC), then the Wasm cache and launcher tests. No exporters: point it at resources an installed
  Horizon already prepared (`--resources`). The project is public: anyone can download the artifact for its 3 days.
- `TRY_ARM64=true` adds the Windows ARM64 job (about 90 minutes), `TRY_JFR=true` the JFR analysis on playhorizon.
- No job of a try run holds a secret, and a try run of an unprotected branch never reaches the Mac (its runners are
  protected); a branch under `dry-run/` is protected and also runs macOS native clippy.

## When a runner is offline

A job whose runner is offline waits in `pending`; nothing falls back to another machine. The Windows box doesn't exist
yet: until it does, the Windows jobs (native clippy, the wasm cache tests, the Nightly's and the launcher's Windows
builds, `cargo-horizon-mod`'s Windows archive) stay pending, so a Nightly or launcher release can't finish. Native
clippy and the wasm cache job of a merge request: cancel them to merge, or set `allow_failure` until the box is up.
Check runners with each script's `status`, and in Settings > CI/CD > Runners.

## Retiring the GitHub runners

Once GitLab's pipelines pass on main:

1. In GitHub's repository settings, disable Actions (Settings > Actions > General > Disable actions), so nothing
   queued there starts.
2. **Mac mini**: stop and remove each GitHub runner (`cd ~/.actions-runners/<name> && ./svc.sh stop &&
   ./svc.sh uninstall && ./config.sh remove --token <remove-token>`), its launchd `runner-gc` agent
   (`launchctl unload ~/Library/LaunchAgents/*runner-gc*.plist`), then `rm -rf ~/.actions-runners` once the GitLab
   runners have taken over its prepared data (vanilla-data.sh rebuilds it from `HORIZON_SHARED_SOURCE`).
3. **playhorizon**: `systemctl --user disable --now 'horizon-*'` for the runner, light and checks services, and
   `./config.sh remove` in each `~/.actions-runners/<name>`. Keep `~/.actions-runners/horizon/{.env,.path,display}`
   and its screen service while `tools/remote.sh` and the playhorizon parity host (`tools/parity_hosts.json`) still
   read them; moving those to the game image is follow-up work.
4. **CI VPS**: stop and remove the `gha` user's runners (`vps-checks-*`, `vps-light-*`) and delete the user.
5. Delete the runners in GitHub (Settings > Actions > Runners), the repository's Actions secrets and variables, and
   the GitHub environments: the secrets now live in GitLab. Keep the fine-grained token GitLab's `publish`
   environment uses.
