# Sourced by tools/ci/gitlab-runner-{vps,playhorizon,macmini}.sh: what every machine's setup shares.
#
# A runner's tags and protection are set in GitLab when the runner is created, not when the machine registers it: so
# each setup script lists its runners once (RUNNERS: name, tags, access level) and prints, with `create`, the glab
# commands that create them on gitlab.com/horizon-rust/horizon and write each authentication token into its own file
# (mode 600). `install TOKEN_DIR` then reads <TOKEN_DIR>/<name>.token for each runner: a token is never typed on a
# command line, put in a process's arguments (gitlab-runner takes it from CI_SERVER_TOKEN in its environment), printed
# (`status` lists names only: `gitlab-runner list` would print whole tokens) or kept in the repository.
GITLAB_URL=${GITLAB_URL:-https://gitlab.com}
GITLAB_PROJECT_ID=${GITLAB_PROJECT_ID:-89912221}

# One line per runner, from the machine's RUNNERS: name|tags|access level (ref_protected or not_protected).
print_create() {
  local name tags access
  echo "# Run where glab is signed in as a maintainer of horizon-rust/horizon; then copy the token files to this"
  echo "# machine (mode 600) and run: $0 install <that folder>"
  echo "umask 077"
  while IFS='|' read -r name tags access; do
    [ -n "$name" ] || continue
    echo "glab api --method POST user/runners -f runner_type=project_type -f project_id=$GITLAB_PROJECT_ID" \
      "-f description=$name -f tag_list=$tags -f access_level=$access -f run_untagged=false -f locked=true" \
      "| python3 -c 'import json,sys; print(json.load(sys.stdin)[\"token\"], end=\"\")' > $name.token"
  done <<< "$RUNNERS"
}

# The token in FILE, checked: a runner authentication token, readable by its owner only.
read_token() {
  local file=$1 mode token
  [ -f "$file" ] || { echo "error: no token file $file (see: $0 create)" >&2; return 1; }
  mode=$(stat -c %a "$file" 2>/dev/null || stat -f %Lp "$file")
  case "$mode" in
    600|400) ;;
    *) echo "error: $file is mode $mode: chmod 600 it first" >&2; return 1 ;;
  esac
  token=$(tr -d '[:space:]' < "$file")
  case "$token" in
    glrt-*) printf '%s' "$token" ;;
    *) echo "error: $file holds no runner authentication token (glrt-...)" >&2; return 1 ;;
  esac
}

# register CONFIG NAME TOKEN_DIR [gitlab-runner register options...]: adds the runner to CONFIG.
register() {
  local config=$1 name=$2 dir=$3 token
  shift 3
  token=$(read_token "$dir/$name.token")
  CI_SERVER_TOKEN=$token gitlab-runner register --non-interactive --config "$config" --url "$GITLAB_URL" \
    --name "$name" "$@" > /dev/null
  echo "registered $name"
}

# A fresh config.toml with the machine's job limit; register adds each runner to it. Re-running install rewrites it,
# so a changed limit or volume takes effect, and the same tokens register again.
fresh_config() {
  local config=$1 concurrent=$2
  mkdir -p "$(dirname "$config")"
  umask 077  # the config and its previous copy hold tokens
  [ ! -f "$config" ] || { cp "$config" "$config.previous"; chmod 600 "$config.previous"; }
  printf 'concurrent = %s\ncheck_interval = 3\nshutdown_timeout = 0\n\n[session_server]\n  session_timeout = 1800\n' \
    "$concurrent" > "$config"
  chmod 600 "$config"
}

# The runners in CONFIG by name, and whether GitLab accepts them: never `gitlab-runner list`, which prints the tokens.
show_runners() {
  local config=$1
  sed -n 's/^ *name *= *"\(.*\)"$/  \1/p' "$config"
  if gitlab-runner verify --config "$config" 2>&1 | grep -q 'is not valid\|ERROR'; then
    echo "  GitLab refused a runner: run install again with fresh tokens"
  else
    echo "  GitLab accepts them"
  fi
}

