#!/usr/bin/env bash
# One capped reprise scan, recorded whole. Usage:
#   capped-scan.sh <binary> <corpus> <cap e.g. 768M> <out-prefix> [ENV=VAL ...]
# Writes <out-prefix>.json (report), .err (stderr), .meta (exit code + key stats).
# Runs inside its own cgroup (CLAUDE.md: cap every measurement scan); a run that
# blows its cap is a recorded failure (exit 137), never a retry with a bigger cap.
set -u
bin=$1 corpus=$2 cap=$3 out=$4; shift 4
export XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
start=$(date +%s.%N)
env "$@" systemd-run --user --scope -p MemoryMax="$cap" -p MemorySwapMax=0 -q \
  "$bin" scan --format json "$corpus" >"$out.json" 2>"$out.err"
rc=$?
end=$(date +%s.%N)
{
  echo "cap=$cap rc=$rc wall_s=$(echo "$end - $start" | bc) env=$*"
  if [ $rc -eq 0 ]; then
    jq -c '.stats | {memory_budget_bytes, memory_gate_rss_bytes, memory_extract_peak_bytes,
      memory_peak_bytes, memory_gate_tripped, memory_spilled_trees, memory_pack_bytes,
      phase_ms, total_tokens: .total_tokens, landmark_index_size: .retrieval.landmark_index_size,
      candidates_total: .retrieval.candidates_total}' "$out.json"
    jq -c '[.groups | length, (.stats.retrieval.verified_pairs)]' "$out.json" 2>/dev/null
  fi
} >"$out.meta"
cat "$out.meta"
