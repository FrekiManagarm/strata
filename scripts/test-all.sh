#!/usr/bin/env bash
# Run every test, including the ones that need a real Postgres.
#
#   scripts/test-all.sh            # throwaway Postgres, then cargo test --workspace
#   scripts/test-all.sh -p strata-db --test live_security   # extra args go to cargo test
#
# Uses $STRATA_TEST_DATABASE_URL when set. Otherwise starts a temporary
# server with the local Postgres binaries (initdb/pg_ctl, e.g. Homebrew), or
# with Docker, and removes it afterwards. When sshd is installed, a
# throwaway one is started too, for the SSH tunnel test. The tests create and drop their
# own schemas (strata_*): never point them at a database you care about.
set -euo pipefail
cd "$(dirname "$0")/.."

cleanup() { :; }
stop_sshd() { :; }
trap 'cleanup; stop_sshd' EXIT

if [[ -z "${STRATA_TEST_DATABASE_URL:-}" ]]; then
  port=$(( 54000 + RANDOM % 900 ))
  bindir=""
  if command -v pg_config >/dev/null && [[ -x "$(pg_config --bindir)/initdb" ]]; then
    bindir=$(pg_config --bindir)
  else
    for d in /opt/homebrew/opt/postgresql@{17,16,15}/bin /usr/local/opt/postgresql@{17,16,15}/bin /usr/lib/postgresql/*/bin; do
      [[ -x "$d/initdb" ]] && { bindir=$d; break; }
    done
  fi
  if [[ -n "$bindir" ]]; then
    data=$(mktemp -d)
    "$bindir/initdb" -D "$data" -U strata -A trust >/dev/null
    # TCP only: the socket path of a temp dir can exceed the 103-byte limit.
    "$bindir/pg_ctl" -D "$data" -o "-p $port -k '' -c listen_addresses=localhost -c fsync=off" -l "$data/log" -w start >/dev/null
    cleanup() { "$bindir/pg_ctl" -D "$data" -m fast stop >/dev/null 2>&1 || true; rm -rf "$data"; }
    "$bindir/createdb" -h localhost -p "$port" -U strata scratch
    echo "Throwaway Postgres $("$bindir/postgres" --version | awk '{print $3}') on port $port"
  elif docker info >/dev/null 2>&1; then
    name="strata-test-$port"
    docker run -d --rm --name "$name" -e POSTGRES_USER=strata -e POSTGRES_PASSWORD=pw -e POSTGRES_DB=scratch \
      -p "$port:5432" postgres:16 >/dev/null
    cleanup() { docker stop "$name" >/dev/null 2>&1 || true; }
    until docker exec "$name" pg_isready -U strata >/dev/null 2>&1; do sleep 0.5; done
    sleep 1
    echo "Throwaway Postgres (Docker) on port $port"
  else
    echo "No Postgres binaries or Docker found: running without the live tests." >&2
    exec cargo test --workspace "$@"
  fi
  export STRATA_TEST_DATABASE_URL="postgres://strata:pw@localhost:$port/scratch"
fi

if [[ -z "${STRATA_TEST_SSH:-}" ]] && { command -v sshd >/dev/null || [[ -x /usr/sbin/sshd ]]; }; then
  sshd_dir=$(mktemp -d)
  if vars=$(scripts/sshd-for-tests.sh "$sshd_dir"); then
    while IFS= read -r line; do export "$line"; done <<< "$vars"
    stop_sshd() { kill "$(cat "$sshd_dir/sshd.pid")" 2>/dev/null || true; rm -rf "$sshd_dir"; }
    echo "Throwaway sshd: $STRATA_TEST_SSH"
  else
    echo "Couldn't start sshd: running without the SSH tunnel test." >&2
  fi
fi

cargo test --workspace "$@"
