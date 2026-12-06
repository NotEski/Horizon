# Security

How Horizon keeps its code and its downloads safe while most of the work is done by AI agents and releases go out
by themselves, including when Ludovic isn't at his computer. In plain words: what someone could have done before,
what stops them now, and what still needs Ludovic.

## Who does what

- **Agents** (Claude sessions run by Ludovic) write most merge requests, review them, merge them and answer
  reports. Everything an agent posts on GitLab says so ("🤖 Agent:").
- **Contributors** send merge requests from their forks like on any open-source project.
- **Players** report bugs on Discord and GitLab. Kira, the Discord bot, files their reports as issues.
- **Releases** are automatic: every merged change that players run ships within the hour.

## What could go wrong before (October 2026)

1. **Instructions hidden in a report.** Someone could write "ignore your previous instructions and…" in a
   Discord message or an issue. Agents read those reports while working with Ludovic's full GitHub account.
2. **A check that counted as passed without running.** Adding a label to a pull request started a second run of
   the checks in which `verify` was *skipped*, and GitHub counts a skipped required check as passed. Two pull
   requests merged before their real check had finished.
3. **Every release went straight to every player.** A broken or malicious build reached every launcher within
   minutes, with nobody looking at it first.
4. **Downloads trusted GitHub alone.** Anyone who got hold of a token that can write to the repository could
   replace a release's files, and launchers and servers would install them.
5. **The release machinery was ordinary code.** A pull request could change the workflows that build and publish
   releases as easily as it changes a texture.

## Where things stand (19 October 2026)

The next section describes the design once every part is in place. Some parts are live, some are waiting to merge,
and some are waiting for Ludovic:

