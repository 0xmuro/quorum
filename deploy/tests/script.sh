#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# What deploy/install.sh decides without Docker: `docker` and `ss` are stand-ins
# that write down what they were asked and answer as told. It builds and starts nothing.
#
#   deploy/tests/script.sh        exit status 0 only if every check holds
set -u
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
check() {
    name=$1
    shift
    if "$@" >/dev/null 2>&1; then
        echo "ok       $name"
    else
        echo "FAILED   $name"
        sed 's/^/           /' "$work/said" | head -8
        failed=1
    fi
}

mkdir -p "$work/bin" "$work/deploy"
cp "$root/deploy/install.sh" "$work/deploy/"
cat >"$work/bin/docker" <<'STUB'
#!/bin/sh
echo "docker $*" >>"$STUB/calls"
case "$*" in
"buildx version") [ ! -f "$STUB/no-buildx" ] || exit 1 ;;
*"ps -q"*) [ -f "$STUB/running" ] && echo abc ;;
"run "*)
    # The secret must come by the environment and never on the command line.
    case "$*" in *"$QUORUM_TICKET_SECRET"*) echo "secret on the command line" >>"$STUB/leak" ;; esac
    [ -f "$STUB/no-key" ] || printf '%064d\n' 7
    ;;
*" build"*) [ ! -f "$STUB/build-fails" ] || exit 1 ;;
esac
exit 0
STUB
cat >"$work/bin/ss" <<'STUB'
#!/bin/sh
cat "$STUB/sockets" 2>/dev/null
exit 0
STUB
cat >"$work/bin/ip" <<'STUB'
#!/bin/sh
# `ip -o -4 addr show dev lo`: the loopback address, and another one if a test put it there.
echo "1: lo    inet 127.0.0.1/8 scope host lo"
cat "$STUB/on-lo" 2>/dev/null
exit 0
STUB
chmod +x "$work/bin/docker" "$work/bin/ss" "$work/bin/ip"
printf '  |-- 203.0.113.10\n     /32 host LOCAL\n' >"$work/fib"

run() {
    STUB=$work QUORUM_FIB_TRIE=$work/fib PATH="$work/bin:$PATH" \
        sh "$work/deploy/install.sh" "$@" >"$work/said" 2>&1
}
env_file=$work/deploy/.env
refuses() { # words the refusal holds, then the arguments
    words=$1
    shift
    ! run "$@" && grep -q "$words" "$work/said" && [ ! -e "$env_file" ]
}

check "refuses a name with a scheme" refuses "DNS name" https://call.example.org 203.0.113.10
check "refuses a name without a dot" refuses "no dot" localhost 203.0.113.10
check "refuses what is not an address" refuses "not an IPv4" call.example.org 203.0.113.999
check "refuses an address the host does not have" refuses "ip addr add 198.51.100.7/32" call.example.org 198.51.100.7
touch "$work/no-buildx"
check "refuses Docker without BuildKit" refuses "buildx" call.example.org 203.0.113.10
rm "$work/no-buildx"
printf 'tcp LISTEN 0 1 0.0.0.0:443 0.0.0.0:*\n' >"$work/sockets"
check "refuses a port in use" refuses "tcp/443" call.example.org 203.0.113.10
socket() { printf 'tcp LISTEN 0 1 %s 0.0.0.0:*\n' "$1" >"$work/sockets"; }
for taken in '*:80' '[::]:443' '203.0.113.10:443' '203.0.113.10%eth0:80'; do
    socket "$taken"
    check "refuses a port taken at $taken" refuses "in use" call.example.org 203.0.113.10
