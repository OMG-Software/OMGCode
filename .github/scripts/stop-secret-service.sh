#!/usr/bin/env bash
# Undo start-secret-service.sh. First put the session bus's activation file
# for org.freedesktop.secrets back as it was before that script ran, and
# reload the bus, so the bus starts none of this job's daemons again. Then
# stop every gnome-keyring-daemon that the job's activation file started:
# SIGTERM, then SIGKILL after 5 seconds, then 2 more seconds to exit.
#
# The start script runs this when its setup fails, and the Rust workflow runs
# it last in every Linux job. It never calls org.freedesktop.secrets, which
# could start another daemon, every wait is bounded, and running it twice is
# harmless. What it cannot undo is reported as a warning.
set -uo pipefail

state_dir="${RUNNER_TEMP:?}/secret-service"
activation_file="${XDG_RUNTIME_DIR:?}/dbus-1/services/org.freedesktop.secrets.service"
ours="$state_dir/activation.ours"
original="$state_dir/activation.orig"

# Only the file the start script wrote is replaced. A file that another
# process wrote or removed since is left as it is. Either way the bus reloads,
# so it forgets the entry it read from this job's file. Once the file is dealt
# with, the copy of the one written is removed, so a second run does nothing.
if [[ -f "$ours" ]]; then
  handled=true
  if [[ ! -f "$activation_file" ]]; then
    echo "::warning::$activation_file was removed after start-secret-service.sh wrote it."
  elif ! cmp -s "$ours" "$activation_file"; then
    echo "::warning::$activation_file changed after start-secret-service.sh wrote it, so it is left as it is."
  elif [[ -f "$original" ]]; then
    if cp "$original" "$activation_file"; then
      echo "Restored $activation_file."
    else
      handled=false
    fi
  elif rm -f "$activation_file"; then
    echo "Removed $activation_file."
  else
    handled=false
  fi
  if [[ "$handled" != true ]]; then
    echo "::warning::$activation_file could not be put back."
  fi
  if ! busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
    ReloadConfig >/dev/null; then
    echo "::warning::The session bus did not reload its configuration, so it may still start this job's daemon."
  fi
  if [[ "$handled" = true ]]; then rm -f "$ours"; fi
fi

# The start time of a process in clock ticks since boot (field 22 of
# /proc/PID/stat, counted after the parenthesised command name), or nothing.
start_time() {
  local stat fields
  stat=$(cat 2>/dev/null "/proc/$1/stat") || return 0
  stat=${stat##*) }
  read -r -a fields <<<"$stat"
  echo "${fields[19]:-}"
}
# Only the process recorded by secret-service-daemon.sh is signalled: the PID
# must still run gnome-keyring-daemon and have the recorded start time, so a
# PID that another process took since is left alone. The process can exit
# between the reads, so they are quiet.
running() {
  [[ -n "$2" && "$(start_time "$1")" = "$2" ]] \
    && tr '\0' ' ' 2>/dev/null <"/proc/$1/cmdline" | grep -q 'gnome-keyring-daemon'
}
pids=()
starts=()
collect() {
  pids=()
  starts=()
  local pid start
  [[ -f "$state_dir/daemon.pids" ]] || return 0
  while read -r pid start; do
    if [[ "$pid" =~ ^[0-9]+$ ]] && running "$pid" "${start:-}"; then
      pids+=("$pid")
      starts+=("$start")
    fi
  done <"$state_dir/daemon.pids"
}
none_running() {
  local i
  for i in "${!pids[@]}"; do
    if running "${pids[$i]}" "${starts[$i]}"; then return 1; fi
  done
}
# Retry "$@" every 0.1 seconds until it succeeds, for at most $1 tenths.
within() {
  local tenths=$1
  shift
  for _ in $(seq 1 "$tenths"); do
    "$@" && return 0
    sleep 0.1
  done
  "$@"
}
# The bus may have started a daemon just before the reload above, so the
# list is read again after the first pass.
for pass in 1 2; do
  collect
  if [[ ${#pids[@]} -eq 0 ]]; then
    [[ "$pass" -eq 1 ]] && echo "No gnome-keyring-daemon of this job is running."
    break
  fi
  echo "Stopping gnome-keyring-daemon PID ${pids[*]}."
  kill -TERM "${pids[@]}" 2>/dev/null || true
  if ! within 50 none_running; then
    # Only the daemons still running, checked again, get SIGKILL.
    collect
    if [[ ${#pids[@]} -gt 0 ]]; then kill -KILL "${pids[@]}" 2>/dev/null || true; fi
    if ! within 20 none_running; then
      collect
      echo "::warning::gnome-keyring-daemon PID ${pids[*]} still runs after SIGKILL."
      break
    fi
  fi
done
exit 0
