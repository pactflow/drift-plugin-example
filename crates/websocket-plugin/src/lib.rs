//! An example Drift plugin: a WebSocket transport for AsyncAPI request/reply.
//!
//! `plan.rs` works out where to connect, `connections.rs` keeps sockets open between Drift's calls,
//! and `socket.rs` is the WebSocket client. `plugin.rs` connects them to Drift.

pub mod connections;
pub mod plan;
pub mod socket;

// The Drift side. It is only built for WebAssembly: the exports it declares mean nothing on your
// machine, where the unit tests run.
#[cfg(target_arch = "wasm32")]
mod plugin;
