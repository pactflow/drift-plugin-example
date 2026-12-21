set shell := ["bash", "-euo", "pipefail", "-c"]

plugins := "csv-plugin websocket-plugin"

default:
    @just --list

# formatting and lint
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    for name in {{plugins}}; do cargo clippy --target wasm32-wasip2 -p "$name" -- -D warnings; done

# unit tests (plugins and demo server run on the host)
test:
    cargo test --workspace

# builds each plugin to target/plugins/<name>.plugin
build:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p target/plugins
    for name in {{plugins}}; do
        cargo build --release --target wasm32-wasip2 -p "$name"
        cp "target/wasm32-wasip2/release/${name//-/_}.wasm" "target/plugins/$name.plugin"
        echo "built target/plugins/$name.plugin"
    done

# installs the built plugins into Drift; pass --yes to skip the confirmation
install *flags: build
    #!/usr/bin/env bash
    set -euo pipefail
    for name in {{plugins}}; do
        file="target/plugins/$name.plugin"
        drift component install --file "$file" --sha256 "$(shasum -a 256 "$file" | cut -d' ' -f1)" {{flags}}
    done

# runs the demo server; pass --broken to break the contract
server *args:
    cargo run -p demo-server -- {{args}}

# runs the CSV plugin's test cases against the demo server
verify-csv:
    drift-verify -f drift/products.tests.yaml -u http://localhost:8080

# runs the WebSocket plugin's test cases against the demo server
verify-ws:
    drift-verify -f drift/quotes.tests.yaml -t '!slow'

# runs the WebSocket test the demo server never answers, to show a timeout
verify-ws-timeout:
    drift-verify -f drift/quotes.tests.yaml -t slow

# installs the plugins, then runs every test case against a working and a broken demo server
demo:
    just install --yes
    scripts/demo.sh
