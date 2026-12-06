#!/usr/bin/env bash
# The CI VPS (14 vCPU, 62 GB, no GPU): GitLab Runner with the Docker executor (docs/ci-runners.md).
#
#   bash tools/ci/gitlab-runner-vps.sh create              # prints the glab commands that create its runners
#   sudo bash tools/ci/gitlab-runner-vps.sh install DIR    # DIR/<runner>.token for each; again to update
#   sudo bash tools/ci/gitlab-runner-vps.sh images         # the checks image again, and ubuntu:22.04
#   sudo bash tools/ci/gitlab-runner-vps.sh status
#
# Four runners, each its own entry in /etc/gitlab-runner/config.toml, every job on the horizon-ci network (the host
# and private networks firewalled off: gitlab-runner-common.sh):
# - vps-checks (horizon-checks): verify's parts and the crate checks of merge requests and unprotected try runs, in the
#   checks image (tools/ci/docker/Dockerfile). /srv/horizon-ci/mr, a file system of its own, holds their cache (at
#   /cache: one cargo home and a build folder per job name and slot, tools/ci/build_folder.sh) and their checkouts.
# - vps-main (horizon-checks-main): the same jobs for main and the other protected refs. Registered protected, with its
#   own file system (/srv/horizon-ci/main), so nothing a merge request's job left (a cargo config, a build script's
#   output, a git hook) reaches main's verdicts, which the release train reads.
# - vps-light (horizon-light): scripts that need Python and git, no Rust; many at once, small. Nothing kept between
#   jobs: each starts from a fresh container and clone.
# - vps-release-linux (horizon-release-linux): the Linux builds players download, in fresh ubuntu:22.04 and Alpine
#   containers. Registered protected; no volume from the host and nothing kept between jobs.
# No runner here holds a secret: the secret environments' jobs run on the Mac mini (tests/test_ci_runners.py). Docker's
# own storage (/var/lib/docker) belongs on a partition of its own too (docs/ci-runners.md).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=tools/ci/gitlab-runner-common.sh
source "$here/gitlab-runner-common.sh"
RUNNERS='vps-checks|horizon-checks|not_protected
vps-main|horizon-checks-main|ref_protected
vps-light|horizon-light|not_protected
vps-release-linux|horizon-release-linux|ref_protected'
config=/etc/gitlab-runner/config.toml
root=${HORIZON_CI_ROOT:-/srv/horizon-ci}
mr_disk=${MR_DISK:-200G} main_disk=${MAIN_DISK:-120G}
checks=${CHECKS_RUNNERS:-3} main=${MAIN_RUNNERS:-2} light=${LIGHT_RUNNERS:-6} release=${RELEASE_RUNNERS:-2}

# The checks image, and ubuntu:22.04 for the checks that need the release container's glibc (.checks-ubuntu): the checks
# runners never pull, so both must be here. Run again after a change to tools/ci/docker/Dockerfile or rust-version.
images() {
  docker build --quiet --target checks --build-arg "RUST_VERSION=$(cat "$here/rust-version")" \
    -t horizon-ci/checks:1 "$here/docker"
  docker pull --quiet ubuntu:22.04 > /dev/null
}

install() {
  local dir=${1:?usage: install TOKEN_DIR} pool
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
  job_network
  prune_weekly
  disk_guard "${DISK_FLOOR_GB:-30}"
  bounded_dir "$root/mr" "$mr_disk"
  bounded_dir "$root/main" "$main_disk"
  for pool in mr main; do mkdir -p "$root/$pool/cache" "$root/$pool/builds"; done
  fresh_config "$config" $((checks + main + light + release))
  # Images built here only: never pulled, so no image of that name from a registry can stand in for them.
  local docker=(--executor docker --docker-network-mode "$JOB_NETWORK" --docker-disable-cache)
  local checks_opts=(--docker-image horizon-ci/checks:1 --docker-pull-policy never --docker-allowed-pull-policies never
                     --docker-memory 20g --docker-shm-size 2147483648 --builds-dir /builds)
  register "$config" vps-checks "$dir" "${docker[@]}" --limit "$checks" "${checks_opts[@]}" \
    --docker-volumes "$root/mr/cache:/cache" --docker-volumes "$root/mr/builds:/builds"
  register "$config" vps-main "$dir" "${docker[@]}" --limit "$main" "${checks_opts[@]}" \
    --docker-volumes "$root/main/cache:/cache" --docker-volumes "$root/main/builds:/builds"
  register "$config" vps-light "$dir" "${docker[@]}" --limit "$light" --docker-image python:3.13 \
    --docker-pull-policy if-not-present --docker-memory 2g --docker-cpus 1
  register "$config" vps-release-linux "$dir" "${docker[@]}" --limit "$release" --docker-image ubuntu:22.04 \
    --docker-pull-policy always --docker-memory 24g
  systemctl enable --now gitlab-runner > /dev/null
  gitlab-runner restart
  show_runners "$config"
}

case "${1:-}" in
  create) print_create ;;
  install) install "${2:-}" ;;
  images) images ;;
  status) show_runners "$config"; df -h "$root/mr" "$root/main" /var/lib/docker | tail -n +2 ;;
  *) sed -n '2,8p' "$0"; exit 2 ;;
esac
