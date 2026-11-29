#!/usr/bin/env bash
# Tabulate capped-scan.sh .meta files, one row per run:
#   name rc wall_s gate_reads(boundary:rss_MB:tripped,...) peak_MB tripped inline_ms near_ms
for m in "$@"; do n=$(basename "$m" .meta); h=$(head -1 "$m")
  rc=$(echo "$h" | sed -E 's/.*rc=([0-9]+).*/\1/'); w=$(echo "$h" | sed -E 's/.*wall_s=([0-9.]+).*/\1/')
  if [ "$rc" = 0 ]; then sed -n 2p "$m" | jq -r --arg n "$n" --arg rc "$rc" --arg w "$w" \
    '[$n,$rc,$w,([.memory_gate_reads[]|"\(.boundary):\(.rss_bytes/1048576|floor):\(.tripped)"]|join(",")),(.memory_peak_bytes/1048576|floor),.memory_gate_tripped,.phase_ms.inline,.phase_ms.near]|@tsv'
  else printf '%s\t%s\t%s\tKILLED\n' "$n" "$rc" "$w"; fi
done
