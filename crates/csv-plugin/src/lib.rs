//! An example Drift plugin: a data format for CSV (`text/csv`).
//!
//! Drift calls a data format plugin to read a body (`parse`), to build one (`construct`), and to check
//! one (`validate`). The CSV work is in `format.rs`; `plugin.rs` connects it to Drift.

pub mod format;

// The Drift side. It is only built for WebAssembly: the exports it declares mean nothing on your
// machine, where the unit tests in `format` run.
#[cfg(target_arch = "wasm32")]
mod plugin;
