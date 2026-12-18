#!/usr/bin/env bash
# Waits for a GitHub Actions run to succeed. When jobs failed only because
# GitHub had no runner for them (or lost it), reruns those jobs and waits again.
#
#   watch-run.sh <run-id> [max-reruns]
#
# Exit 0: the run succeeded. 1: a job really failed, or someone cancelled it.
# 2: still no runner after max-reruns (default 8). 3: GitHub can't be reached.
set -uo pipefail

RUN="${1:?usage: watch-run.sh <run-id> [max-reruns]}"
MAX="${2:-8}"
POLL="${WATCH_RUN_POLL:-30}"
NO_RUNNER='not acquired by Runner|lost communication with the server|runner has received a shutdown signal'

# Prints "status conclusion attempt". Rides out short network failures.
run_state() {
  local tries=0
  until gh api "repos/{owner}/{repo}/actions/runs/$RUN" \
    --jq '"\(.status) \(.conclusion) \(.run_attempt)"'; do
    tries=$((tries + 1))
    [ "$tries" -ge 10 ] && return 1
    sleep "$POLL"
  done
}

# True when every job that did not succeed lacked a runner. Prints each one.
only_runner_trouble() {
  local jobs id conclusion name notes found=0 real=0
  jobs="$(gh api "repos/{owner}/{repo}/actions/runs/$RUN/attempts/$1/jobs?per_page=100" \
    --jq '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped") | "\(.id)\t\(.conclusion)\t\(.name)"')" || return 1
  while IFS=$'\t' read -r id conclusion name; do
    [ -n "$id" ] || continue
    found=1
    notes="$(gh api "repos/{owner}/{repo}/check-runs/$id/annotations" --jq '.[].message')" || notes=""
    if grep -Eqi "$NO_RUNNER" <<<"$notes"; then
      echo "no runner: $name"
    else
      echo "$conclusion: $name (job $id)"
      real=1
    fi
  done <<<"$jobs"
  [ "$found" = 1 ] && [ "$real" = 0 ]
}

reruns=0
while :; do
  state="$(run_state)" || { echo "GitHub can't be reached"; exit 3; }
  read -r status conclusion attempt <<<"$state"
  if [ "$status" != completed ]; then
    sleep "$POLL"
    continue
  fi
  if [ "$conclusion" = success ]; then
    echo "run $RUN succeeded (attempt $attempt)"
    exit 0
  fi
  only_runner_trouble "$attempt" || { echo "run $RUN: $conclusion, not a runner problem"; exit 1; }
  [ "$reruns" -lt "$MAX" ] || { echo "run $RUN: still no runner after $MAX reruns"; exit 2; }
  reruns=$((reruns + 1))
  echo "rerun $reruns of $MAX"
  gh run rerun "$RUN" --failed || { echo "the rerun was refused"; exit 1; }
  # GitHub keeps showing the old attempt for a moment.
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    sleep "$POLL"
    state="$(run_state)" || exit 3
    [ "${state##* }" != "$attempt" ] && break
  done
done
