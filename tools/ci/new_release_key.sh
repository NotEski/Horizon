#!/usr/bin/env bash
# Makes a release signing key (docs/security.md, "Signed updates"): the private key goes straight from
# horizon-release-sign into a GitLab CI/CD variable scoped to the `release` environment through a pipe (never on disk,
# never printed, never in the Agents vault); the public key is printed for crates/horizon-release-sign/release-keys.txt.
# The variable is protected (protected refs only), masked and hidden, and raw (no $ expansion). Needs a glab login
# that may write the project's CI/CD variables (a maintainer's), and the `release` environment to exist.
#
#   tools/ci/new_release_key.sh                            # the first key: RELEASE_SIGNING_KEY
#   tools/ci/new_release_key.sh RELEASE_SIGNING_KEY_NEXT   # rotating: the next key, signed with alongside
set -euo pipefail
secret=${1:-RELEASE_SIGNING_KEY}
case "$secret" in RELEASE_SIGNING_KEY|RELEASE_SIGNING_KEY_NEXT) ;; *) echo "unknown secret $secret" >&2; exit 2 ;; esac
repo=${CI_PROJECT_PATH:-horizon-rust/horizon}
cd "$(dirname "$0")/../.."
glab api "projects/${repo//\//%2F}/environments?name=release" 2>/dev/null \
  | python3 -c 'import json,sys; sys.exit(0 if any(e["name"] == "release" for e in json.load(sys.stdin)) else 1)' || {
  echo "The release environment doesn't exist yet: create it first (docs/ci-runners.md)." >&2; exit 1; }
public=$(mktemp)
trap 'rm -f "$public"' EXIT
cargo run --quiet --locked -p horizon-release-sign -- keygen --public-out "$public" \
  | glab variable set "$secret" --repo "$repo" --scope release --protected --masked --hidden --raw \
      --description "Release signing key (tools/ci/new_release_key.sh)"
echo "$secret is set in $repo for the release environment. Its public key, for crates/horizon-release-sign/release-keys.txt:"
cat "$public"