done
socket '0.0.0.0:3478'
check "refuses TURN's port taken anywhere" refuses "tcp/3478" call.example.org 203.0.113.10
socket '100.64.0.1:443'
printf '2: lo    inet 203.0.113.10/32 scope global lo\n' >"$work/on-lo"
check "refuses to bind an address that is only translated to the host" refuses "NAT" call.example.org 203.0.113.10
rm "$work/on-lo"
check "installs beside a listener on another address" run call.example.org 203.0.113.10
check "and has Caddy listen on the public address alone" grep -qx 'QUORUM_BIND=203.0.113.10' "$env_file"
rm "$env_file" "$work/sockets"
touch "$work/build-fails"
build_fails() { ! run call.example.org 203.0.113.10 && [ ! -e "$env_file" ] && [ ! -e "$env_file.new" ]; }
check "a build that fails leaves no secrets behind" build_fails
rm "$work/build-fails"
touch "$work/no-key"
no_key() { ! run call.example.org 203.0.113.10 && grep -q "public key" "$work/said" && [ ! -e "$env_file" ]; }
check "stops without a public key of the tickets" no_key
rm "$work/no-key"

check "installs" run call.example.org 203.0.113.10
check "and has Caddy listen everywhere when nothing is in the way" grep -qx 'QUORUM_BIND=' "$env_file"
check "makes the file of founder keys, empty and readable by another user" sh -c \
    '[ -f "$0/keys" ] && [ ! -s "$0/keys" ] && [ "$(stat -c %a "$0" "$0/keys" | tr "\n" " ")" = "755 644 " ]' "$work/deploy/founders"
check "and says that nobody can open a room yet" grep -q "founder-key.sh add" "$work/said"
check "the file of secrets is the owner's alone" sh -c '[ "$(stat -c %a "$0")" = 600 ]' "$env_file"
secrets_shape() {
    grep -qE '^SECRET_KEY_BASE=[0-9a-f]{128}$' "$env_file" &&
        grep -qE '^QUORUM_TICKET_SECRET=[0-9a-f]{64}$' "$env_file" &&
        grep -qE '^QUORUM_TURN_SECRET=[0-9a-f]{64}$' "$env_file" &&
        grep -qE '^QUORUM_RELAY_ID=[0-9a-f]{32}$' "$env_file" &&
        grep -qE '^QUORUM_RELAY_KEY=[0-9a-f]{64}$' "$env_file"
}
check "the secrets have their lengths" secrets_shape
no_secret_said() {
    for key in SECRET_KEY_BASE QUORUM_TICKET_SECRET QUORUM_TURN_SECRET; do
        secret=$(sed -n "s/^$key=//p" "$env_file")
        ! grep -q "$secret" "$work/said" "$work/calls" || return 1
    done
    [ ! -e "$work/leak" ]
}
check "no secret is printed or given on a command line" no_secret_said

grep -v '^QUORUM_ADDRESS\|^QUORUM_SITE' "$env_file" >"$work/first"
touch "$work/running"
printf 'tcp LISTEN 0 1 0.0.0.0:443 0.0.0.0:*\n' >"$work/sockets"
check "runs again over its own ports" run new.example.org 203.0.113.10
second_keeps() {
    grep -v '^QUORUM_ADDRESS\|^QUORUM_SITE' "$env_file" | cmp -s - "$work/first" &&
        grep -q '^QUORUM_SITE=new.example.org$' "$env_file"
}
check "a second run keeps the secrets and takes the new name" second_keeps
sed -i '/^QUORUM_TURN_SECRET/d' "$env_file"
lost() { ! run new.example.org 203.0.113.10 && grep -q "has no QUORUM_TURN_SECRET" "$work/said"; }
check "does not replace a lost secret" lost

# Founder keys.
cp "$root/deploy/founder-key.sh" "$work/deploy/"
founder() { (umask 077 && sh "$work/deploy/founder-key.sh" "$@") >"$work/key" 2>"$work/said"; }
keys=$work/deploy/founders/keys
rm -r "$work/deploy/founders"
check "makes a founder key, on a host that has no file of them yet" founder add anna
check "which the control plane can read, whatever the umask" sh -c \
    '[ "$(stat -c %a "$0" "$0/keys" | tr "\n" " ")" = "755 644 " ]' "$work/deploy/founders"
