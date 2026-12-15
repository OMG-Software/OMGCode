#!/usr/bin/env bash
# Print what is known about the Secret Service that start-secret-service.sh
# started, so a gnome-keyring-daemon that crashed or left the session bus
# leaves evidence. It only reads state and logs, never calls
# org.freedesktop.secrets (which could start another daemon), and runs every
# section even when one fails.
#
# $1 is the job's status. After a successful job it prints only a line, unless
# a daemon ended after start-secret-service.sh reported it ready, which this
# reports as a warning with the full evidence. The warning counts the exits
# and the daemons the bus started after that line; it does not claim that a
# replacement followed each exit or that it was unlocked.
set -uo pipefail

state_dir="${RUNNER_TEMP:?}/secret-service"
job_status=${1:-failure}

# Exits and starts after the "ready:" line. The start script's replacement
# check kills one daemon before that line, but that daemon's wrapper can log
# its exit after it, so exits of a PID the check killed are not counted.
ended=0
started=0
if [[ -f "$state_dir/daemon.log" ]]; then
  read -r ended started < <(awk '
    / replacement check: killing PID / { killed[$NF] = 1; next }
    / ready: / { ready = 1; next }
    ready && / gnome-keyring-daemon PID [0-9]+ exited with / { if (!($4 in killed)) n++ }
    ready && / started gnome-keyring-daemon PID / { s++ }
    END { print n + 0, s + 0 }' "$state_dir/daemon.log")
fi
if [[ "$job_status" = "success" ]]; then
  if [[ "$ended" -eq 0 ]]; then
    echo "No gnome-keyring-daemon ended during the tests."
    exit 0
  fi
  echo "::warning::gnome-keyring-daemon ended $ended time(s) during the tests, and the session bus started $started daemon(s) after setup."
fi

echo "::group::Daemons started by this job"
if [[ -f "$state_dir/daemon.log" ]]; then
  cat "$state_dir/daemon.log"
else
  echo "No $state_dir/daemon.log: the Secret Service step did not start a daemon."
fi
if [[ -f "$state_dir/daemon.pid" ]]; then
  pid=$(cat "$state_dir/daemon.pid")
  if ps -p "$pid" >/dev/null; then
    echo "PID $pid, ready when the tests started, is still running:"
    ps -ww -o pid,ppid,lstart,etime,rss,stat,args -p "$pid"
  else
    echo "PID $pid, ready when the tests started, is no longer running."
  fi
fi
activation_file="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/dbus-1/services/org.freedesktop.secrets.service"
echo "--- $activation_file"
cat "$activation_file" || true
echo "::endgroup::"

echo "::group::gnome-keyring processes and the org.freedesktop.secrets owner now"
ps -ww -eo pid,ppid,lstart,etime,rss,stat,args | awk 'NR == 1 || (/gnome-keyring/ && !/awk/)'
busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
  GetConnectionUnixProcessID s org.freedesktop.secrets
echo "::endgroup::"

# One query over the system and user journals: journalctl --user would omit
# systemd-oomd, a system unit. USER_UNIT= entries are the user manager's own
# lines, such as the session bus stopping or restarting.
echo "::group::Journal: gnome-keyring, the session bus, and systemd-oomd"
sudo journalctl --no-pager -o short-precise -b \
  SYSLOG_IDENTIFIER=gnome-keyring-daemon \
  + _SYSTEMD_USER_UNIT=gnome-keyring-daemon.service \
  + USER_UNIT=gnome-keyring-daemon.service \
  + USER_UNIT=gnome-keyring-daemon.socket \
  + _SYSTEMD_USER_UNIT=dbus.service \
  + USER_UNIT=dbus.service \
  + _SYSTEMD_USER_UNIT=dbus-broker.service \
  + USER_UNIT=dbus-broker.service \
  + _SYSTEMD_UNIT=systemd-oomd.service
echo "::endgroup::"

echo "::group::Core dumps of gnome-keyring-daemon"
if command -v coredumpctl >/dev/null; then
  sudo coredumpctl --no-pager info /usr/bin/gnome-keyring-daemon
else
  echo "coredumpctl is not installed; kernel.core_pattern is $(cat /proc/sys/kernel/core_pattern)"
fi
echo "::endgroup::"

echo "::group::Kernel messages about memory pressure and crashes"
sudo dmesg -T | grep -iE 'out of memory|oom|killed process|segfault|general protection|traps:|gnome-keyring' \
  || echo "No matching kernel messages."
free -m
echo "::endgroup::"
