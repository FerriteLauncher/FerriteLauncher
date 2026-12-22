# Sourced by run.sh and offline.sh: a keyring in $work and, in it and in
# $FERRITE_ROOT/accounts.json, a signed-in Microsoft account ("Alex") that
# is confirmed to own Minecraft. Ferrite starts no game without one.
#
# The account is put in by hand because Microsoft's sign-in is not faked.
# Needs a D-Bus session (dbus-run-session), gnome-keyring-daemon and
# secret-tool, and $work and $FERRITE_ROOT.

owner_uuid=069a79f444e94726a5befca90e38aaf5
services_address=https://api.minecraftservices.com
keyring_pid=""

# An empty keyring, unlocked with a throwaway password (its pid in
# $keyring_pid).
start_keyring() {
    mkdir -p "$work/keyring"
    eval "$(printf 'e2e' | XDG_DATA_HOME="$work/keyring" gnome-keyring-daemon --unlock --components=secrets 2>/dev/null)"
    keyring_pid="${GNOME_KEYRING_PID:-}"
    sleep 0.5
}

store_owner_token() {
    printf 'test-token' | secret-tool store --label=e2e service ferrite \
        username "$owner_uuid/access-token" target default application rust-keyring
}

clear_owner_token() {
    secret-tool clear service ferrite username "$owner_uuid/access-token"
}

# accounts.json with Alex (selected) and the offline account Steve. The
# argument is the services address that confirmed the ownership; empty for
# an entry without a confirmation. Alex's token has expired.
write_accounts() {
    local owner=""
    if [ -n "$1" ]; then owner=",\"ownership_service\":\"$1\""; fi
    mkdir -p "$FERRITE_ROOT"
    cat >"$FERRITE_ROOT/accounts.json" <<JSON
{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"$owner_uuid","expires_at":${2:-1}},
"client_id":"test"$owner},{"kind":"offline","name":"Steve"}],"selected":"$owner_uuid"}
JSON
}

sign_in_owner() {
    write_accounts "$services_address"
    store_owner_token
}
