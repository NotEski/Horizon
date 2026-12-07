# Operations: running Horizon by hand

How the Horizon Team and the council keep Horizon working when no AI agent is running and the maintainer's machines
are off. Each section says what normally happens by itself, who can do it by hand, and what to do when it breaks.
How decisions are made is in [GOVERNANCE.md](../GOVERNANCE.md); how a change reaches players is in
[release-flow.md](release-flow.md). This page only says how to operate them.

## Who can do what

| Who | Can |
| --- | --- |
| **Horizon Team** (GitLab group `horizon-rust/horizon-team`, Maintainer) | Review, label and merge merge requests; run a fork's merge request pipeline in the project; retry failed jobs; run pipelines by hand (`glab ci run`, Build → Pipelines → "Run pipeline"); add `release-blocker` to an issue; merge in horizon-mods (form merge requests too) and upload its `staging` files |
| **Group leads** (Reporter) | Label, close and reopen issues, label merge requests, set assignees |
| **Council** (🏛️ Council on Discord) | Decide by poll (`/vote`, `/poll start`); emergency actions (GOVERNANCE.md 4.6) |
| **Group owners** (Ludovic and rdbtCVS since 2026-11-11, council poll P28) | CI/CD variables and secrets (`RELEASES_PAUSED` and the protected ones: [ci-runners.md](ci-runners.md#environments-and-their-variables)), protected branches, runners, pipeline schedules, adding people to groups, the security advisories |
| **Code owners** (`.gitlab/CODEOWNERS`: the group `horizon-rust/council`, P35) | Approve merge requests that touch `.gitlab/`, `.gitlab-ci.yml`, `tools/ci/`, the release, signing and update code |

The group has two owners since the council's poll P28, so the last two rows no longer wait for one person.

## Merging a merge request

Nobody merges automatically. A Team member:

1. Reads the whole diff. For a fork, do it before running its pipeline in the project (the merge request's
   Pipelines tab: "Run pipeline") and before adding `run-parity`.
2. Waits for the pipeline, the one required check ("Pipelines must succeed"). A merge request that changes no Rust
   finishes it in a few minutes.
3. Merges (it joins the merge train) once the pipeline passed, no request for changes is open and every thread has
   been read. A "don't merge" from anyone holds it. Never merge your own merge request, never "Set to auto-merge"
   one you haven't read, never force-push a contributor's branch (merge main into it instead).

Risky merge requests (saves, the network or server thread, world generation, the launcher's installs and updates,
the harnesses, anything over ~3000 lines of code) get `needs-proof` and wait until someone has played the change: both
single-player paths, a LAN guest, a screenshot for anything visible. The list is in
[release-flow.md](release-flow.md#merging).

A merge request that touches a CODEOWNERS path needs a code owner's approval: GitLab keeps its merge button locked
until then. Leave it open and say in the thread that it waits for a code owner.

Merge requests opened by the maintainer's agents (author `ludovic111`, or a description ending with a "🤖 Agent:"
line) are ordinary merge requests: review and merge them like any other, or close them if they went stale. Closing
keeps the branch.

## Releases

Everything below runs on GitLab's pipelines (players still download from GitHub Releases); you only step in when something is wrong.

- **The Nightly** is the only build players get. The train (`.gitlab/ci/release.yml`, run by hand since 2026-11-15:
  `glab ci run -b main --variables-env HORIZON_PIPELINE:release,DRY_RUN:false`) starts one after 5 player-facing
  merges, or when the oldest has waited 6 hours, or at once for a merge request labelled `release-now`. Only a commit where both `checks` and `parity-main` passed ships. Its build also builds and
  publishes the mod SDK of that commit ([release-flow](release-flow.md#mod-sdk)). Who may add `release-now` is the
  council's choice; until it decides, leave the label to the maintainer.
- **Stopping Nightlies:** open an issue about the problem and label it `release-blocker`. Nothing is published
  while it is open, forced builds included. Close it when the fix is on main.
- **Rolling back:** revert the merge request and merge the revert. Players can pick an earlier build on the
  launcher's Versions page meanwhile.
- **Launcher releases** follow the same train (`.gitlab/ci/launcher.yml`, its schedule every 10 minutes).

The Nightly's macOS builds, its smoke test and parity-main run on the maintainer's Mac mini. While it is off,
**no Nightly and no launcher release can be published**: players keep the last ones, which keep working. See below.

## Runners are offline

Every job runs on our own machines ([ci-runners.md](ci-runners.md)); there is no hosted fallback. A job whose runner
is offline waits in `pending` until it comes back. Settings → CI/CD → Runners shows which are online.

| Runner tag | What waits | What to do |
| --- | --- | --- |
| `horizon-checks`, `horizon-light` (CI VPS) | Every merge request's pipeline | Nothing merges until the VPS is back: tell the group owners |
| `horizon-game` (playhorizon) | A merge request's own parity job, try runs' JFR analysis | The parity job runs only for harness changes and labels: remove the label and merge on `verify`, and label merge requests that touch gameplay `needs-proof` |
| `horizon-parity-main`, `horizon-nightly`, `horizon-release`, `horizon-macos` (Mac mini) | parity-main, the Nightly, launcher releases, macOS builds | No Nightly or launcher release until the Mac is back; Nightlies wait for the last commit parity-main passed on |
| `horizon-windows-main`, `horizon-windows-release` (Windows box) | Native clippy and the wasm cache tests on Windows, the Windows release builds | Until the box exists these stay pending: see [ci-runners.md](ci-runners.md#when-a-runner-is-offline) |

What keeps working without them: merging (once the VPS is up), labels and assignees, Kira, the website, the mods
registry and its checks, the official server.

What the council decides about it (which merge requests may still merge without the vanilla harnesses, and who could
host a runner with their own Minecraft) is a poll, not a rule on this page.

## Mojang republished the version

The hourly `mojang-republish` pipeline schedule opens an issue "Mojang republished 26.3: <hash>" when Mojang changes the
version file the game is pinned to. If its text says the jars are unchanged, a merge request that pastes the snippet
from the issue into `research-lock.json` fixes it. New players can't prepare the game until a Nightly with that fix
is out, so label that merge request `release-now` (or ask the council to) once it merged.

## The mods registry (horizon-rust/horizon-mods)

- **Submissions from the website** arrive as pull requests authored by `ludovic111` (the registry's account). A
  Team member reviews the mod (what it does, its licence, no sign-in or token handling, no Mojang files; see
  `MOD-POLICY.md` there), approves, and squash-merges once `check` passed. Publishing to the registry is hourly
  (`publish.yml`).
- **Fork pull requests:** approve their workflow run, and upload the mod's file to the `staging` release as
  `<sha256>.<extension>` after checking its hash.
- **Taking a mod down:** a pull request adding it to `revoked.toml`. That file is a code-owner path: today only
  Ludovic can approve it. For malware, two council members act at once as an emergency (GOVERNANCE.md 4.6), post
  in #mod-log, and ask Ludovic to approve.

## Kira

Kira runs on Ludovic's home server (ludothinkpad, behind a Cloudflare Tunnel) and needs no contributor's machine.

- **Questions Kira can't answer** ("passed to the team") are listed in #kira-handoffs. Answer the member in their
  thread.
- **Switches anyone on staff can use:** `/kira-ai off|on` (AI answers), the triage pause.
- **Polls:** `/vote question:` (council members) starts a 24-hour poll; `/poll start` for the other kinds. The
  results are in #polls-and-decisions and in `https://mcp.playhorizon.dev/decisions.json`.
- **If Kira is down:** only the account holder can reach the host today. Post in #council so someone tells him.

## The official server

The server (play.playhorizon.dev) runs on its host's panel, not on the maintainer's machines, and keeps running the
engine it has. Engine updates, backups and disk clean-ups are done by people with panel access; who has it, and the
steps, are in the council's private notes. Players' reports go to #mod-chat as usual. If the server is down, a
council member tells the panel holders and the host.

## Security problems

- **Reports** come through a confidential GitLab issue ([security.md](security.md#reporting-a-security-problem)).
- **A leaked secret, a malicious merge request or mod, a hijacked account:** any two council members act at once
  (GOVERNANCE.md 4.6): label an issue `release-blocker` to stop Nightlies, close the merge
  request, take the mod down, remove the account's roles, and ask the account holder to rotate the secret. Record it
  with `/emergency` in Kira once that command exists, else in #council.

## Who to ask

- Code and merges: the Horizon Team, in #horizon-team.
- Decisions: the council, by poll.
- Accounts (GitHub organisation, Discord ownership, the home server, the server panel, domains): the account holders; the
  list is in GOVERNANCE.md section 11.
