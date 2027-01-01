#!/usr/bin/env bash
# End-to-end test of the rules for what a sandboxed game may reach, by
# protocol, name and path, and of the log of what it tried.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs, openssl and keytool.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar openssl keytool; do
        command -v "$tool" >/dev/null || { echo "sandbox_rules.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8811}"
base="http://127.0.0.1:$port"
web=8812 secure=8813 echo=8814
server_pid=""
sites_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$sites_pid" "$keyring_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    done
    rm -rf "$work"
}
trap cleanup EXIT

start_keyring
source "$here/fake_mirror.sh"
# A site of the web, whose certificate this computer and its Java trust.
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=localhost" \
    -addext "subjectAltName=DNS:localhost" -addext "basicConstraints=critical,CA:FALSE" \
    -keyout "$work/site.key" -out "$work/site.pem" 2>/dev/null
python3 -I "$here/fake_sites.py" "$web" "$secure" "$echo" "$work/site.pem" "$work/site.key" \
    >"$work/sites.log" 2>&1 &
sites_pid=$!
wait_for_server "$web" "$sites_pid"
export SSL_CERT_FILE="$work/site.pem"
java="$(readlink -f "$(command -v java)")"
java_home="$(dirname "$(dirname "$java")")"
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
sign_in_owner

out=""
run() { out="$("$ferrite" "$@" 2>&1)" || { echo "$out"; echo "FAILED: ferrite $*" >&2; exit 1; }; echo "$out"; }
check() {
    if ! grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
lacks() {
    if grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
# Start the game, which opens the addresses $1, with more JVM arguments.
fetch() {
    local args=(--jvm-arg "-Dferrite.e2e.fetch=$1") arg
    for arg in "${@:2}"; do args+=(--jvm-arg "$arg"); done
    run profile edit Rules "${args[@]}"
    run profile launch Rules --offline Steve
    check "FAKE-GAME started"
}

http="http://localhost:$web"
https="https://localhost:$secure"
tcp="tcp://localhost:$echo"
run profile create Rules e2e-1.0 --sandbox-files on --no-real-token --java "$java"

echo "== without rules, and what is tried is in the log"
mkdir "$work/pictures"
echo "a picture" >"$work/pictures/cat.txt"
fetch "$http/a,$tcp,file:$work/pictures/cat.txt"
check "fetch.$http/a=200"
check "fetch.$tcp=1"
check "fetch.file:$work/pictures/cat.txt=failed"
check "Sandbox: refused reading $work/pictures/cat.txt"
run profile sandbox-log Rules
check "x  tcp://localhost:$web"
check "x  $tcp"
check "reading $work/pictures/cat.txt"
lacks "$java_home"
lacks "$work/root"

echo "== only what the rules allow"
run profile edit Rules --sandbox-others block --sandbox-allow "$http/api" --sandbox-allow "$tcp"
run profile show Rules
check "only the game's own services; allowed: $http/api, $tcp"
fetch "$http/api/v1,$http/a,$http/apis,$http/api/../a,$https/api,$tcp,http://nowhere.invalid/"
check "fetch.$http/api/v1=200"
check "fetch.$http/a=403"
check "fetch.$http/apis=403"
check "fetch.$http/api/../a=403"
check "fetch.$https/api=failed"
check "fetch.$tcp=1"
check "fetch.http://nowhere.invalid/=failed"
check "Sandbox: refused a connection to $http/a"
run profile sandbox-log Rules --refused
check "$http/a"
check "nowhere.invalid"
lacks "$http/api/v1"
if grep -E "GET /(a|apis|api/\.\./a) " <(tail -n +3 "$work/sites.log"); then
    echo "FAILED: a refused request reached the server" >&2
    exit 1
fi

echo "== a path of an encrypted site"
run profile edit Rules --clear-sandbox-rules --sandbox-others allow
run profile edit Rules --sandbox-block "$https" --sandbox-allow "$https/api"
fetch "$https/api/v1,$https/a,$http/a"
check "fetch.$https/api/v1=200"
check "fetch.$https/a=403"
check "fetch.$http/a=200"
grep -q "^https GET /api/v1 " "$work/sites.log"
if grep -q "^https GET /a " "$work/sites.log"; then
    echo "FAILED: a refused request reached the server" >&2
    exit 1
fi
check "/.ferrite/sandbox/trusted"
run profile sandbox-log Rules
check "$https/a"

# Start the game, which opens the addresses $1, and edit its profile with the
# other arguments once it has opened the first one.
edit_while_it_runs() {
    run profile edit Rules --jvm-arg "-Dferrite.e2e.fetch=$1"
    "$ferrite" profile launch Rules --offline Steve >"$work/live.log" 2>&1 &
    live=$!
    for _ in $(seq 200); do
        if grep -q "^fetch\." "$work/live.log"; then break; fi
        sleep 0.1
    done
    run profile edit Rules "${@:2}"
    wait "$live"
    out="$(cat "$work/live.log")"
    echo "$out"
}

echo "== https is no longer opened, also for a game that runs"
edit_while_it_runs "$https/api,$https/api?until=failed" --sandbox-https-paths off
check "fetch.$https/api=200"
check "fetch.$https/api=failed"

echo "== without a certificate, and with rules about paths that do not count"
run profile show Rules
check "allowed: $https/api (off; site blocked as a whole); blocked: $https; https is never opened"
instance="$work/root/instances/rules"
[ -f "$instance/.ferrite/sandbox/trusted" ] || { echo "FAILED: the list is elsewhere" >&2; exit 1; }
# The game trusts the site itself, as it would one of the web.
mkdir "$work/trust"
keytool -importcert -noprompt -alias site -file "$work/site.pem" \
    -keystore "$work/trust/site" -storepass changeit 2>/dev/null
trust=("-Djavax.net.ssl.trustStore=$work/trust/site" "-Djavax.net.ssl.trustStorePassword=changeit")
run profile edit Rules --sandbox-folder "$work/trust"
asked="$(grep -c "^https GET" "$work/sites.log")"
fetch "$https/api,$https/a,$http/a" "${trust[@]}"
check "fetch trusts $work/trust/site"
lacks "/.ferrite/sandbox/trusted"
check "fetch.$https/api=failed"
check "fetch.$https/a=failed"
check "fetch.$http/a=200"
check "Sandbox: refused a connection to $https"
if [ -e "$instance/.ferrite/sandbox/trusted" ]; then
    echo "FAILED: the list of an earlier start was left" >&2
    exit 1
fi
if [ "$(grep -c "^https GET" "$work/sites.log")" != "$asked" ]; then
    echo "FAILED: a refused request reached the server" >&2
    exit 1
fi
for site in "$https/new" "localhost:$secure/new"; do
    if out="$("$ferrite" profile edit Rules --sandbox-allow "$site" 2>&1)"; then
        echo "FAILED: a rule about a path of https was taken" >&2
        exit 1
    fi
    check "the rule $site is about a path of https"
done
# A site that is allowed as a whole shows its own certificate.
run profile edit Rules --sandbox-others block --sandbox-allow "$https" --sandbox-allow "$http/api"
fetch "$https/api,$http/api,$http/a" "${trust[@]}"
check "fetch.$https/api=200"
check "fetch.$http/api=200"
check "fetch.$http/a=403"
run profile edit Rules --sandbox-others allow --sandbox-https-paths on --clear-sandbox-folders
run profile show Rules
lacks "never opened"

echo "== rules that change while the game runs"
run profile edit Rules --clear-sandbox-rules
run profile edit Rules --sandbox-block localhost
edit_while_it_runs "$http/a,$http/b?until=200" --sandbox-allow localhost
check "fetch.$http/a=failed"
check "fetch.$http/b=200"

echo "== the network is allowed, and the rules are kept"
run profile edit Rules --sandbox-block localhost --sandbox-network allowed
run profile show Rules
check "allowed (rules not in use: everything; blocked: localhost)"
fetch "$http/a,$tcp"
check "fetch.$http/a=200"
check "fetch.$tcp=1"
run profile edit Rules --sandbox-network rules
fetch "$http/a"
check "fetch.$http/a=failed"

echo "== the network is blocked and allowed while the game runs"
edit_while_it_runs "$http/a,$http/b?until=200" --sandbox-network allowed
check "fetch.$http/a=failed"
check "fetch.$http/b=200"
run profile edit Rules --clear-sandbox-rules --sandbox-network rules
edit_while_it_runs "$http/a,$http/b?until=failed" --sandbox-network blocked
check "fetch.$http/a=200"
check "fetch.$http/b=failed"

echo "== rules alone, with open files"
run profile edit Rules --sandbox-files off --sandbox-network rules \
    --sandbox-block "$https" --sandbox-allow "$https/api"
fetch "$https/api,$https/a,$http/a,file:$work/pictures/cat.txt"
check "Sandbox: the network follows the rules"
check "fetch.$https/api=200"
check "fetch.$https/a=403"
check "fetch.$http/a=200"
check "fetch.file:$work/pictures/cat.txt=ok"

echo "== a blocked network alone"
run profile edit Rules --sandbox-network blocked
fetch "$http/a,$tcp,file:$work/pictures/cat.txt"
check "Sandbox: no network"
check "fetch.$http/a=failed"
check "fetch.$tcp=failed"
check "fetch.file:$work/pictures/cat.txt=ok"

echo "== nothing is kept from the game"
run profile edit Rules --sandbox-network allowed --real-token
fetch "$https/a,$tcp,file:$work/pictures/cat.txt" "${trust[@]}"
lacks "Sandbox: "
check "fetch.$https/a=200"
check "fetch.$tcp=1"

echo "== the log can be cleared, and wrong rules are refused"
run profile sandbox-log Rules --clear
run profile sandbox-log Rules
lacks "localhost"
if out="$("$ferrite" profile edit Rules --sandbox-allow "ftp://example.com" 2>&1)"; then
    echo "FAILED: a rule for an unknown protocol was taken" >&2
    exit 1
fi

echo "== OK"
