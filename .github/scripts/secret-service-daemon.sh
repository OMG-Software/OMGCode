#!/usr/bin/env bash
# Run an unlocked gnome-keyring Secret Service for the Linux credential tests.
# The session bus runs this script through the activation file that
# start-secret-service.sh writes, whenever a client calls
# org.freedesktop.secrets and no process owns that name: first when that
# script starts the job's daemon, and again after a daemon has ended. Each
# start and exit is appended to "$1/daemon.log", which
# secret-service-diagnostics.sh prints, and each daemon's PID and start time
# to "$1/daemon.pids", which stop-secret-service.sh reads so that it signals
# only that process.
set -uo pipefail

state_dir=${1:?usage: secret-service-daemon.sh STATE_DIR}
exec >>"$state_dir/daemon.log" 2>&1 </dev/null

now() { date -u +%Y-%m-%dT%H:%M:%S.%NZ; }

# One empty line is an empty password. It creates and unlocks the login
# collection, which becomes the default alias, or unlocks the one an earlier
# daemon of this job left on disk; empty input (no newline) creates no
# collection.
gnome-keyring-daemon --foreground --unlock --components=secrets < <(printf '\n') &
daemon_pid=$!
# Field 22 of /proc/PID/stat, counted after the parenthesised command name: the
# start time, which exec does not change.
stat=$(cat "/proc/$daemon_pid/stat")
stat=${stat##*) }
read -r -a fields <<<"$stat"
echo "$daemon_pid ${fields[19]:-}" >>"$state_dir/daemon.pids"
echo "$(now) started gnome-keyring-daemon PID $daemon_pid"
status=0
wait "$daemon_pid" || status=$?
# Bash reports death by signal N as status 128 + N, which an ordinary exit
# code can also be, so the log names the signal only as a possibility. The
# core dump is what shows that a signal ended the daemon.
reason="status $status"
if [[ "$status" -gt 128 ]] && signal=$(kill -l "$((status - 128))" 2>/dev/null); then
  reason="$reason (SIG$signal if a signal ended it)"
fi
echo "$(now) gnome-keyring-daemon PID $daemon_pid exited with $reason"
