#!/usr/bin/env bash
# playhorizon (the partner's server, 8 vCPU): GitLab Runner with the Docker executor (docs/ci-runners.md). The partner
# can reach this machine, so it never holds a secret and never decides or builds a release: its runners are
# unprotected and take no job that names an environment (tests/test_ci_runners.py).
#
#   bash tools/ci/gitlab-runner-playhorizon.sh create              # prints the glab commands that create its runners
#   sudo bash tools/ci/gitlab-runner-playhorizon.sh install DIR    # DIR/<runner>.token for each; again to update
#   sudo bash tools/ci/gitlab-runner-playhorizon.sh images         # rebuilds the game image only
#   bash tools/ci/gitlab-runner-playhorizon.sh status
#
# - playhorizon-game (horizon-game): the vanilla harnesses (parity on merge requests, try runs' JFR analysis) in the
#   game image (tools/ci/docker/Dockerfile: JDK, Python 3.13, lavapipe, Xvfb). The maintainer's own imported Minecraft
#   (HORIZON_SHARED_SOURCE on the host, made once with `python3 tools/lab.py`) is mounted read-only at
#   /horizon/shared-source; /srv/horizon-ci/cache at /cache holds the cargo home and the prepared resources. The
#   checkout, with its .local/ parity state and probe builds, stays between jobs in the runner's build volume.
# - playhorizon-light (horizon-light): Python and git, no Rust.
# Containers run on CPUs RUNNER_CPU_LIST (default 4-7), so 0-3 stay for the servers and benchmarks.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=tools/ci/gitlab-runner-common.sh
source "$here/gitlab-runner-common.sh"
RUNNERS='playhorizon-game|horizon-game|not_protected
playhorizon-light|horizon-light|not_protected'
config=/etc/gitlab-runner/config.toml
cache=${HORIZON_CI_CACHE:-/srv/horizon-ci/cache}
source_dir=${HORIZON_SHARED_SOURCE:-/srv/horizon-ci/shared-source}
cpus=${RUNNER_CPU_LIST:-4-7} game=${GAME_RUNNERS:-2} light=${LIGHT_RUNNERS:-4}

images() {
  docker build --quiet --target game --build-arg "RUST_VERSION=$(cat "$here/rust-version")" \
    -t horizon-ci/game:1 "$here/docker"
}

install() {
  local dir=${1:?usage: install TOKEN_DIR}
  [ "$(id -u)" = 0 ] || { echo "error: run install with sudo" >&2; exit 1; }
  command -v docker > /dev/null || { echo "error: install Docker first (docs/ci-runners.md)" >&2; exit 1; }
  [ -d "$source_dir/minecraft" ] || { echo "error: no imported Minecraft in $source_dir (docs/ci-runners.md)" >&2; exit 1; }
  if ! command -v gitlab-runner > /dev/null; then
    curl -fsSL https://packages.gitlab.com/install/repositories/runner/gitlab-runner/script.deb.sh | bash
    apt-get install -y gitlab-runner
  fi
  while IFS='|' read -r name _ _; do read_token "$dir/$name.token" > /dev/null; done <<< "$RUNNERS"
  images
  mkdir -p "$cache"
  fresh_config "$config" $((game + light))
  register "$config" playhorizon-game "$dir" --executor docker --limit "$game" --docker-image horizon-ci/game:1 \
    --docker-pull-policy if-not-present --docker-cpuset-cpus "$cpus" --docker-memory 16g \
    --docker-shm-size 2147483648 --docker-volumes "$cache:/cache" \
    --docker-volumes "$source_dir:/horizon/shared-source:ro"
  register "$config" playhorizon-light "$dir" --executor docker --limit "$light" --docker-image python:3.13 \
    --docker-pull-policy if-not-present --docker-cpuset-cpus "$cpus" --docker-memory 2g
  systemctl enable --now gitlab-runner > /dev/null
  gitlab-runner restart
  gitlab-runner verify --config "$config"
}

case "${1:-}" in
  create) print_create ;;
  install) install "${2:-}" ;;
  images) images ;;
  status) gitlab-runner list --config "$config" 2>&1; df -h "$cache" | tail -1 ;;
  *) sed -n '5,9p' "$0"; exit 2 ;;
esac
