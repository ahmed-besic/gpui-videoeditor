#!/usr/bin/env bash
# Usage: bench/measure.sh <label> <command...>
# Runs the command and samples every descendant process every 100 ms (by parent pid, not session:
# HyperFrames starts Chrome in its own session). Prints wall time, sampled CPU time, peak summed
# RSS and peak summed PSS (PSS splits shared pages, so shared memory isn't counted twice).
set -euo pipefail
label=$1; shift
tck=$(getconf CLK_TCK)
start=$(date +%s.%N)
"$@" > "/tmp/measure-$label.log" 2>&1 &
root=$!
peak_rss=0; peak_pss=0; peak_procs=0
declare -A ticks
while kill -0 "$root" 2>/dev/null; do
  # The root and all its descendants, from one ps snapshot of (pid, ppid).
  pids=$(ps -eo pid=,ppid= | awk -v root="$root" '{ parent[$1] = $2 } END {
    for (p in parent) { q = p; while (q in parent && q != root && q > 1) q = parent[q]; if (q == root) print p } }')
  files=(); stats=()
  for pid in $pids; do files+=("/proc/$pid/smaps_rollup"); stats+=("/proc/$pid/stat"); done
  read -r rss pss < <(awk '/^Rss:/ {r += $2} /^Pss:/ {p += $2} END {print r + 0, p + 0}' "${files[@]}" 2>/dev/null || echo "0 0")
  # utime + stime per pid (fields 14, 15; comm has no spaces for these processes' purposes).
  while read -r pid t; do ticks[$pid]=$t; done < <(awk '{ sub(/.*\) /, ""); print FILENAME, $12 + $13 }' "${stats[@]}" 2>/dev/null | sed 's|/proc/||; s|/stat||')
  (( rss > peak_rss )) && peak_rss=$rss
  (( pss > peak_pss )) && peak_pss=$pss
  (( ${#files[@]} > peak_procs )) && peak_procs=${#files[@]}
  sleep 0.1
done
wait "$root" && status=0 || status=$?
end=$(date +%s.%N)
total_ticks=0; for t in "${ticks[@]}"; do total_ticks=$((total_ticks + t)); done
printf '%s: exit=%d wall=%.2fs cpu~%.1fs peak_rss_sum=%dMB peak_pss_sum=%dMB peak_procs=%d\n' \
  "$label" "$status" "$(echo "$end - $start" | bc)" "$(echo "scale=1; $total_ticks / $tck" | bc)" \
  $((peak_rss / 1024)) $((peak_pss / 1024)) "$peak_procs"