# The Docker machines (the CI VPS, playhorizon). Jobs run on a network of their own, horizon-ci (bridge hzci0, no
# traffic between containers, no IPv6), and the firewall below keeps them off the host and off every private network:
# they reach the internet over IPv4 only. Its rules are an nftables table of their own, inet horizon_ci, which neither
# Docker, `iptables -F`/`iptables-restore`, ufw nor firewalld touches when they reload. gitlab-runner starts only after
# `horizon-ci-firewall check` finds the table and the network as made here, and stops whenever the firewall unit does
# (BindsTo): no job runs unfiltered.
JOB_NETWORK=horizon-ci
FIREWALL=/usr/local/sbin/horizon-ci-firewall
job_network() {
  command -v nft > /dev/null || apt-get install -y nftables > /dev/null
  docker network inspect "$JOB_NETWORK" > /dev/null 2>&1 \
    || docker network create --driver bridge --ipv6=false -o com.docker.network.bridge.name=hzci0 \
      -o com.docker.network.bridge.enable_icc=false "$JOB_NETWORK" > /dev/null
  cat > "$FIREWALL" <<'SH'
#!/bin/sh
# horizon-ci-firewall apply|check: jobs on hzci0 (the horizon-ci Docker network) reach the internet over IPv4 only:
# not the host, not a private address, nothing over IPv6. A drop in this table is final, whatever Docker's own chains
# accept. Both steps fail unless the network is the one gitlab-runner-common.sh made.
set -e
network=$(docker network inspect -f \
  '{{.Driver}} {{index .Options "com.docker.network.bridge.name"}} {{index .Options "com.docker.network.bridge.enable_icc"}} {{.EnableIPv6}}' \
  horizon-ci)
if [ "$network" != "bridge hzci0 false false" ]; then
  echo "horizon-ci-firewall: the horizon-ci network is '$network', not 'bridge hzci0 false false':" \
    "docker network rm horizon-ci, then run install again" >&2
  exit 1
fi
case "$1" in
  apply) nft -f - <<'NFT' ;;
table inet horizon_ci
delete table inet horizon_ci
table inet horizon_ci {
  chain forward {
    type filter hook forward priority -10; policy accept;
    iifname "hzci0" meta nfproto ipv6 drop
    iifname "hzci0" ct state established,related return
    iifname "hzci0" ip daddr { 0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 127.0.0.0/8, 169.254.0.0/16, 172.16.0.0/12,
                               192.168.0.0/16, 224.0.0.0/3 } drop
  }
  chain input {
    type filter hook input priority -10; policy accept;
    iifname "hzci0" meta nfproto ipv6 drop
    iifname "hzci0" ct state new drop
  }
}
NFT
  check) nft list chain inet horizon_ci forward > /dev/null && nft list chain inet horizon_ci input > /dev/null ;;
  *) echo "usage: $0 apply|check" >&2; exit 2 ;;
esac
SH
  chmod 755 "$FIREWALL"
  # Applied again after each Docker start and nftables reload (whose `flush ruleset` would drop it).
  cat > /etc/systemd/system/horizon-ci-firewall.service <<UNIT
[Unit]
Description=Keep Horizon CI jobs off the host and private networks
After=docker.service nftables.service
Requires=docker.service
PartOf=docker.service nftables.service
ReloadPropagatedFrom=nftables.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=$FIREWALL apply
ExecReload=$FIREWALL apply

[Install]
WantedBy=docker.service
UNIT
  mkdir -p /etc/systemd/system/gitlab-runner.service.d
  cat > /etc/systemd/system/gitlab-runner.service.d/horizon-ci-firewall.conf <<UNIT
[Unit]
After=horizon-ci-firewall.service
BindsTo=horizon-ci-firewall.service
PartOf=horizon-ci-firewall.service

[Service]
ExecStartPre=$FIREWALL check
UNIT
  systemctl daemon-reload
  systemctl enable horizon-ci-firewall.service > /dev/null
  systemctl restart horizon-ci-firewall.service
  "$FIREWALL" check
}

