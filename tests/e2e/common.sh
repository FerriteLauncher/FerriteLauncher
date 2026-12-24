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
