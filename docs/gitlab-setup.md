# Setting up GitLab CI, step by step

For a maintainer who hasn't used GitLab before: everything to do once, in order, so the pipelines in
`.gitlab-ci.yml` run on our machines. [ci-runners.md](ci-runners.md) says why each setting is what it is; this page
says where to click and what to type. The project is `horizon-rust/horizon` (project ID `89912221`) on gitlab.com.

Two ways to do most steps: the web page (paths like **Settings > Repository** are the project's left sidebar; the
"Search or go to…" box at its top finds any setting by name), or a `glab` command. The commands work from any folder.
For anything you paste (a token, a key), use the web page: it keeps the secret out of your shell's history.

## 0. Before you start

1. **Install glab**, GitLab's command line: `brew install glab` (macOS), `sudo pacman -S glab` (Arch), others:
   <https://gitlab.com/gitlab-org/cli#installation>.
2. **Sign in**: `glab auth login`, choose `gitlab.com`, then the web browser (or paste a personal access token with
   the `api` scope: avatar > Edit profile > Access tokens). `glab auth status` must say you are signed in.
3. **Your role**: you need Owner of the `horizon-rust` group (group page > **Manage > Members** lists it).
4. **The plan.** The group is on GitLab's **Ultimate trial, which ends on 2027-01-02**. Merge trains, merged results
   pipelines and required code owner approval are paid features: after the trial they stop, and merge requests merge
   on their own pipeline alone. To keep them, apply for **GitLab for Open Source** (free Ultimate, renewed yearly:
   <https://about.gitlab.com/solutions/open-source/join/>). Read its terms first: the project must be public and
   OSI-licensed (LGPL-3.0 is), and it must not be run for profit, which the shop may affect. Otherwise buy Premium for
   the group, or accept the loss. Nothing in the CI breaks either way.

## 1. Code owner groups

`.gitlab/CODEOWNERS` names `@horizon-rust/council` and `@horizon-rust/horizon-team`. Both subgroups exist, each with
only its creator in it.

1. Open <https://gitlab.com/groups/horizon-rust/council/-/group_members>, click **Invite members**, type each council
   member's GitLab username, role **Maintainer**, **Invite**. Do the same for `horizon-team`
   (<https://gitlab.com/groups/horizon-rust/horizon-team/-/group_members>), role **Developer**, or **Maintainer** for
   people who merge.
2. Let both groups into the project: <https://gitlab.com/horizon-rust/horizon/-/project_members> > **Invite a group**
   > `horizon-rust/council`, role **Maintainer** > **Invite**; again for `horizon-rust/horizon-team`, role
   **Developer**.

Owners of the parent group `horizon-rust` are members of every subgroup too. Give everyone else their role in a
subgroup, not in `horizon-rust` itself.

## 2. Protected branches and tags

A protected branch decides who may push or merge, and only protected branches and tags reach the Mac mini's runners
(the only machine with secrets). `main` is protected already; it still needs code owner approval.

```sh
P=projects/89912221
glab api --method PATCH $P/protected_branches/main -f code_owner_approval_required=true
for b in 'dry-run/*' launcher 'launcher-*'; do
  glab api --method POST $P/protected_branches -f "name=$b" -f push_access_level=40 -f merge_access_level=40
done
glab api --method POST $P/protected_branches -f name=l10n/crowdin -f push_access_level=40 -f merge_access_level=40 \
  -f allow_force_push=true
glab api --method POST $P/protected_tags -f 'name=cargo-horizon-mod-v*' -f create_access_level=40
```

`40` means Maintainers. On the web page: **Settings > Repository > Branch rules** (on older pages: **Protected
branches**) > **Add branch rule**, the branch name, "Allowed to merge: Maintainers", "Allowed to push and merge:
Maintainers"; turn on "Allowed to force push" for `l10n/crowdin` only. For `main`, open its rule and turn on
"Require approval from code owners". Tags: **Settings > Repository > Protected tags** > **Add tag**,
`cargo-horizon-mod-v*`, "Allowed to create: Maintainers".

## 3. Merge request settings and runners

```sh
glab api --method PUT projects/89912221 -f only_allow_merge_if_pipeline_succeeds=true \
  -f squash_option=always -f remove_source_branch_after_merge=true \
  -f 'squash_commit_template=%{title} (%{reference})' \
  -f merge_pipelines_enabled=true -f merge_trains_enabled=true -f shared_runners_enabled=false \
  -f ci_pipeline_variables_minimum_override_role=maintainer
```

On the web page: **Settings > Merge requests**: "Squash commits when merging: Require"; "Merge options: Enable
merged results pipelines" and "Enable merge trains"; "Merge checks: Pipelines must succeed"; "Squash commit message
template": `%{title} (%{reference})`. Then **Settings > CI/CD > Runners** (expand), and turn off "Turn on instance
runners for this project": every job is tagged for our machines, so GitLab's own runners must never take one. Last,
**Settings > CI/CD > Variables** (expand): "Minimum role to use pipeline variables: Maintainer". A pipeline variable
picks which runner and which pipeline runs, so only maintainers may set one; developers can still start plain try
runs.

The merge request template needs no setting: GitLab uses `.gitlab/merge_request_templates/Default.md` once it is on
main.

**Labels.** Four that people set are missing:

```sh
for l in skip-release run-parity stale tracker; do glab label create -R horizon-rust/horizon --name "$l"; done
```

## 4. Environments

A secret goes to a job only if the job names its environment, and our setup names them on Mac jobs only. Make the
five environments first:

```sh
for e in release publish gitlab-write crowdin launcher-build; do
  glab api --method POST projects/89912221/environments -f "name=$e"
done
```

(Web page: **Operate > Environments > New environment**, the name, **Save**; five times.)

## 5. Variables (the secrets)

Every secret: **Settings > CI/CD > Variables** (expand) > **Add variable**, then:

- **Type**: Variable. **Environments**: the one in the table below (type its name if the list doesn't show it).
- **Visibility**: **Masked and hidden** (after saving, nobody can read it, you included: you can only replace it).
- **Flags**: tick **Protect variable**; untick **Expand variable reference**.
- **Key** and **Value** as below; **Add variable**.

| Key | Environment | Where the value comes from |
| --- | --- | --- |
| `RELEASE_SIGNING_KEY` | `release` | see "The signing key" below |
| `GITHUB_RELEASE_TOKEN` | `publish` | a new GitHub token, below |
| `GITLAB_TOKEN` | `gitlab-write` | a project access token, made and stored by one command, below |
| `GITLAB_TOKEN` | `crowdin` | a second one, below |
| `CROWDIN_PROJECT_ID` | `crowdin` | crowdin.com > the project > **Tools > API**: "Project ID" |
| `CROWDIN_PERSONAL_TOKEN` | `crowdin` | crowdin.com > avatar > **Account Settings > API > New Token**, scope Projects |
| `HORIZON_CURSEFORGE_API_KEY` | `launcher-build` | the key GitHub's secret held (console.curseforge.com > API keys) |

GitHub never shows a secret again, so every secret is made fresh or comes from where you first got it. GitHub's
*variables* can be read: github.com/horizon-rust/horizon > **Settings > Secrets and variables > Actions >
Variables**.

**`GITHUB_RELEASE_TOKEN`**: releases are still published on GitHub. On github.com: avatar > **Settings > Developer
settings > Personal access tokens > Fine-grained tokens > Generate new token**. Resource owner `horizon-rust`;
expiration up to one year; **Only select repositories**: `horizon-rust/horizon`; **Repository permissions >
Contents: Read and write**, nothing else. **Generate**, copy, paste it as the variable's value. If the organisation
asks to approve it: org page > **Settings > Personal access tokens > Pending requests**.

**The two `GITLAB_TOKEN`s**: these commands make a project access token and pipe it straight into the variable, so
it is never shown or stored:

```sh
R=horizon-rust/horizon
glab token create ci-gitlab-write -R $R -A developer -S api,write_repository -D 365d \
  | tr -d '\n' | glab variable set GITLAB_TOKEN -R $R --scope gitlab-write --protected --masked --hidden --raw
glab token create ci-crowdin -R $R -A maintainer -S api,write_repository -D 365d \
  | tr -d '\n' | glab variable set GITLAB_TOKEN -R $R --scope crowdin --protected --masked --hidden --raw
```

They expire in a year; GitLab emails the maintainers a week before. Run the same commands again then, and delete the
old token in **Settings > Access tokens**.

**The signing key.** Launchers install only releases signed with a key listed in
`crates/horizon-release-sign/release-keys.txt`.

- If you have the current private key somewhere other than GitHub's secrets (a file, a password manager), paste it
  as `RELEASE_SIGNING_KEY`'s value on the web page. Nothing else changes.
- If it lived only in GitHub's secrets, make a new one: `bash tools/ci/new_release_key.sh` in a checkout (it builds
  `horizon-release-sign`, stores the private key straight in the variable and prints only the public key). Open a
  merge request that adds the printed line to `release-keys.txt`. Launchers built before that line refuse releases
  signed only with the new key, so players download the launcher again once
  ([release-flow.md](release-flow.md), "Rotating the key").

**Plain variables** (not secret): **Add variable** with Visibility **Visible**, no flags, no environment (All):

| Key | Value |
| --- | --- |
| `HORIZON_MSA_CLIENT_ID` | copy it from GitHub's Actions variables |
| `MACOS_SIGN_IDENTITY` | on the Mac: `security find-identity -v -p codesigning`, the quoted `Developer ID Application: …` text |
| `CROWDIN_ENABLED` | `true`, once the crowdin variables are in |
| `RELEASES_PAUSED` | only when you want to stop the release train: `1` |
| `WINDOWS_RUNNER` | `on`, only once the Windows box's runner is online (it turns the Windows merge request jobs on) |

## 6. The runners

**Wait for the security review.** A team member reviewed the runner setup and asked that no runner be registered
until the fixes are checked. Do steps 0 to 5 now; do this step once they say the runner setup is fine. Steps 7 and
later need the runners.

A runner is a program on one of our machines that takes jobs. Each machine has a setup script. The same four steps
for each machine:

1. **Create its runners** on your own computer, in a fresh private folder:

   ```sh
   mkdir -m 700 ~/runner-tokens && cd ~/runner-tokens
   bash ~/path/to/horizon/tools/ci/gitlab-runner-vps.sh create      # or -playhorizon, -macmini
   ```

   It prints a few `glab api …` lines. Copy them all, paste them into the same terminal, and press Enter. Each line
   creates one runner and writes its token to `<runner>.token` here. `ls` should show one file per runner.
2. **Copy the token files** to the machine and keep them private:

   ```sh
   ssh you@machine 'mkdir -m 700 -p ~/runner-tokens'
   scp ~/runner-tokens/*.token you@machine:runner-tokens/
   ssh you@machine 'chmod 600 ~/runner-tokens/*.token'
   ```

3. **Install** on the machine, from a checkout of the repository there (`git clone --depth 1
   https://gitlab.com/horizon-rust/horizon.git ~/horizon-ci-setup` if it has none), with the command for that machine
   below. Until the migration merge request is merged, the scripts are only on its branch: add
   `--branch t3/migrate-ci-to-gitlab-runners` to the clone (and use that branch's copy for `create` in step 1).
4. **Delete the token files**, on the machine and on your computer (`rm -rf ~/runner-tokens`): the runner keeps its
   own copy. Check **Settings > CI/CD > Runners**: each runner shows a green dot.

**CI VPS** (Ubuntu). Once:

- Install Docker: `curl -fsSL https://get.docker.com | sudo sh`.
- Give Docker's storage a partition of its own, so a job can't fill the system disk: if `df -h /var/lib/docker` shows
  the same disk as `df -h /`, ask the VPS host for a second volume, mount it at `/var/lib/docker` (in `/etc/fstab`)
  before Docker first starts, or move Docker there with `"data-root"` in `/etc/docker/daemon.json`.
- Check free space: `df -h /srv`. `install` makes two fixed-size file systems there, 200 GB for merge requests and
  120 GB for main; smaller: `sudo MR_DISK=120G MAIN_DISK=60G bash …`.

Then:

```sh
cd ~/horizon-ci-setup && sudo bash tools/ci/gitlab-runner-vps.sh install ~/runner-tokens
```

It installs GitLab Runner, builds the checks image (several minutes), sets up the jobs' network and its firewall
(jobs reach the internet over IPv4, not the VPS or its private network; `gitlab-runner` starts only with it in place), the two file systems and a weekly clean-up, and
registers `vps-checks`, `vps-main`, `vps-light` and `vps-release-linux`.

**playhorizon.** Install Docker the same way; it is the partner's server, so agree with them on the disk (Docker's
storage on its own partition, as above) and on the 150 GB file system `install` makes (`GAME_DISK`). The harnesses
need the game's jars you prepared with `python3 tools/lab.py`, never Mojang's decompiled source (merge requests' code
can read this folder, and `install` refuses one with a `sources/` folder). Copy them once, from your computer:

```sh
ssh you@playhorizon 'sudo mkdir -p /srv/horizon-ci/shared-source && sudo chown $USER /srv/horizon-ci/shared-source'
rsync -a --exclude sources/ ~/Documents/horizon/.local/minecraft ~/Documents/horizon/.local/tools \
  you@playhorizon:/srv/horizon-ci/shared-source/
```

Then on playhorizon: `cd ~/horizon-ci-setup && sudo bash tools/ci/gitlab-runner-playhorizon.sh install ~/runner-tokens`
(network and firewall as on the VPS; registers `playhorizon-game` and `playhorizon-light`).

**Mac mini.** Two accounts run the two runners, and Homebrew belongs to neither. Once, in Terminal, as your own
(administrator) account:

1. Make the two accounts (each asks for a password; keep them in your password manager):

   ```sh
   sudo sysadminctl -addUser horizon-release -fullName "Horizon release" -password -
   sudo sysadminctl -addUser horizon-brew -fullName "Homebrew" -password -
   ```

2. Give Homebrew to `horizon-brew`, then install what the jobs need through it. From now on, install or update
   anything with Homebrew as `sudo -u horizon-brew brew …`:

   ```sh
   sudo chown -R horizon-brew /opt/homebrew
   sudo -u horizon-brew brew install gitlab-runner bash coreutils openssl@3 gh crowdin python@3.13 sccache jq rsync
   ```

   If `install-builds` then names a missing Java, install the one it prints the same way.
3. Stop the old Homebrew gitlab-runner service if you ever started one: `brew services stop gitlab-runner` before the
   `chown`, or `launchctl unload ~/Library/LaunchAgents/homebrew.mxcl.gitlab-runner.plist`.

Then, with the token files in `~/runner-tokens` of your account:

```sh
cd ~/horizon-ci-setup
bash tools/ci/gitlab-runner-macmini.sh install-builds ~/runner-tokens         # macmini-builds, as you
sudo bash tools/ci/gitlab-runner-macmini.sh install-release ~/runner-tokens   # macmini-release, as horizon-release
```

The builds runner runs in your login session (the launcher's signing keychain is yours): keep the Mac logged in as you
and awake (System Settings > Energy: "Prevent automatic sleeping when the display is off"). The release runner is a
system service of `horizon-release` and runs without anyone logged in. The parity data stays in
`~/code/horizon-parity/shared-local`. `sudo bash tools/ci/gitlab-runner-macmini.sh status` shows both.

**Windows box.** Releases need it: the Nightly's, the launcher's and the SDK's Windows x64 and ARM64 builds run
only here, and until it exists those pipelines wait in "pending" and never publish. An always-on Windows 11 or
Windows Server 2022 machine or VM: 8 cores, 32 GB, 250 GB SSD. Merge requests never run Windows jobs: only main and
the protected refs do (docs/ci-runners.md).

1. In PowerShell as an administrator, the tools every account uses:

   ```powershell
   winget install -e --id Microsoft.PowerShell
   winget install -e --id Git.Git
   winget install -e --id Python.Python.3.13 --override "/quiet InstallAllUsers=1 PrependPath=1"
   winget install -e --id 7zip.7zip
   winget install -e --id JRSoftware.InnoSetup
   winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --includeRecommended --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.VC.Tools.ARM64"
   ```

2. The two job accounts, standard users (not administrators), each with a long random password:

   ```powershell
   foreach ($a in 'horizon-main', 'horizon-release') {
     New-LocalUser $a -Password (Read-Host "password for $a" -AsSecureString) -PasswordNeverExpires
   }
   ```

   Then give each the right to run a service: **Local Security Policy** (`secpol.msc`) > Local Policies > User Rights
   Assignment > **Log on as a service** > Add the two accounts.
3. Rust for each account, in its own profile so no account can change another's toolchain: sign in once as each
   account (Start > your name > Switch user), download and run `rustup-init.exe` from <https://rustup.rs> with the
   defaults, then sign out.
4. On your computer (where `glab` is signed in), create the two runners:

   ```sh
   mkdir -p -m 700 ~/runner-tokens/windows && cd ~/runner-tokens/windows
   for r in windows-main:horizon-windows-main:ref_protected windows-release:horizon-windows-release:ref_protected; do
     IFS=: read -r name tag access <<< "$r"
     glab api --method POST user/runners -f runner_type=project_type -f project_id=89912221 -f description=$name \
       -f tag_list=$tag -f access_level=$access -f run_untagged=false -f locked=true \
       | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"], end="")' > $name.token
   done
   ```

   Copy the two `.token` files to `C:\runner-tokens` on the box, and beside them two files `horizon-main.password` and
   `horizon-release.password` holding the accounts' passwords. Then, in PowerShell 7 (`pwsh`) as an administrator
   (`install` refuses a file anyone else may read, so make the folder administrators-only first):

   ```powershell
   git clone --depth 1 --branch t3/migrate-ci-to-gitlab-runners https://gitlab.com/horizon-rust/horizon.git C:\horizon-ci-setup
   icacls C:\runner-tokens /reset /T /Q; icacls C:\runner-tokens /inheritance:r /grant:r 'Administrators:(OI)(CI)F' 'SYSTEM:(OI)(CI)F' /T /Q
   pwsh C:\horizon-ci-setup\tools\ci\gitlab-runner-windows.ps1 install -TokenDir C:\runner-tokens
   Remove-Item -Recurse -Force C:\runner-tokens
   ```

5. Set the CI/CD variable `WINDOWS_RUNNER` to `on` (step 5). From then on main's pipelines run the Windows checks.

Each script's `status` (`sudo bash tools/ci/gitlab-runner-vps.sh status`) lists its runners by name (never their
tokens) and the free disk.

## 7. Merge the migration merge request

Open the merge request (<https://gitlab.com/horizon-rust/horizon/-/merge_requests/21271>) > **Pipelines** tab >
**Run pipeline**. Wait until it is green. If verify fails in
rustfmt of `horizon-mod-vocab`/`horizon-mod-wasm` or the GPU `hdr_tests`, those fail on main too and are not this
change's. Then **Merge** (with merge trains on, the button adds it to the train).

## 8. Try each pipeline once, as a dry run

On main, every pipeline kind is a dry run unless you say `DRY_RUN=false`: it signs with a throwaway key and
publishes nothing. **Build > Pipelines > Run pipeline**, branch `main`, add the variable `HORIZON_PIPELINE` with a
value from the list, **Run pipeline**. Or:

```sh
for k in nightly-build launcher parity-main mojang-republish; do
  glab ci run -R horizon-rust/horizon -b main --variables-env "HORIZON_PIPELINE:$k"
done
```

Watch them in **Build > Pipelines**; a failed job's page shows its log. The nightly and launcher runs wait for their
Windows legs until the Windows box exists: cancel them once the other jobs are done.

## 9. Schedules

Only after the dry runs pass. A schedule runs as the person who made it; when that person leaves, the next
maintainer clicks **Take ownership** in **Build > Pipeline schedules**.

```sh
R=horizon-rust/horizon
glab schedule create -R $R --ref main --description "nightly audit" --cron "7 3 * * *" --cronTimeZone Europe/Paris \
  --variable HORIZON_PIPELINE:nightly-audit --variable DRY_RUN:false
glab schedule create -R $R --ref main --description "launcher release" --cron "*/10 * * * *" \
  --variable HORIZON_PIPELINE:launcher --variable DRY_RUN:false
glab schedule create -R $R --ref main --description "crowdin download" --cron "23 4 * * *" \
  --variable HORIZON_PIPELINE:crowdin
glab schedule create -R $R --ref main --description "mojang republish" --cron "23 * * * *" \
  --variable HORIZON_PIPELINE:mojang-republish --variable DRY_RUN:false
```

(Web page: **Build > Pipeline schedules > New schedule**: description, "Interval pattern: Custom" with the cron
text, the time zone, target branch `main`, the variables, **Create pipeline schedule**.)

## 10. Releases

The game's release train runs by hand: **Run pipeline** on `main` with `HORIZON_PIPELINE=release` and
`DRY_RUN=false` ([release-flow.md](release-flow.md)). `RELEASES_PAUSED=1` stops it.

## 11. Park the GitHub CI

The GitHub workflows stay in `.github/`, turned off ([ci-runners.md](ci-runners.md#the-github-ci-dormant)).

1. github.com/horizon-rust/horizon > **Settings > Actions > General** > "Actions permissions": **Disable actions** >
   **Save**.
2. Stop the GitHub runners but keep them installed:
   - Mac mini: for each folder in `~/.actions-runners/`: `cd ~/.actions-runners/<name> && ./svc.sh stop`.
   - playhorizon: `systemctl --user disable --now 'horizon-*'`. Keep `~/.actions-runners/horizon/.env`, `.path` and
     `display`: `tools/remote.sh` still reads them.
   - CI VPS: its runners are system services of the user `gha`: `sudo systemctl disable --now 'gha-runner-*'`
     (`systemctl list-units 'gha-runner-*' 'actions.runner.*'` lists them first).
3. Leave GitHub's secrets, variables and environments where they are.

## 12. Optional: mirror to GitHub

So GitHub's copy stays current, and moving back stays easy. First check GitHub has nothing GitLab lacks: in a
checkout with both remotes, `git fetch origin && git fetch gitlab && git log --oneline gitlab/main..origin/main` must
print nothing.

1. On github.com, make a fine-grained token as in step 5, with **Contents: Read and write** and **Workflows: Read and
   write** (pushing `.github/workflows/` needs it).
2. GitLab: **Settings > Repository > Mirroring repositories** > **Add new**: URL
   `https://github.com/horizon-rust/horizon.git`, direction **Push**, authentication **Username and Password**, your
   GitHub username and the token as the password. Tick **Keep divergent refs** (the release tags exist only on GitHub:
   without it the mirror would delete them) and **Mirror only protected branches**. **Mirror repository**.

With Actions disabled, nothing runs on GitHub when the mirror pushes.
