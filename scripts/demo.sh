#!/usr/bin/env bash
# Runs every test case against the demo server, first working and then broken, and checks that
# each one passes or fails the way the README says. A run that is meant to fail only counts when
# it fails with the expected message, so a missing plugin or a server that did not start is not
# mistaken for the plugin catching a problem.
#
# Expects the plugins to be installed (`just install`) and `drift-verify` to be on your PATH.
set -euo pipefail

cd "$(dirname "$0")/.."

PORT=8080
LOG_DIR=target/demo
mkdir -p "$LOG_DIR"

server_pid=""
stop_server() {
    if [[ -n "$server_pid" ]]; then
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
        server_pid=""
    fi
}
trap stop_server EXIT

port_answers() {
    curl -fs "http://localhost:$PORT/products.csv" >/dev/null 2>&1
}

start_server() {
    stop_server
    if port_answers; then
        echo "Something is already listening on port $PORT, such as 'just server'. Stop it and run the demo again." >&2
        exit 1
    fi
    ./target/debug/demo-server --port "$PORT" "$@" >"$LOG_DIR/server.log" 2>&1 &
    server_pid=$!
    for _ in $(seq 1 50); do
        # The server must still be ours: one that exits (for example, port in use) does not count.
        if ! kill -0 "$server_pid" 2>/dev/null; then
            break
        fi
        if port_answers; then
            return 0
        fi
        sleep 0.2
    done
    echo "The demo server did not start. Its log:" >&2
    cat "$LOG_DIR/server.log" >&2
    exit 1
}

failures=0

# expect_pass <name> <drift-verify args...>
expect_pass() {
    local name=$1
    shift
    local log="$LOG_DIR/$name.log"
    if drift-verify "$@" >"$log" 2>&1; then
        echo "ok    $name passed"
    else
        echo "FAIL  $name should pass but failed. Output: $log"
        tail -n 20 "$log" | sed 's/^/      /'
        failures=$((failures + 1))
    fi
}

# expect_fail <name> <expected text> <drift-verify args...>
expect_fail() {
    local name=$1 expected=$2
    shift 2
    local log="$LOG_DIR/$name.log"
    if drift-verify "$@" >"$log" 2>&1; then
        echo "FAIL  $name should fail but passed. Output: $log"
        failures=$((failures + 1))
    elif grep -qF -- "$expected" "$log"; then
        echo "ok    $name failed as expected ($expected)"
    else
        echo "FAIL  $name failed, but not with \"$expected\". Output: $log"
        tail -n 20 "$log" | sed 's/^/      /'
        failures=$((failures + 1))
    fi
}

cargo build --quiet -p demo-server

echo "== Demo server keeping its contract"
start_server
expect_pass csv -f drift/products.tests.yaml -u "http://localhost:$PORT"
expect_pass ws -f drift/quotes.tests.yaml -t '!slow'
expect_fail ws-timeout "no reply from ws://localhost:$PORT/quotes within 500 ms" \
    -f drift/quotes.tests.yaml -t slow

echo "== Demo server breaking its contract (--broken)"
start_server --broken
expect_fail csv-broken '"price" is a required property' \
    -f drift/products.tests.yaml -u "http://localhost:$PORT"
expect_fail ws-broken '"symbol" is a required property' \
    -f drift/quotes.tests.yaml -t '!slow'

if ((failures > 0)); then
    echo "$failures check(s) did not behave as expected"
    exit 1
fi
echo "All checks behaved as expected"
