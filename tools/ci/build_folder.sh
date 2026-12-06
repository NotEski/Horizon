#!/usr/bin/env bash
# Usage: eval "$(bash tools/ci/build_folder.sh DIR)"
# A checks job's Cargo build folder: DIR, on the CI VPS runner's mounted /cache volume, keeps what the last job of the
# same name on the same runner slot built (.gitlab/ci/templates.yml, .checks). Prints the export that makes Cargo
# build there. A fresh checkout dates every file now, so source_mtimes.py gives each file whose Git object the folder's
# last job saw that job's date back: Cargo then rebuilds only what changed. A folder over MAX_TARGET_GB is emptied first
# (old toolchains' and dependencies' builds pile up). Messages go to standard error; standard output is the export.
set -euo pipefail
dir=${1:?usage: tools/ci/build_folder.sh DIR}
max=${MAX_TARGET_GB:-40}
mkdir -p "$dir"
used=$(( $(du -sk "$dir" | cut -f1) / 1024 / 1024 ))
echo "Build folder $dir: ${used} GB used" >&2
if [ "$used" -gt "$max" ]; then
  echo "Over $max GB: emptied, this job builds from scratch" >&2
  find "$dir" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
fi
python3 tools/ci/source_mtimes.py "$dir/source-mtimes-v1.json" >&2
printf 'export CARGO_TARGET_DIR=%q\n' "$dir"
