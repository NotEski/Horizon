#!/usr/bin/env bash
# The Mac mini: GitLab Runner with the shell executor, as the maintainer's own account (docs/ci-runners.md). It is the
# only machine that holds secrets, so both its runners are registered protected: they take jobs of protected branches
# and tags only, never a merge request's pipeline, and the secret environments' jobs run nowhere else
# (tests/test_ci_runners.py).
#
#   bash tools/ci/gitlab-runner-macmini.sh create          # prints the glab commands that create its runners
#   bash tools/ci/gitlab-runner-macmini.sh install DIR     # DIR/<runner>.token for each; again to update
#   bash tools/ci/gitlab-runner-macmini.sh status
#
# - macmini-builds (horizon-macos, horizon-parity-main, horizon-nightly): macOS builds, parity-main and the nightly
#   audit, the Nightly's macOS and exporter legs. Long jobs; builds take turns through tools/ci/compile-lock.sh.
# - macmini-release (horizon-release): every job that holds a secret or signs, publishes, tags or decides a release.
#   Short jobs, so they never wait behind a build.
# Checkouts live in ~/.horizon-ci/builds and stay between jobs (GitLab's fetch strategy, cleaned with git clean at
# each job). Before each fetch the runner runs git-slim.sh, and launchd runs runner-gc.sh every 30 minutes: copies
# taken from this checkout at install time into ~/.horizon-ci, never a job's checkout.
# Needs Homebrew; installs gitlab-runner and what the jobs use (Homebrew's bash, OpenSSL 3 for signing, gh for the
# GitHub releases, crowdin, Python 3.13, sccache, coreutils, jq, rsync) and the JDK research-lock.json pins.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=tools/ci/gitlab-runner-common.sh
source "$here/gitlab-runner-common.sh"
RUNNERS='macmini-builds|horizon-macos,horizon-parity-main,horizon-nightly|ref_protected
macmini-release|horizon-release|ref_protected'
home=$HOME/.horizon-ci
config=$HOME/.gitlab-runner/config.toml
builds=${BUILDS_LIMIT:-2} release=${RELEASE_LIMIT:-2}
packages="gitlab-runner bash coreutils openssl@3 gh crowdin python@3.13 sccache jq rsync"
plist=$HOME/Library/LaunchAgents/dev.horizon.runner-gc.plist

install() {
  local dir=${1:?usage: install TOKEN_DIR} java_major
  [ "$(uname)" = Darwin ] || { echo "error: this is the Mac mini's script" >&2; exit 1; }
  [ "$(id -u)" != 0 ] || { echo "error: run as the maintainer's account, not root" >&2; exit 1; }
  while IFS='|' read -r name _ _; do read_token "$dir/$name.token" > /dev/null; done <<< "$RUNNERS"
  # shellcheck disable=SC2086 # one word per package
  brew install --quiet $packages
  java_major=$(sed -n 's/.*"java_major": *\([0-9]*\).*/\1/p' "$here/../../research-lock.json" | head -1)
  /usr/libexec/java_home -v "$java_major" > /dev/null 2>&1 || brew install --quiet --cask "temurin@$java_major"
  mkdir -p "$home/builds" "$home/cache"
  cp "$here/git-slim.sh" "$here/runner-gc.sh" "$home/"
  fresh_config "$config" $((builds + release))
  local common=(--executor shell --shell bash --builds-dir "$home/builds" --cache-dir "$home/cache"
                --env "PATH=/opt/homebrew/bin:/opt/homebrew/sbin:/usr/bin:/bin:/usr/sbin:/sbin"
                --pre-get-sources-script "bash $home/git-slim.sh \"\$CI_PROJECT_DIR\" || true")
  register "$config" macmini-builds "$dir" --limit "$builds" "${common[@]}"
  register "$config" macmini-release "$dir" --limit "$release" "${common[@]}"
  # runner-gc.sh every 30 minutes, as this account.
  mkdir -p "$(dirname "$plist")"
  cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.horizon.runner-gc</string>
  <key>ProgramArguments</key>
  <array><string>/opt/homebrew/bin/bash</string><string>$home/runner-gc.sh</string></array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
        <key>BUILDS</key><string>$home/builds</string></dict>
  <key>StartInterval</key><integer>1800</integer>
  <key>StandardOutPath</key><string>$home/runner-gc.log</string>
  <key>StandardErrorPath</key><string>$home/runner-gc.log</string>
</dict>
</plist>
EOF
  launchctl unload "$plist" 2> /dev/null || true
  launchctl load "$plist"
  brew services restart gitlab-runner
  gitlab-runner verify --config "$config"
}

case "${1:-}" in
  create) print_create ;;
  install) install "${2:-}" ;;
  status) gitlab-runner list --config "$config" 2>&1; brew services info gitlab-runner | head -3
          tail -3 "$home/runner-gc.log" 2> /dev/null || true; df -h "$home" | tail -1 ;;
  *) sed -n '7,9p' "$0"; exit 2 ;;
esac
