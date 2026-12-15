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
# process wrote since is left as it is. Once the file is dealt with, the copy
# of the one written is removed, so a second run leaves the file alone.
if [[ -f "$ours" && -f "$activation_file" ]]; then
  if ! cmp -s "$ours" "$activation_file"; then
    echo "::warning::$activation_file changed after start-secret-service.sh wrote it, so it is left as it is."
    rm -f "$ours"
  else
    restored=false
    if [[ -f "$original" ]]; then
      cp "$original" "$activation_file" && restored=true && echo "Restored $activation_file."
    else
      rm -f "$activation_file" && restored=true && echo "Removed $activation_file."
    fi
    if [[ "$restored" != true ]]; then
      echo "::warning::$activation_file could not be put back."
    else
      rm -f "$ours"
      if ! busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
        ReloadConfig >/dev/null; then
        echo "::warning::The session bus did not reload its configuration, so it may still start this job's daemon."
      fi
    fi
  fi
fi

# A PID whose command line no longer names gnome-keyring-daemon has exited,
# or is a zombie, or now belongs to another program, and is never signalled.
# The process can exit between the test and the read, so the read is quiet.
running() {
  tr '\0' ' ' 2>/dev/null <"/proc/$1/cmdline" | grep -q 'gnome-keyring-daemon'
}
pids=()
collect() {
  pids=()
  local pid
  [[ -f "$state_dir/daemon.pids" ]] || return 0
  while read -r pid; do
    if [[ "$pid" =~ ^[0-9]+$ ]] && running "$pid"; then pids+=("$pid"); fi
  done <"$state_dir/daemon.pids"
}
none_running() {
  local pid
  for pid in "${pids[@]}"; do
    if running "$pid"; then return 1; fi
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
    kill -KILL "${pids[@]}" 2>/dev/null || true
    if ! within 20 none_running; then
      collect
      echo "::warning::gnome-keyring-daemon PID ${pids[*]} still runs after SIGKILL."
      break
    fi
  fi
done
exit 0
