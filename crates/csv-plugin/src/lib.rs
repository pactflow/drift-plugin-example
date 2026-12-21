//! An example Drift plugin: a data format for CSV (`text/csv`).
//!
//! Drift calls a data format plugin to read a body (`parse`), to build one (`construct`), and to check
//! one (`validate`). The CSV work is in `format.rs`; this file connects it to Drift.

pub mod format;

use std::collections::HashMap;

use drift_plugin_sdk::bindings::drift::plugins::data_values::DataValue as WitDataValue;
use drift_plugin_sdk::{Capability, CapabilityType, DataValue, Manifest};

wit_bindgen::generate!({
    world: "component:csv-plugin/csv-plugin",
    path: ["../../wit/plugin.wit", "wit/world.wit"],
    generate_all,
    with: {
        // Use the SDK's `data-value` types, so that `DataValue::pack` and `unpack` work on them.
        "drift:plugins/data-values@1.0.0": drift_plugin_sdk::bindings::drift::plugins::data_values,
    }
});

use drift::plugins::interop::ForwardParams;
use exports::drift::plugins::data_format::{FutureComputation, Guest as DataFormat};
use exports::drift::plugins::plugin_manifest::Guest as PluginManifest;

// `wit-bindgen` generated a `Manifest` of its own for this plugin. This lets us return the SDK's.
drift_plugin_sdk::manifest_into_wit!(exports::drift::plugins::plugin_manifest);

struct CsvPlugin;

impl PluginManifest for CsvPlugin {
    fn get_manifest() -> exports::drift::plugins::plugin_manifest::Manifest {
        Manifest::builder("csv", env!("CARGO_PKG_VERSION"))
            .description("Example plugin: CSV data format")
            .capability(
                // For a data format, the content types it handles go in the metadata.
                Capability::new("csv", CapabilityType::DataFormat)
                    .metadata("content-type", "text/csv"),
            )
            .build()
            .expect("the manifest is valid")
            .into()
    }
}

impl DataFormat for CsvPlugin {
    fn supports_content_type(content_type: String) -> bool {
        format::is_csv(&content_type)
    }

    /// Reads a CSV body into a list of rows.
    fn parse(data: WitDataValue, _content_type: Option<String>) -> FutureComputation {
        completed(unpack(&data).and_then(|data| {
            let parsed = format::parse_csv(&body_bytes(&data)?).map_err(|e| e.to_string())?;
            Ok(parsed)
        }))
    }

    /// Builds a CSV body from a list of rows.
    fn construct(data: WitDataValue) -> FutureComputation {
        completed(unpack(&data).and_then(|data| {
            format::construct_csv(&data)
                .map(DataValue::String)
                .map_err(|e| e.to_string())
        }))
    }

    /// Checks a CSV body. Problems are returned as a map of error lists; an empty map is a pass.
    fn validate(
        expected: Option<WitDataValue>,
        actual: WitDataValue,
        schema: Option<WitDataValue>,
        _content_type: Option<String>,
    ) -> FutureComputation {
        let inputs = unpack(&actual).and_then(|actual| {
            let expected = expected.as_ref().map(unpack).transpose()?;
            let schema = schema.as_ref().map(unpack).transpose()?;
            Ok((expected, actual, schema))
        });
        let (expected, actual, schema) = match inputs {
            Ok(inputs) => inputs,
            Err(e) => return completed(Err(e)),
        };

        let rows = match body_bytes(&actual)
            .and_then(|b| format::parse_csv(&b).map_err(|e| e.to_string()))
        {
            Ok(rows) => rows,
            Err(e) => return completed(Ok(errors("format", vec![e]))),
        };

        match schema {
            // CSV has no schema language of its own. The rows are now plain data, so hand them to
            // the JSON plugin, which checks them against the JSON schema and compares them with
            // the expectation. Its answer goes straight back to whoever asked us.
            Some(schema) => forward_to_json(expected, rows, schema),
            None => {
                let mismatches = expected
                    .map(|expected| format::compare(&expected, &rows))
                    .unwrap_or_default();
                completed(Ok(errors("mismatches", mismatches)))
            }
        }
    }
}

export!(CsvPlugin);

fn forward_to_json(
    expected: Option<DataValue>,
    rows: DataValue,
    schema: DataValue,
) -> FutureComputation {
    let mut data = HashMap::from([
        ("actual".to_string(), rows),
        ("schema".to_string(), schema),
        (
            "content-type".to_string(),
            DataValue::String("application/json".to_string()),
        ),
    ]);
    if let Some(expected) = expected {
        data.insert("expected".to_string(), expected);
    }
    match DataValue::Map(data).pack() {
        Ok(data) => FutureComputation::Forward(ForwardParams {
            capability: "data-format".to_string(),
            key: "application/json".to_string(),
            operation: "validate".to_string(),
            data,
        }),
        Err(e) => completed(Err(e.to_string())),
    }
}

/// The body as bytes. Drift passes a body as text or as bytes.
fn body_bytes(data: &DataValue) -> Result<Vec<u8>, String> {
    match data {
        DataValue::String(text) => Ok(text.as_bytes().to_vec()),
        DataValue::Bytes(bytes) => Ok(bytes.clone()),
        DataValue::Null => Ok(Vec::new()),
        other => Err(format!(
            "expected a CSV body as text or bytes, got {}",
            other.type_name()
        )),
    }
}

/// A validation result: `{ key: [messages] }`, or an empty map when there are none.
fn errors(key: &str, messages: Vec<String>) -> DataValue {
    let mut result = HashMap::new();
    if !messages.is_empty() {
        result.insert(
            key.to_string(),
            DataValue::List(messages.into_iter().map(DataValue::String).collect()),
        );
    }
    DataValue::Map(result)
}

fn unpack(value: &WitDataValue) -> Result<DataValue, String> {
    DataValue::unpack(value).map_err(|e| e.to_string())
}

/// Wraps a finished result. Drift reads an `Err` as the call having failed, not as a failed check.
fn completed(result: Result<DataValue, String>) -> FutureComputation {
    let packed = match result {
        Ok(value) => value.pack().map(|v| Ok((v,))),
        Err(message) => DataValue::String(message).pack().map(Err),
    };
    match packed {
        Ok(result) => FutureComputation::Completed(result),
        Err(e) => FutureComputation::Completed(Err(DataValue::String(e.to_string())
            .pack()
            .expect("a string always packs"))),
    }
}
