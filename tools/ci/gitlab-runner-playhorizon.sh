#!/usr/bin/env bash
# playhorizon (the partner's server, 8 vCPU): GitLab Runner with the Docker executor (docs/ci-runners.md). The partner
# can reach this machine, so it never holds a secret and never decides or builds a release: its runners are
# unprotected and take no job that names an environment (tests/test_ci_runners.py).
#
#   bash tools/ci/gitlab-runner-playhorizon.sh create              # prints the glab commands that create its runners
#   sudo bash tools/ci/gitlab-runner-playhorizon.sh install DIR    # DIR/<runner>.token for each; again to update
#   sudo bash tools/ci/gitlab-runner-playhorizon.sh images         # rebuilds the game image only
#   sudo bash tools/ci/gitlab-runner-playhorizon.sh status
#
# - playhorizon-game (horizon-game): the vanilla harnesses (parity on merge requests, try runs' JFR analysis) in the
#   game image (tools/ci/docker/Dockerfile: JDK, Python 3.13, lavapipe, Xvfb). The game's jars, imported once with
#   `python3 tools/lab.py` (HORIZON_SHARED_SOURCE on the host: `minecraft/` and `tools/` of a .local, never decompiled
#   sources, which install refuses), are mounted read-only at /horizon/shared-source. /srv/horizon-ci/game, a file
#   system of its own, holds /cache (the cargo home and the prepared resources) and the checkouts, which keep their
#   .local/ parity state and probe builds between jobs.
# - playhorizon-light (horizon-light): Python and git, no Rust; a fresh container and clone each job.
# Every job runs on the horizon-ci network: the host and private networks are firewalled off (gitlab-runner-common.sh).
# Containers run on CPUs RUNNER_CPU_LIST (default 4-7), so 0-3 stay for the servers and benchmarks.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=tools/ci/gitlab-runner-common.sh
source "$here/gitlab-runner-common.sh"
RUNNERS='playhorizon-game|horizon-game|not_protected
playhorizon-light|horizon-light|not_protected'
config=/etc/gitlab-runner/config.toml
root=${HORIZON_CI_ROOT:-/srv/horizon-ci} game_disk=${GAME_DISK:-150G}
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
  # Merge requests' code reads this mount: the jars, not Mojang's decompiled source.
  if [ -n "$(find "$source_dir" -maxdepth 4 -type d -name sources -print -quit)" ]; then
    echo "error: $source_dir holds decompiled sources (a sources/ folder); remove them, the harnesses don't need them" >&2
    exit 1
  fi
  if ! command -v gitlab-runner > /dev/null; then
    curl -fsSL https://packages.gitlab.com/install/repositories/runner/gitlab-runner/script.deb.sh | bash
    apt-get install -y gitlab-runner
  fi
  while IFS='|' read -r name _ _; do read_token "$dir/$name.token" > /dev/null; done <<< "$RUNNERS"
  images
  job_network
  prune_weekly
  disk_guard "${DISK_FLOOR_GB:-30}"
  bounded_dir "$root/game" "$game_disk"
  mkdir -p "$root/game/cache" "$root/game/builds"
  fresh_config "$config" $((game + light))
  local docker=(--executor docker --docker-network-mode "$JOB_NETWORK" --docker-disable-cache --docker-cpuset-cpus "$cpus")
  # The game image is built here only: never pulled, so no image of that name from a registry can stand in for it.
  register "$config" playhorizon-game "$dir" "${docker[@]}" --limit "$game" --docker-image horizon-ci/game:1 \
    --docker-pull-policy never --docker-allowed-pull-policies never --docker-memory 16g \
    --docker-shm-size 2147483648 --builds-dir /builds --docker-volumes "$root/game/cache:/cache" \
    --docker-volumes "$root/game/builds:/builds" --docker-volumes "$source_dir:/horizon/shared-source:ro"
  register "$config" playhorizon-light "$dir" "${docker[@]}" --limit "$light" --docker-image python:3.13 \
    --docker-pull-policy if-not-present --docker-memory 2g
  systemctl enable --now gitlab-runner > /dev/null
  gitlab-runner restart
  show_runners "$config"
}

case "${1:-}" in
  create) print_create ;;
  install) install "${2:-}" ;;
  images) images ;;
  status) show_runners "$config"; df -h "$root/game" /var/lib/docker | tail -n +2 ;;
  *) sed -n '5,9p' "$0"; exit 2 ;;
esac