# Whether FILE's blocks are all allocated on the host: a sparse or hole-punched image would fill the host's disk as
# jobs write to it, instead of stopping at its own size.
fully_allocated() {
  [ "$(du -B1 "$1" | cut -f1)" -ge "$(stat -c %s "$1")" ]
}

# DIR on a file system of its own, SIZE big (a loop-mounted image beside it, in /etc/fstab): a job that fills it fills
# only it, never the host's disk. Made once. An existing mount is kept: a partition as it is, a loop image only while
# it is still fully allocated. nodiscard: mkfs would otherwise hand the reserved blocks back to the host.
bounded_dir() {
  local dir=$1 size=$2 image="$1.img" source
  if mountpoint -q "$dir"; then
    source=$(findmnt -no SOURCE "$dir")
    case "$source" in
      /dev/loop*) source=$(losetup -nO BACK-FILE "$source") ;;
      *) return ;;
    esac
    fully_allocated "$source" && return
    echo "error: $dir sits on $source, which is sparse: its jobs could fill the host's disk" >&2
    exit 1
  fi
  if [ -e "$dir" ] && [ -n "$(ls -A "$dir" 2> /dev/null)" ]; then
    echo "error: $dir holds files but is no mount of its own; move them, then run install again" >&2
    exit 1
  fi
  mkdir -p "$dir"
  if [ ! -f "$image" ]; then
    fallocate -l "$size" "$image"
    chmod 600 "$image"
    mkfs.ext4 -q -F -E nodiscard "$image"
  fi
  if ! fully_allocated "$image"; then
    echo "error: $image is sparse: does $(dirname "$image")'s file system keep fallocate's blocks?" >&2
    exit 1
  fi
  grep -q "^$image " /etc/fstab || echo "$image $dir ext4 loop,nodev,nosuid 0 2" >> /etc/fstab
  mount "$dir"
}

# Docker's own storage (/var/lib/docker: the jobs' containers) has no size limit of its own. Every 30 seconds this stops
# every CI job's containers when its disk has less than MIN_GB free, so a job that fills it fails instead of the
# host. GitLab Runner labels every container it starts com.gitlab.gitlab-runner.managed=true.
DISK_GUARD=/usr/local/sbin/horizon-ci-disk-guard
disk_guard() {
  local min_gb=$1
  cat > "$DISK_GUARD" <<'SH'
#!/bin/sh
min_gb=$1
while sleep 30; do
  free=$(df --output=avail -BG /var/lib/docker | tail -n 1 | tr -dc 0-9)
  [ "${free:-0}" -ge "$min_gb" ] && continue
  ids=$(docker ps -q --filter label=com.gitlab.gitlab-runner.managed=true)
  [ -n "$ids" ] || continue
  docker kill $ids > /dev/null 2>&1
  echo "Docker's disk has ${free} GB free, under ${min_gb}: stopped the CI jobs' containers"
done
SH
  chmod 755 "$DISK_GUARD"
  cat > /etc/systemd/system/horizon-ci-disk-guard.service <<UNIT
[Unit]
Description=Stop Horizon CI jobs when Docker's disk is nearly full
After=docker.service

[Service]
ExecStart=$DISK_GUARD $min_gb
Restart=always

[Install]
WantedBy=multi-user.target
UNIT
  systemctl daemon-reload
  systemctl enable horizon-ci-disk-guard.service > /dev/null
  systemctl restart horizon-ci-disk-guard.service
}

# Weekly: stopped containers, dangling images and the build cache. Never `prune -a`: it would delete the images built
# here (horizon-ci/*), which no container uses between jobs, and the runners never pull them (pull policy never).
prune_weekly() {
  printf '%s\n' '0 5 * * 0 root docker container prune -f --filter until=24h > /dev/null 2>&1; docker image prune -f > /dev/null 2>&1; docker builder prune -f --filter until=168h > /dev/null 2>&1' \
    > /etc/cron.d/horizon-ci-prune
}
