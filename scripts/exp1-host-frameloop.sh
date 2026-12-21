#!/usr/bin/env bash
# Host baseline for the guest's frameloop runs (same specs as exp1-guest-probe.sh).
set -euo pipefail
cd "$(dirname "$0")/../build/exp1"
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/nvidia_icd.json
for spec in "draw 1 600" "readback 1 600" "draw 1000 300" "draw 4000 120"; do
  set -- $spec; MODE=$1 INSTANCES=$2 FRAMES=$3 ./frameloop 2>&1 | grep -E "frameloop|FAIL" | sed 's/^GUEST:/HOST:/'
done
