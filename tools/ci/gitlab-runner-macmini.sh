#!/usr/bin/env bash
# The Mac mini: GitLab Runner with the shell executor (docs/ci-runners.md). It is the only machine that holds secrets,
# so both its runners are registered protected: they take jobs of protected branches and tags only, never a merge
# request's pipeline, and the secret environments' jobs run nowhere else (tests/test_ci_runners.py). The two run as
# two macOS accounts, so a build job can't touch what signs and publishes:
#
#   bash tools/ci/gitlab-runner-macmini.sh create                # prints the glab commands that create its runners
#   bash tools/ci/gitlab-runner-macmini.sh install-builds DIR    # as the maintainer's account: macmini-builds
#   sudo bash tools/ci/gitlab-runner-macmini.sh install-release DIR   # as an administrator: macmini-release
#   bash tools/ci/gitlab-runner-macmini.sh status                # (sudo: the release runner's part too)
#
# - macmini-builds (horizon-macos, horizon-parity-main, horizon-nightly), the maintainer's own account (the signing
#   keychain for the launcher's Developer ID is there: packaging/macos/README.md): macOS builds, parity-main and the
#   nightly audit, the Nightly's macOS and exporter legs. Long jobs; builds take turns through tools/ci/compile-lock.sh.
#   A LaunchAgent of that account's login session.
# - macmini-release (horizon-release), the standard account horizon-release: every job that holds a secret or signs,
#   publishes, tags or decides a release. Short jobs. A LaunchDaemon running as horizon-release, with its config and
#   scripts owned by root (horizon-release may read them, not change them) in a home no other account can read.
# Neither account may write Homebrew, whose programs both run: it belongs to a third account (HOMEBREW_OWNER, default
# horizon-brew), and install refuses to go on otherwise.
# Checkouts live in each account's ~/.horizon-ci/builds and stay between jobs (GitLab's fetch strategy, cleaned with git
# clean at each job). Before each fetch the runner runs git-slim.sh, and launchd runs runner-gc.sh every 30 minutes:
# copies taken from this checkout at install time, never a job's checkout.
# Homebrew holds gitlab-runner and what the jobs use (Homebrew's bash, OpenSSL 3 for signing, gh for the GitHub
# releases, crowdin, Python 3.13, sccache, coreutils, jq, rsync) and the JDK research-lock.json pins:
# `sudo -u horizon-brew brew install <packages>` before the first install (install-builds lists what is missing).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=tools/ci/gitlab-runner-common.sh
source "$here/gitlab-runner-common.sh"
RUNNERS='macmini-builds|horizon-macos,horizon-parity-main,horizon-nightly|ref_protected
macmini-release|horizon-release|ref_protected'
brew_prefix=/opt/homebrew
brew_owner=${HOMEBREW_OWNER:-horizon-brew}
release_user=${RELEASE_USER:-horizon-release}
builds=${BUILDS_LIMIT:-2} release=${RELEASE_LIMIT:-2}
packages="gitlab-runner bash coreutils openssl@3 gh crowdin python@3.13 sccache jq rsync"
path="PATH=$brew_prefix/bin:$brew_prefix/sbin:/usr/bin:/bin:/usr/sbin:/sbin"
runner=$brew_prefix/bin/gitlab-runner
export PATH="$brew_prefix/bin:$PATH"  # sudo's PATH has no Homebrew

