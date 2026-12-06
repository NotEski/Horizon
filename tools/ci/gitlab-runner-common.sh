# Sourced by tools/ci/gitlab-runner-{vps,playhorizon,macmini}.sh: what every machine's setup shares.
#
# A runner's tags and protection are set in GitLab when the runner is created, not when the machine registers it: so
# each setup script lists its runners once (RUNNERS: name, tags, access level) and prints, with `create`, the glab
# commands that create them on gitlab.com/horizon-rust/horizon and write each authentication token into its own file
# (mode 600). `install TOKEN_DIR` then reads <TOKEN_DIR>/<name>.token for each runner: a token is never typed on a
# command line, printed or kept in the repository.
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
      "--jq .token > $name.token"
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
  gitlab-runner register --non-interactive --config "$config" --url "$GITLAB_URL" --token "$token" --name "$name" \
    "$@" > /dev/null
  echo "registered $name"
}

# A fresh config.toml with the machine's job limit; register adds each runner to it. Re-running install rewrites it,
# so a changed limit or volume takes effect, and the same tokens register again.
fresh_config() {
  local config=$1 concurrent=$2
  mkdir -p "$(dirname "$config")"
  [ -f "$config" ] && cp "$config" "$config.previous"
  printf 'concurrent = %s\ncheck_interval = 3\nshutdown_timeout = 0\n\n[session_server]\n  session_timeout = 1800\n' \
    "$concurrent" > "$config"
  chmod 600 "$config"
}
