#!/usr/bin/env bash
# Start an unlocked gnome-keyring Secret Service on the user session bus for
# the Linux credential tests. DBUS_SESSION_BUS_ADDRESS and XDG_RUNTIME_DIR
# must name that bus and its runtime folder.
#
# The bus starts the daemon through a transient activation file in
# $XDG_RUNTIME_DIR/dbus-1/services, which takes precedence over the packaged
# one. Its Exec runs secret-service-daemon.sh, which unlocks the login
# collection and records each start and exit in $RUNNER_TEMP/secret-service.
# The packaged file would start a daemon whose login collection is locked, so
# after a daemon of this job ends, the next Secret Service call starts an
# unlocked one instead. Calls in flight when a daemon ends still fail.
# After a failure, secret-service-diagnostics.sh prints the record.
#
# The file that was there before is kept in $RUNNER_TEMP/secret-service.
# stop-secret-service.sh puts it back and stops the job's daemons. This script
# runs it when its setup fails, and the workflow runs it last in every Linux
# job.
set -euo pipefail

state_dir="${RUNNER_TEMP:?}/secret-service"
log="$state_dir/daemon.log"
services_dir="${XDG_RUNTIME_DIR:?}/dbus-1/services"
activation_file="$services_dir/org.freedesktop.secrets.service"
script_dir="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$state_dir" "$services_dir"

bash "$script_dir/apt-install-ubuntu.sh" gnome-keyring

now() { date -u +%Y-%m-%dT%H:%M:%S.%NZ; }
on_exit() {
  if [[ $? -ne 0 ]]; then
    echo "--- $log" >&2
    cat "$log" >&2 || true
    # A failed setup leaves the activation file as it was and no daemon of
    # this job owning the name.
    bash "$script_dir/stop-secret-service.sh" >&2 || true
  fi
}
trap on_exit EXIT

daemon_script="$script_dir/secret-service-daemon.sh"
# The bus splits an Exec line at spaces and gives quotes, backslashes, and
# percent signs a meaning, so neither path may contain one.
for path in "$daemon_script" "$state_dir"; do
  case "$path" in
    *[[:space:]\"\'\\%]*)
      echo "::error::$path cannot be written into a D-Bus Exec line." >&2
      exit 1
      ;;
  esac
done
# Keep the file that was there, for stop-secret-service.sh to put back, and a
# copy of the one written here, so that script replaces only this one.
rm -f "$state_dir/activation.orig" "$state_dir/activation.ours"
if [[ -e "$activation_file" ]]; then
  cp "$activation_file" "$state_dir/activation.orig"
fi
cat >"$state_dir/activation.ours" <<EOF
[D-BUS Service]
Name=org.freedesktop.secrets
Exec=/bin/bash $daemon_script $state_dir
EOF
cp "$state_dir/activation.ours" "$activation_file"
echo "$(now) wrote $activation_file" >"$log"

bus_driver() {
  busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus "$@"
}
bus_driver ReloadConfig

# The PID that owns org.freedesktop.secrets, or nothing if no process does.
secrets_owner() {
  bus_driver GetConnectionUnixProcessID s org.freedesktop.secrets 2>/dev/null | awk '{print $2}' || true
}
not_our_daemon() {
  local owner="no process"
  if [[ -n "$1" ]]; then owner="PID $1"; fi
  echo "::error::org.freedesktop.secrets is owned by $owner, not by a daemon that $daemon_script started ($2)." >&2
  if [[ -n "$1" ]]; then ps -ww -o pid,ppid,args -p "$1" >&2 || true; fi
  exit 1
}

# A daemon that already owns the name was not started through the file above.
if [[ "$(bus_driver NameHasOwner s org.freedesktop.secrets)" != "b false" ]]; then
  not_our_daemon "$(secrets_owner)" "before the first start"
fi

secret_service() {
  busctl --user "$1" org.freedesktop.secrets "${@:2}"
}
# Start a daemon through the bus, as a test's first call would, and require
# that the activation file above started it and that its default collection
# is unlocked. Sets daemon_pid.
start_daemon() {
  bus_driver StartServiceByName su org.freedesktop.secrets 0 >/dev/null
  daemon_pid=$(secrets_owner)
  local parent="" parent_args=""
  if [[ -n "$daemon_pid" ]]; then parent=$(ps -o ppid= -p "$daemon_pid" | tr -d ' ' || true); fi
  if [[ -n "$parent" ]]; then parent_args=$(ps -ww -o args= -p "$parent" || true); fi
  if [[ "$parent_args" != *"$daemon_script"* ]]; then
    not_our_daemon "$daemon_pid" "a child of $daemon_script"
  fi
  for _ in $(seq 1 50); do
    case "$(secret_service call /org/freedesktop/secrets org.freedesktop.Secret.Service \
      ReadAlias s default 2>/dev/null || true)" in */collection/*) break ;; esac
    sleep 0.2
  done
  local alias_path collection locked
  alias_path=$(secret_service call /org/freedesktop/secrets org.freedesktop.Secret.Service \
    ReadAlias s default)
  collection=${alias_path#o \"}
  collection=${collection%\"}
  case "$collection" in
    /org/freedesktop/secrets/collection/*) ;;
    *)
      echo "::error::The Secret Service has no default collection: $alias_path" >&2
      exit 1
      ;;
  esac
  locked=$(secret_service get-property "$collection" org.freedesktop.Secret.Collection Locked)
  if [[ "$locked" != "b false" ]]; then
    echo "::error::The default collection $collection is locked: $locked" >&2
    exit 1
  fi
  # The daemon could have left the bus during the calls above, and a call
  # then would have started another, so the owner is checked again.
  local owner_now
  owner_now=$(secrets_owner)
  if [[ "$owner_now" != "$daemon_pid" ]]; then
    not_our_daemon "$owner_now" "PID $daemon_pid"
  fi
  echo "gnome-keyring-daemon PID $daemon_pid owns org.freedesktop.secrets; default collection $collection is unlocked"
}

start_daemon
# End the first daemon as a crash would, without saving or removing its
# control socket, and require that the bus starts an unlocked replacement.
first_pid=$daemon_pid
echo "$(now) replacement check: killing PID $first_pid" >>"$log"
kill -KILL "$first_pid"
for _ in $(seq 1 50); do
  [[ "$(bus_driver NameHasOwner s org.freedesktop.secrets)" = "b false" ]] && break
  sleep 0.1
done
if [[ "$(bus_driver NameHasOwner s org.freedesktop.secrets)" != "b false" ]]; then
  not_our_daemon "$(secrets_owner)" "no owner 5 seconds after PID $first_pid was killed"
fi
start_daemon
if [[ "$daemon_pid" = "$first_pid" ]]; then
  not_our_daemon "$daemon_pid" "a replacement for the killed PID $first_pid"
fi
echo "$daemon_pid" >"$state_dir/daemon.pid"
echo "$(now) ready: PID $daemon_pid owns org.freedesktop.secrets" >>"$log"
echo "Output in $log"
