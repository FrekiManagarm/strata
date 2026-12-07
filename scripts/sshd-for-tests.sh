#!/usr/bin/env bash
# Start a throwaway sshd for the SSH tunnel test (crates/strata-db/tests/live_ssh.rs).
#
#   scripts/sshd-for-tests.sh DIR
#
# Runs as the current user on 127.0.0.1, with its own host key and a client
# key in DIR, and accepts only that key. Prints the variables the test reads,
# one KEY=VALUE per line; stop the server with `kill "$(cat DIR/sshd.pid)"`.
set -euo pipefail

dir=$1
sshd=$(command -v sshd || echo /usr/sbin/sshd)
[[ -x "$sshd" ]] || { echo "no sshd found" >&2; exit 1; }
mkdir -p "$dir"
dir=$(cd "$dir" && pwd)
rm -f "$dir/host_key" "$dir/host_key.pub" "$dir/client_key" "$dir/client_key.pub"
ssh-keygen -q -t ed25519 -N '' -f "$dir/host_key"
ssh-keygen -q -t ed25519 -N '' -f "$dir/client_key"
cp "$dir/client_key.pub" "$dir/authorized_keys"
port=$(( 52000 + RANDOM % 900 ))
cat > "$dir/sshd_config" <<EOF
Port $port
ListenAddress 127.0.0.1
HostKey $dir/host_key
PidFile $dir/sshd.pid
AuthorizedKeysFile $dir/authorized_keys
StrictModes no
UsePAM no
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowTcpForwarding yes
EOF
"$sshd" -f "$dir/sshd_config" -E "$dir/sshd.log"
for _ in $(seq 20); do [[ -s "$dir/sshd.pid" ]] && break; sleep 0.1; done
[[ -s "$dir/sshd.pid" ]] || { cat "$dir/sshd.log" >&2; exit 1; }

echo "STRATA_TEST_SSH=$(id -un)@127.0.0.1:$port"
echo "STRATA_TEST_SSH_KEY=$dir/client_key"
echo "STRATA_TEST_SSH_HOST_KEY=$dir/host_key.pub"
