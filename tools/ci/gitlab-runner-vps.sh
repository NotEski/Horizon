#!/usr/bin/env bash
# The CI VPS (14 vCPU, 62 GB, no GPU): GitLab Runner with the Docker executor (docs/ci-runners.md).
#
#   bash tools/ci/gitlab-runner-vps.sh create              # prints the glab commands that create its runners
#   sudo bash tools/ci/gitlab-runner-vps.sh install DIR    # DIR/<runner>.token for each; again to update
#   sudo bash tools/ci/gitlab-runner-vps.sh images         # rebuilds the checks image only
#   bash tools/ci/gitlab-runner-vps.sh status
#
# Three runners, each its own entry in /etc/gitlab-runner/config.toml:
# - vps-checks (horizon-checks): verify's parts and the crate checks of merge requests and main, in the checks image
#   (tools/ci/docker/Dockerfile). /srv/horizon-ci/cache is mounted at /cache: one cargo home and a build folder per job
#   name and slot (tools/ci/build_folder.sh), so a part rebuilds only what changed. Nothing built there ships.
# - vps-light (horizon-light): scripts that need Python and git, no Rust; many at once, small.
# - vps-release-linux (horizon-release-linux): the Linux builds players download, in fresh ubuntu:22.04 and Alpine
#   containers. Registered protected: it takes jobs of protected branches and tags only, so no merge request's code
#   ever ran on it; no volume from the host and no build cache between jobs (each job clones afresh).
# No runner here holds a secret: the secret environments' jobs run on the Mac mini (tests/test_ci_runners.py).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=tools/ci/gitlab-runner-common.sh
source "$here/gitlab-runner-common.sh"
RUNNERS='vps-checks|horizon-checks|not_protected
vps-light|horizon-light|not_protected
vps-release-linux|horizon-release-linux|ref_protected'
config=/etc/gitlab-runner/config.toml
cache=${HORIZON_CI_CACHE:-/srv/horizon-ci/cache}
checks=${CHECKS_RUNNERS:-3} light=${LIGHT_RUNNERS:-6} release=${RELEASE_RUNNERS:-2}

images() {
  docker build --quiet --target checks --build-arg "RUST_VERSION=$(cat "$here/rust-version")" \
    -t horizon-ci/checks:1 "$here/docker"
}

install() {
  local dir=${1:?usage: install TOKEN_DIR}
  [ "$(id -u)" = 0 ] || { echo "error: run install with sudo" >&2; exit 1; }
  command -v docker > /dev/null || { echo "error: install Docker first (docs/ci-runners.md)" >&2; exit 1; }
  if ! command -v gitlab-runner > /dev/null; then
    # GitLab's own package repository, signed; its script adds the apt source and key.
    curl -fsSL https://packages.gitlab.com/install/repositories/runner/gitlab-runner/script.deb.sh | bash
    apt-get install -y gitlab-runner
  fi
  # Check every token before changing anything.
  while IFS='|' read -r name _ _; do read_token "$dir/$name.token" > /dev/null; done <<< "$RUNNERS"
  images
  mkdir -p "$cache"
  fresh_config "$config" $((checks + light + release))
  register "$config" vps-checks "$dir" --executor docker --limit "$checks" --docker-image horizon-ci/checks:1 \
    --docker-pull-policy if-not-present --docker-volumes "$cache:/cache" --docker-memory 20g \
    --docker-shm-size 2147483648
  register "$config" vps-light "$dir" --executor docker --limit "$light" --docker-image python:3.13 \
    --docker-pull-policy if-not-present --docker-memory 2g --docker-cpus 1
  register "$config" vps-release-linux "$dir" --executor docker --limit "$release" --docker-image ubuntu:22.04 \
    --docker-pull-policy always --docker-disable-cache --docker-memory 24g
  systemctl enable --now gitlab-runner > /dev/null
  gitlab-runner restart
  gitlab-runner verify --config "$config"
}

case "${1:-}" in
  create) print_create ;;
  install) install "${2:-}" ;;
  images) images ;;
  status) gitlab-runner list --config "$config" 2>&1; df -h "$cache" | tail -1 ;;
  *) sed -n '2,8p' "$0"; exit 2 ;;
esac