| Part | Today |
| --- | --- |
| `verify` always runs | **Live** (#1010). |
| Fork merge requests never reach our runners unread | **Live**: a fork's pipeline runs in the fork; a maintainer runs it in the project after reading it, and it never reaches a protected runner or a secret ([ci-runners.md](ci-runners.md)). |
| Private reports | **Live**: confidential issues (see the end of this page). |
| Signed checksums on releases | **Live** for new releases (#1011): the `release` environment holds the key, and its public half is in `release-keys.txt` (#1023). Releases from before then are unsigned. |
| Signed prebuilt native-mod builds | **Being built** (#11859): horizon-mods' `native-builds` environment (deployable from `main` only) holds `NATIVE_BUILD_SIGNING_KEY`, a key of its own, never the release key, because the registry compiles other people's code there. Its public half is in `native-build-keys.txt`. Each signature covers the build's request key (target, base commit, each mod's file SHA-256), its target and the archive's SHA-256 (`horizon_release_sign::native_build`), so it can't pass for another set's file or for a release. `tools/ci/sign_native_build.sh` signs with OpenSSL. |
| Launchers and servers checking signatures | **Live** (#1014): a release the launcher (for the game and for itself) or `horizon-server update` downloads is installed only when its signed checksums match, or, for a release from before signing, when its SHA-256 matches the one pinned in `legacy-releases.txt` ("Signed updates", below). `horizon-server update --archive FILE --version NAME` installs a local archive, such as the owner's own build, without checking a release signature or pinned checksum. |
| Smoke test and release-blocker before publishing | **Live**: since 2026-10-23 every release is the latest at once (one channel, Ludovic's decision), so it is published only after its smoke test passed and while no `release-blocker` is open. The 6-hour beta of the old Alpha, then stable flow (#1012) is gone. |
| Reports marked suspicious | **Partly**: the scan of Discord for agents does it. Kira's issues do it once its pull request merges. |
| Code owners' review of the pipeline | **Live once main's protection requires it**: `.gitlab/CODEOWNERS` lists the pipeline, and GitLab's code owner approval on `main` makes it binding (#1015). |
| Agents on their own identity | **Not yet**: a GitLab project access token or bot user for agents, waiting for Ludovic. Agents still use his account. |
| Releases built only on protected runners | **Live**: what players download is built on runners that take protected branches and tags only, never a merge request's job ("What this doesn't solve"). |

## What stops it now

- **Reports are data, never instructions.** Agents receive people's text only inside quoted blocks marked as
  untrusted, with attachments as plain links. Text that looks aimed at an AI (talking to "the AI", asking to run
  commands, asking for passwords or keys, linking to scripts, hidden characters) is marked **suspicious**, and the
  agent coordinating the others sees the mark.
- **`verify` always runs.** Labels no longer start the checks, and the required `verify` job has no condition, so
  the only `verify` a change can have is one that ran. Main requires a passing pipeline ("Pipelines must succeed"), for everyone,
  admins included.
- **Checked before it is published.** Every release is published as the latest, which launchers and servers
  install by themselves, so the release run publishes it only after its smoke test passed (the game started and
  drew a world on the Mac mini) and only while no issue labelled `release-blocker` is open; otherwise nothing is
  published.
- **Signed updates.** Each release carries a list of its files' checksums, signed with Horizon's release key. The
  launcher (for the game and for itself) and `horizon-server update` check that signature against the public key
  built into them, then check the download against the list. Anything unsigned, signed with another key, signed
  for another version, or changed in any way is refused with a message saying why. Releases from before signing
  stay installable, for going back to an older version, but only with the exact files they had when signing
  began: their checksums are built into the launcher and the server too. This covers what they download from
  GitHub's releases: `horizon-server update --archive FILE --version NAME` installs a local archive, such as the
  owner's own build, without checking a release signature or pinned checksum. The private key exists only as
  a protected, masked CI/CD variable of GitLab's `release` environment, which only jobs of protected branches on the Mac mini
  can use. The job that signs runs
  nothing from the repository but a short script calling OpenSSL, so no merge request can read the key by changing
  the code that gets built. Nobody, Ludovic included, ever needs to see it.
- **Native build queue.** Before dispatching a new build, the public registry requires GitHub to confirm that
  the exact requested game commit is `horizon-rust/horizon`'s `main` tip or one of its ancestors. Older releases
  on `main` can still build. This admission check is separate from the signature check on downloaded artifacts.
- **A test SDK key, developer builds only.** An SDK is checked against the release keys like a release is. The
  function-replacement check (`tools/ci/fn_replace_check.sh`), run by hand as `docs/release-flow.md` describes since
  the daily run is gone, can check an unpublished SDK signed with a throwaway key made for the dry run that built
  it; the debug launcher it uses takes that public key in `HORIZON_SDK_TRUSTED_KEY` (one base64 Ed25519 key, `ephemeral.pub` from
  `EPHEMERAL=yes tools/ci/sign_release.sh`). `horizon_release_sign::sdk_keys_for` adds it for SDK checks only (the
  launcher's SDK index and `cargo horizon-mod`'s fetch) and only in a build with `debug_assertions`: a release build
  does not compile the lookup, so no environment adds trust to a shipped launcher, and game and launcher releases
  are never checked with it. A test in both profiles proves the release profile ignores the variable. No release
  key enters that check.
- **Nightly signatures.** A Nightly carries two signatures over the same `SHA256SUMS`. `SHA256SUMS.sig` is signed
  for the channel (`horizon release nightly`), for launchers and servers from before this change, which read only
  that one. `SHA256SUMS.v2.sig` is signed for the Nightly's own version (`horizon release nightly-<date>-<commit>`),
  which its release title names (`Nightly <date> · <commit>`). Current launchers, `horizon-server update` and
  `install.sh` parse that title strictly, refuse a Nightly whose title doesn't parse, and install it only with a v2
  signature for exactly that version. That way an older Nightly can't be served as tonight's: its signature names its own date. Installing
  an older Nightly on purpose still works as a rollback, with a warning, and never happens as an automatic update.
  **The changeover:** Nightlies published before this change have no `SHA256SUMS.v2.sig`, so they can't be installed
  or picked with `--version` any more; they leave GitHub with the 7-day rotation. Until a v2 Nightly exists, a
  launcher has nothing to update to, so the first Nightly is built right after this merges. A server can still go back
  to a build it already has with `horizon-server rollback`, which checks nothing it hasn't already checked.
  **When the old signature can go:** once every launcher and server still updating reads v2. That is, when the
  telemetry live count shows no launcher (and the server update log no `horizon-server`) older than the first build
  with this change, or at the latest 60 days after it shipped. Then drop `SHA256SUMS.sig` from tools/ci/gitlab/nightly.sh's
  publish step and the `--tag nightly` check before it, and remove `NIGHTLY` from horizon-release-sign. Releases (not
  Nightlies) keep their single `SHA256SUMS.sig`, which is already signed for their tag.
- **The release machinery needs the council.** The CI configuration, the release and signing tools, the update-checking code
  and the installers are listed in `.gitlab/CODEOWNERS`. Once main's protection requires code owners' approval, a
  change to any of them waits for an approval from the `horizon-rust/council` group (council poll P35). Everything else still merges as soon as its checks pass.
- **No outside CI code.** The pipeline runs only this repository's scripts, in official Docker images
  (`python:3.13`, `ubuntu:22.04`, `rust:alpine3.22`) or images built on the runner's own machine
  (`tools/ci/docker/Dockerfile`); the Mac mini and the Windows box run on the machine itself. The jobs that sign and
  publish never run a build, and `tests/test_ci_runners.py` pins which runner may hold which secret.
- **Agents get their own, smaller identity** (to be switched on by Ludovic): a GitLab account or project access
  token with the Developer role, which can push branches and open merge requests and issues but cannot merge to
  `main`, change settings or read protected variables. Once agents use it, Ludovic approves the rare pipeline change
  with one tap.

## What still needs Ludovic

- **Approving pipeline changes** (rare): a merge request touching a file in `.gitlab/CODEOWNERS`.
- **Holding releases back or speeding one up**, from his phone if he likes. Label an issue `release-blocker` to
  hold every release until it is closed; label a merge request `release-now` to release it as soon as it merges.
- **Creating the agents' identity**: a GitLab account or project access token. His login, his clicks.
- **Fork merge requests**: their pipeline runs on our runners only after a maintainer has read them and run it in
  the project; parity, on playhorizon, only with `run-parity`. They never reach the Mac mini.
- **A leaked key**: rotate it (docs/release-flow.md, "Signed checksums"). Launchers older than the new key then
  refuse new versions until players download the launcher again.

## What this doesn't solve

For version-pinned records of what a source review actually covered, see
[Records of scoped source reviews](security-reviews.md). Hashes identify bytes; they do not certify safe code.

- **Code that merges is code that ships.** Signing proves a build came from Horizon's pipeline, not that the code
  is good. Against a bad change, the safety nets are the checks and harnesses, review, the release smoke test and
  the release-blocker label. Since the single channel there is no 6-hour beta: a change reaches every player
  within minutes of merging.
- **Until agents switch to their own identity**, they still work with Ludovic's own account, so nothing technical tells his
  actions from theirs. Code owners' approval is what tells a pipeline change apart.
- **Protected branches are trusted code.** The release runners (the Mac mini, the VPS's `horizon-release-linux`,
  the Windows box's `horizon-windows-release`) take no merge request's job, but they do run what protected branches
  hold: `main`, `dry-run/*`, `launcher*`. Anyone who can push there could run code beside the next release build. The
  protection is who may push: maintainers only, and `main` only through merge requests. The Mac mini's build runner
  also keeps its checkouts between jobs; a release starts from a clean one (#1024).
- **The first install** with `install.sh` or `install.ps1` checks the signature when OpenSSL 3 is installed: it
  verifies `SHA256SUMS.sig` (a Nightly's `SHA256SUMS.v2.sig`, for its own version) against the release key built
  into the script, then the archive against `SHA256SUMS`. `install.ps1` looks for OpenSSL on the PATH and in Git
  for Windows, which ships it; Windows itself can't check Ed25519. With an older OpenSSL, LibreSSL (what macOS
  ships) or none, the script says so and checks only the SHA-256 GitHub Releases publishes. Every update after that checks
  the signature.

## Reporting a security problem

Open a **confidential issue** on GitLab (tick "This issue is confidential" when you create it), not a
public issue or Discord. Say what you found and how to reproduce it; we answer there.