# Homebrew must belong to neither runner account: a job could otherwise replace a program the other account runs.
check_brew() {
  local user
  for user in "$@"; do
    if [ "$(stat -f %Su "$brew_prefix")" = "$user" ] || sudo -n -u "$user" test -w "$brew_prefix/bin" 2> /dev/null \
      || { [ "$(id -un)" = "$user" ] && [ -w "$brew_prefix/bin" ]; }; then
      echo "error: $user can write Homebrew ($brew_prefix). Give it to its own account first:" >&2
      echo "  sudo sysadminctl -addUser $brew_owner -fullName 'Homebrew' -password -" >&2
      echo "  sudo chown -R $brew_owner $brew_prefix   # then: sudo -u $brew_owner $brew_prefix/bin/brew ..." >&2
      exit 1
    fi
  done
  local missing=() package java_major
  for package in $packages; do [ -d "$brew_prefix/opt/$package" ] || missing+=("$package"); done
  java_major=$(sed -n 's/.*"java_major": *\([0-9]*\).*/\1/p' "$here/../../research-lock.json" | head -1)
  /usr/libexec/java_home -v "$java_major" > /dev/null 2>&1 || missing+=("--cask temurin@$java_major")
  if [ "${#missing[@]}" -gt 0 ]; then
    echo "error: missing; install them with: sudo -u $brew_owner $brew_prefix/bin/brew install ${missing[*]}" >&2
    exit 1
  fi
}