key=$(cat "$work/key")
kept_as_hash() {
    echo "$key" | grep -qxE '[A-Za-z0-9_-]{43}' && ! grep -qF -- "$key" "$keys" &&
        [ "$(cat "$keys")" = "anna $(printf %s "$key" | sha256sum | cut -d' ' -f1)" ]
}
check "of 43 characters, and keeps only its hash" kept_as_hash
check "another key for another name" founder add boris
differs() { [ "$(cat "$work/key")" != "$key" ]; }
check "which is not the first" differs
check "not twice for a name" sh -c '! sh "$0" add anna' "$work/deploy/founder-key.sh"
for name in 'a b' 'A' '' "$(printf 'a%.0s' $(seq 33))"; do
    check "refuses the name \"$name\"" sh -c '! sh "$0" add "$1"' "$work/deploy/founder-key.sh" "$name"
done
check "takes a key back" founder remove anna
others_stay() { [ "$(sh "$work/deploy/founder-key.sh" list)" = boris ] && [ "$(stat -c %a "$keys")" = 644 ]; }
check "and leaves the others, still readable" others_stay
check "says when there is none to take back" sh -c '! sh "$0" remove anna' "$work/deploy/founder-key.sh"
cp "$keys" "$work/keys.kept"
rm "$work/running" "$work/sockets"
sed -i '$a QUORUM_TURN_SECRET='"$(printf '%064d' 1)" "$env_file"
check "installs over the keys" run new.example.org 203.0.113.10
check "and leaves them" cmp -s "$keys" "$work/keys.kept"
quiet() { ! grep -q "founder-key.sh add" "$work/said"; }
check "without saying that nobody can open a room" quiet

# The firewall script, with a stand-in for ufw and a rules file of its own.
cat >"$work/bin/ufw" <<'STUB'
#!/bin/sh
echo "ufw $*" >>"$STUB/ufw"
case $1 in
status) [ -f "$STUB/ufw-off" ] && echo "Status: inactive" || echo "Status: active" ;;
reload) [ ! -f "$STUB/reload-fails" ] || exit 1 ;;
esac
exit 0
STUB
chmod +x "$work/bin/ufw"
cp "$root/deploy/firewall-ufw.sh" "$work/deploy/"
printf '*filter\n# End required lines\n-A ufw-before-input -i lo -j ACCEPT\nCOMMIT\n' >"$work/rules"
cp "$work/rules" "$work/rules.orig"
echo 'QUORUM_RELAY_SHARDS=4' >"$work/deploy/.env"
firewall() {
    STUB=$work QUORUM_UFW_RULES=$work/rules PATH="$work/bin:$PATH" \
        sh "$work/deploy/firewall-ufw.sh" "$@" >"$work/said" 2>&1
}
untouched() { cmp -s "$work/rules" "$work/rules.orig" && ! grep -q '^ufw allow' "$work/ufw"; }
: >"$work/ufw"
touch "$work/ufw-off"
inactive() { ! firewall 203.0.113.10 && untouched; }
check "changes nothing while ufw is off" inactive
rm "$work/ufw-off"
touch "$work/reload-fails"
refused_rules() { ! firewall 203.0.113.10 && untouched; }
check "puts the rules back when ufw does not take them" refused_rules
rm "$work/reload-fails"
check "opens the ports" firewall 203.0.113.10
opened() {
    [ "$(grep -c '^ufw allow ' "$work/ufw")" -eq 5 ] &&
        [ "$(grep -c '^ufw allow proto [a-z]* to 203.0.113.10 port ' "$work/ufw")" -eq 5 ] &&
        grep -q 'proto udp to 203.0.113.10 port 3480:3483 ' "$work/ufw"
}
check "on the public address only, with a port for each thread" opened
check "opens them again without adding the limits twice" firewall 203.0.113.10
limited() { [ "$(grep -c 'dport 3478' "$work/rules")" -eq 2 ] && tail -n 1 "$work/rules" | grep -qx COMMIT; }
check "limits TURN once, inside the table" limited

exit $failed
