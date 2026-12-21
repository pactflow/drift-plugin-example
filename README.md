# Drift plugin example

This repository shows how to extend [Drift](https://support.smartbear.com/swagger/docs/contract-testing/drift/)
with your own plugins, written in Rust with the
[Drift plugin SDK](https://github.com/pactflow/drift-plugin-sdk). It has two plugins:

- **`csv-plugin`**: a new content type. Drift can read, build and validate `text/csv` bodies.
- **`websocket-plugin`**: a new transport. Drift can test an AsyncAPI request/reply operation over a
  WebSocket.

Each one is the least you need for its job, and is meant to be copied. The walkthrough below builds,
installs and runs both against a small demo service.

> **Plugin authoring is experimental.** The SDK and the plugin interface can change between releases.
> This example was written against `drift-plugin-sdk` 0.1.0, which targets the plugin interface (WIT)
> `drift:plugins@1.0.0`. That interface is implemented by Drift bundle `2610.2.0` and later.

## What you need

- Rust, with the `wasm32-wasip2` target. This repository's `rust-toolchain.toml` adds it for you when
  you use `rustup`.
- [`just`](https://github.com/casey/just), to run the recipes in the `justfile`.
- Drift, installed and logged in. See the
  [installation guide](https://support.smartbear.com/swagger/docs/contract-testing/drift/how-to-guides/installation-guide/),
  then run `drift auth login`.

Drift loads plugins from the `plugins` folder of its home directory, `~/.drift/plugins` in a standard
install. If you installed Drift some other way and it reports that it cannot find a plugin, set
`DRIFT_PLUGIN_DIR` to the folder your plugins are in.

## How a plugin fits into Drift

A Drift plugin is a WebAssembly component. Drift loads it from its plugin directory, asks it what it
can do, and calls it when a test needs that capability:

- A **data format** plugin is called for bodies with the content types it handles.
- A **network transport** plugin is called for AsyncAPI servers with the protocol it handles.

The contract between Drift and a plugin is written in WIT, the WebAssembly interface language. It is
in [`wit/plugin.wit`](wit/plugin.wit), copied from the SDK. Each plugin has a small world file that
lists the parts of the contract it implements. For the background, read
[How Drift Plugins Work](https://support.smartbear.com/swagger/docs/contract-testing/drift/concepts/how-drift-plugins-work/).

## 1. Start the demo service

The demo service has a CSV endpoint and a WebSocket. Leave it running in its own terminal:

```sh
just server
```

```
demo-server listening on http://127.0.0.1:8080 and ws://127.0.0.1:8080/quotes
```

## 2. The CSV plugin

### What it implements

[`crates/csv-plugin/wit/world.wit`](crates/csv-plugin/wit/world.wit) says the plugin has a manifest and
is a data format:

```wit
world csv-plugin {
  export drift:plugins/plugin-manifest@1.0.0;
  export drift:plugins/data-format@1.0.0;
}
```

The manifest, in [`src/plugin.rs`](crates/csv-plugin/src/plugin.rs), tells Drift the plugin's name and
the content type it handles:

```rust
Manifest::builder("csv", env!("CARGO_PKG_VERSION"))
    .description("Example plugin: CSV data format")
    .capability(
        // For a data format, the content types it handles go in the metadata.
        Capability::new("csv", CapabilityType::DataFormat)
            .metadata("content-type", "text/csv"),
    )
```

The data format interface has four functions:

| Function | What the CSV plugin does |
| --- | --- |
| `supports-content-type` | Answers yes for `text/csv`, whatever its parameters |
| `parse` | Reads the body into a list of rows, one map per row, keyed by the header |
| `construct` | Writes a list of rows as CSV, for requests that send CSV |
| `validate` | Checks a body against the schema and the test's expectation |

CSV has no schema language, so `validate` passes the rows to Drift's JSON plugin, which checks them
against the JSON schema in your OpenAPI document. A plugin hands work to another plugin by returning a
`forward` result instead of an answer:

```rust
match schema {
    // CSV has no schema language of its own. The rows are now plain data, so hand them to
    // the JSON plugin, which checks them against the JSON schema and compares them with
    // the expectation. Its answer goes straight back to whoever asked us.
    Some(schema) => forward_to_json(expected, rows, schema),
```

So that a schema can say `type: integer`, `parse` turns cells that look like numbers into numbers. An
empty cell becomes null, and a number with a leading zero, such as `0123`, stays text.

The CSV work itself is in [`src/format.rs`](crates/csv-plugin/src/format.rs). It knows nothing about
Drift, and its unit tests run on your machine:

```sh
cargo test -p csv-plugin
```

### Build and install it

```sh
just build
just install
```

`just build` compiles each plugin for `wasm32-wasip2` and copies it to `target/plugins/<name>.plugin`.
`just install` installs each file with `drift component install`, which asks you to confirm, and records
its SHA-256 checksum.

### Run it

[`drift/products.openapi.yaml`](drift/products.openapi.yaml) describes `GET /products.csv`, which returns
`text/csv` rows with an integer `id`, a string `name` and a number `price`. The test case lists the
plugin by its installed name:

```yaml
plugins:
  - name: oas
  - name: json
  # The example plugin. Drift uses it for any text/csv body.
  - name: csv-plugin
```

```sh
just verify-csv
```

```
│ Products as CSV ┆ getProductsCsv ┆ products:getProductsCsv ┆ OK     │
```

### See it fail

Stop the demo service and start it with `--broken`. It then returns `id,title` instead of
`id,name,price`:

```sh
just server --broken
just verify-csv
```

```
│   Operation 'getProductsCsv':
│
│       schema:
│           1) /0 -> "name" is a required property
│           2) /0 -> "price" is a required property
```

## 3. The WebSocket plugin

### What it implements

[`crates/websocket-plugin/wit/world.wit`](crates/websocket-plugin/wit/world.wit):

```wit
world websocket-plugin {
  export drift:plugins/plugin-manifest@1.0.0;
  export drift:plugins/network-transport@1.0.0;
  export drift:plugins/async-operations@1.0.0;
}
```

Its manifest registers a network transport for the protocol `ws`:

```rust
Capability::new("ws", CapabilityType::NetworkTransport).metadata("protocol", "ws"),
```

Drift's AsyncAPI plugin reads the document and works out what to do. When the chosen server has
`protocol: ws`, Drift hands the network side to this plugin:

```yaml
servers:
  local:
    host: localhost:8080
    # Drift hands any server with this protocol to the example WebSocket plugin.
    protocol: ws
```

### The calls Drift makes

The `getQuote` operation in [`drift/quotes.asyncapi.yaml`](drift/quotes.asyncapi.yaml) has a `reply`,
so Drift runs it as a request/reply. It calls the plugin four times:

1. **`plan-transport`**, while preparing the operation. The plugin works out the URL,
   `ws://localhost:8080/quotes`, from the server and the channel address, and the reply timeout from
   the test's `timeout-ms`. Drift stores this plan with the operation. See
   [`src/plan.rs`](crates/websocket-plugin/src/plan.rs).
2. **`begin-async-operation`**. The plugin opens the WebSocket and returns a handle.
3. **`publish-message`**. The plugin sends the request, which Drift has already encoded as JSON.
4. **`complete-async-operation`**. The plugin waits for the reply, closes the socket, and returns the
   reply. The AsyncAPI plugin then validates it against the reply message's schema.

The socket stays open from step 2 to step 4. A plugin instance keeps its memory between calls, so the
plugin keeps open sockets in [`src/connections.rs`](crates/websocket-plugin/src/connections.rs). The
socket itself is an ordinary `std::net::TcpStream` with the
[`tungstenite`](https://crates.io/crates/tungstenite) WebSocket client on top
([`src/socket.rs`](crates/websocket-plugin/src/socket.rs)). Under Drift, the TCP stream uses WASI
sockets, which Drift lets plugins use.

The tests for all three run on your machine:

```sh
cargo test -p websocket-plugin
```

### Run it

`just build` and `just install` in step 2 built and installed this plugin too. Start the demo service
without `--broken`, then:

```sh
just verify-ws
```

```
│ Quotes over a WebSocket ┆ getQuote_ABC  ┆ quotes:getQuote:quoteRequest ┆ OK     │
```

### See it fail

With `just server --broken`, the service replies `{"ticker":"ABC"}`:

```
│   Operation 'getQuote_ABC':
│
│       body:
│           1) $ -> Actual map is missing the following keys: symbol
│       schema:
│           1) "symbol" is a required property
│           2) "price" is a required property
```

The demo service never answers the symbol `SLOW`. The `getQuote_slow` test, tagged `slow`, shows what
a timeout looks like:

```sh
just verify-ws-timeout
```

```
│   Operation 'getQuote_slow':
│
│       Reply capture failed: no reply from ws://localhost:8080/quotes within
│       500 ms
```

To point a test at another WebSocket, set `url` in its parameters, for example
`url: ws://localhost:9000/quotes`.

## Run everything at once

```sh
just demo
```

`just demo` builds and installs both plugins, starts the demo service, and runs every test case: the CSV
and WebSocket cases pass, and the slow WebSocket case fails with its timeout. It then restarts the
service with `--broken` and checks that both plugins catch the broken contract. A case that is meant to
fail only counts when it fails with the expected message. Stop `just server` first, because the demo
starts its own service on port 8080. Drift's output for each case is in `target/demo/`.

CI runs `just demo` on every push, against the latest Drift release. It signs in to PactFlow with the
`PACT_BROKER_BASE_URL` and `PACT_BROKER_TOKEN` repository secrets, and skips the demo when they are not
set, as on pull requests from forks.

## Limitations

These are choices made to keep the example small:

- The WebSocket plugin supports only request/reply (`async-request-reply`). It does not observe a
  channel or inject messages.
- It connects to `ws://` only, not `wss://`, and sends no headers or subprotocols.
- The handshake, the send and the reply wait each give up after the test's `timeout-ms`, which defaults to 5000 ms for this plugin. Opening the TCP connection uses your system's connect timeout.
- It sends and reads text frames only, and reads one reply per request on the same connection.
- The CSV plugin reads the first row as the header and turns number-like cells into numbers.

## Where next

- [How Drift Plugins Work](https://support.smartbear.com/swagger/docs/contract-testing/drift/concepts/how-drift-plugins-work/):
  capabilities, how Drift chooses a plugin, and the versions to keep apart.
- [Plugin Interface](https://support.smartbear.com/swagger/docs/contract-testing/drift/reference/plugin-interface/):
  every capability, function and host import.
- [`drift-plugin-sdk` on docs.rs](https://docs.rs/drift-plugin-sdk) and its
  [repository](https://github.com/pactflow/drift-plugin-sdk).

## Repository layout

| Path | What |
| --- | --- |
| `crates/csv-plugin` | The CSV data format plugin |
| `crates/websocket-plugin` | The WebSocket transport plugin |
| `crates/demo-server` | The demo service the tests run against |
| `drift/` | The OpenAPI and AsyncAPI documents, and the Drift test cases |
| `scripts/demo.sh` | Runs every test case for `just demo` and checks each result |
| `wit/plugin.wit` | The plugin interface, copied from the SDK. Do not edit it. |

## License

Apache-2.0. See [LICENSE](LICENSE).