# The runner-gc LaunchAgent or LaunchDaemon plist: runner-gc.sh every 30 minutes over BUILDS, as USER.
gc_plist() {
  local label=$1 home=$2 user=${3:-}
  cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  ${user:+<key>UserName</key><string>$user</string>}
  <key>ProgramArguments</key>
  <array><string>$brew_prefix/bin/bash</string><string>$home/runner-gc.sh</string></array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>${path#PATH=}</string>
        <key>BUILDS</key><string>$home/builds</string></dict>
  <key>StartInterval</key><integer>1800</integer>
  <key>StandardOutPath</key><string>$home/logs/runner-gc.log</string>
  <key>StandardErrorPath</key><string>$home/logs/runner-gc.log</string>
</dict>
</plist>
EOF
}

# The gitlab-runner plist: `gitlab-runner run` with CONFIG, kept alive, as USER (a LaunchDaemon) or the session's.
runner_plist() {
  local label=$1 config=$2 home=$3 user=${4:-}
  cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  ${user:+<key>UserName</key><string>$user</string>}
  <key>ProgramArguments</key>
  <array><string>$runner</string><string>run</string><string>--config</string><string>$config</string>
         <string>--working-directory</string><string>$home</string></array>
  <key>EnvironmentVariables</key><dict><key>PATH</key><string>${path#PATH=}</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$home/logs/gitlab-runner.log</string>
  <key>StandardErrorPath</key><string>$home/logs/gitlab-runner.log</string>
</dict>
</plist>
EOF
}

# The options both runners register with, in OPTS.
common_opts() {
  local home=$1
  OPTS=(--executor shell --shell bash --builds-dir "$home/builds" --cache-dir "$home/cache" --env "$path"
        --pre-get-sources-script "bash $home/git-slim.sh \"\$CI_PROJECT_DIR\" || true")
}

install_builds() {
  local dir=${1:?usage: install-builds TOKEN_DIR} home=$HOME/.horizon-ci config=$HOME/.gitlab-runner/config.toml
  local agents=$HOME/Library/LaunchAgents
  [ "$(uname)" = Darwin ] || { echo "error: this is the Mac mini's script" >&2; exit 1; }
  [ "$(id -u)" != 0 ] || { echo "error: run install-builds as the maintainer's account, not root" >&2; exit 1; }
  [ "$(id -un)" != "$release_user" ] || { echo "error: $release_user is the release runner's account" >&2; exit 1; }
  read_token "$dir/macmini-builds.token" > /dev/null
  check_brew "$(id -un)"
  # The Homebrew service of the old setup, if any: this LaunchAgent replaces it.
  launchctl unload "$agents/homebrew.mxcl.gitlab-runner.plist" 2> /dev/null || true
  mkdir -p "$home/builds" "$home/cache" "$home/logs" "$agents"
  chmod 700 "$home"
  cp "$here/git-slim.sh" "$here/runner-gc.sh" "$home/"
  fresh_config "$config" "$builds"
  common_opts "$home"
  register "$config" macmini-builds "$dir" --limit "$builds" "${OPTS[@]}"
  gc_plist dev.horizon.runner-gc "$home" > "$agents/dev.horizon.runner-gc.plist"
  runner_plist dev.horizon.gitlab-runner "$config" "$home" > "$agents/dev.horizon.gitlab-runner.plist"
  for label in dev.horizon.runner-gc dev.horizon.gitlab-runner; do
    launchctl unload "$agents/$label.plist" 2> /dev/null || true
    launchctl load "$agents/$label.plist"
  done
  show_runners "$config"
}

install_release() {
  local dir=${1:?usage: install-release TOKEN_DIR} user_home home config daemons=/Library/LaunchDaemons
  [ "$(uname)" = Darwin ] || { echo "error: this is the Mac mini's script" >&2; exit 1; }
  [ "$(id -u)" = 0 ] || { echo "error: run install-release with sudo" >&2; exit 1; }
  id "$release_user" > /dev/null 2>&1 || {
    echo "error: no account $release_user: sudo sysadminctl -addUser $release_user -fullName 'Horizon release' -password -" >&2
    exit 1; }
  read_token "$dir/macmini-release.token" > /dev/null
  check_brew "$release_user" "${SUDO_USER:-}"
  user_home=$(dscl . -read "/Users/$release_user" NFSHomeDirectory | awk '{print $2}')
  home=$user_home/.horizon-ci config=$home/config.toml
  # The account's home: its own only. Its runner's folder, config and scripts: root's, which it may read and run.
  chmod 700 "$user_home"
  mkdir -p "$home/builds" "$home/cache" "$home/logs"
  chown root:wheel "$home"
  chmod 755 "$home"
  chown "$release_user" "$home/builds" "$home/cache" "$home/logs"
  chmod 700 "$home/builds" "$home/cache" "$home/logs"
  install -o root -g wheel -m 755 "$here/git-slim.sh" "$here/runner-gc.sh" "$home/"
  fresh_config "$config" "$release"
  common_opts "$home"
  register "$config" macmini-release "$dir" --limit "$release" "${OPTS[@]}"
  chown root:wheel "$config" "$home/.runner_system_id" 2> /dev/null || true
  chmod 600 "$config"
  chmod +a "$release_user allow read" "$config"
  [ ! -f "$home/.runner_system_id" ] || chmod 644 "$home/.runner_system_id"
  gc_plist dev.horizon.runner-gc-release "$home" "$release_user" > "$daemons/dev.horizon.runner-gc-release.plist"
  runner_plist dev.horizon.gitlab-runner-release "$config" "$home" "$release_user" \
    > "$daemons/dev.horizon.gitlab-runner-release.plist"
  for label in dev.horizon.runner-gc-release dev.horizon.gitlab-runner-release; do
    chown root:wheel "$daemons/$label.plist"
    chmod 644 "$daemons/$label.plist"
    launchctl unload "$daemons/$label.plist" 2> /dev/null || true
    launchctl load "$daemons/$label.plist"
  done
  show_runners "$config"
}

status() {
  echo "macmini-builds ($(id -un)):"
  show_runners "$HOME/.gitlab-runner/config.toml" 2> /dev/null || echo "  not installed for this account"
  launchctl list | grep -E 'dev\.horizon\.(gitlab-runner|runner-gc)$' || true
  if [ "$(id -u)" = 0 ]; then
    local home
    home=$(dscl . -read "/Users/$release_user" NFSHomeDirectory 2> /dev/null | awk '{print $2}')/.horizon-ci
    echo "macmini-release ($release_user):"
    show_runners "$home/config.toml" 2> /dev/null || echo "  not installed"
    launchctl list | grep -E 'dev\.horizon\..*-release$' || true
  fi
  df -h "$HOME" | tail -1
}

case "${1:-}" in
  create) print_create ;;
  install-builds) install_builds "${2:-}" ;;
  install-release) install_release "${2:-}" ;;
  status) status ;;
  *) sed -n '7,10p' "$0"; exit 2 ;;
esac
