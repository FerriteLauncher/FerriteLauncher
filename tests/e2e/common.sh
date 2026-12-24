# Sourced by the end-to-end tests. Needs $here.

# wait_for_server PORT PID: wait until the server started as PID
# answers on PORT of 127.0.0.1. How long it takes to start differs a lot
# between computers and between runs.
wait_for_server() {
    if ! python3 -I "$here/wait_for_server.py" "$1" "$2"; then
        echo "FAILED: nothing answers on port $1" >&2
        exit 1
    fi
}

# only_own_folder DIR...: in these game or server directories, everything
# of Ferrite's is in .ferrite/.
only_own_folder() {
    local found
    found="$(find "$@" -mindepth 1 -name .ferrite -prune -o -iname '*ferrite*' -print)"
    [ -z "$found" ] || { echo "FAILED: files outside .ferrite: $found" >&2; exit 1; }
}

# show_failure STATUS: called first when a test ends. If it failed, print
# what `ferrite` said last (a command that fails ends the test before its
# output is shown) and the end of the logs in $work.
show_failure() {
    [ "$1" -ne 0 ] || return 0
    echo "== the test ended with status $1; ferrite's last output:"
    printf '%s\n' "${out:-(none)}"
    local log
    for log in "$work"/*.log; do
        [ -s "$log" ] || continue
        echo "== the end of ${log##*/}:"
        tail -n 40 "$log"
    done
}
