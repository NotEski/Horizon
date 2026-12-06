#!/usr/bin/env bash
# Usage: eval "$(bash tools/ci/gitlab/screen.sh)"
# A virtual screen with Mesa's software Vulkan (lavapipe) for the game image's jobs (.gitlab/ci/templates.yml, .game):
# Xvfb on :90, in the job's container, gone with it. Prints DISPLAY and VK_DRIVER_FILES; messages go to standard error.
set -euo pipefail
Xvfb :90 -screen 0 1280x720x24 -nolisten tcp > /dev/null 2>&1 &
for _ in $(seq 100); do xdpyinfo -display :90 > /dev/null 2>&1 && break; sleep 0.1; done
xdpyinfo -display :90 > /dev/null 2>&1 || { echo "error: Xvfb did not answer within 10 s" >&2; exit 1; }
icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2> /dev/null | head -1)
[ -n "$icd" ] || { echo "error: no lavapipe driver file" >&2; exit 1; }
echo "unset WAYLAND_DISPLAY; export DISPLAY=:90 VK_DRIVER_FILES=$icd"
