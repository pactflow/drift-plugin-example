//! Connects the WebSocket transport to Drift. Compiled only for WebAssembly, where Drift loads it.
//!
//! For an AsyncAPI operation whose server has `protocol: ws`, Drift calls, in order:
//!
//! 1. `plan-transport`, while preparing the operation. The plan is stored with the operation.
//! 2. `begin-async-operation`, which opens the socket and returns a handle.
//! 3. `publish-message`, which sends the request.
//! 4. `complete-async-operation`, which waits for the reply and closes the socket.

use std::cell::RefCell;
use std::collections::HashMap;

use drift_plugin_sdk::bindings::drift::plugins::data_values::DataValue as WitDataValue;
use drift_plugin_sdk::{Capability, CapabilityType, DataValue, Manifest};

use crate::connections::Connections;
use crate::plan::{plan_transport, Plan};
use crate::socket::TungsteniteSocket;

wit_bindgen::generate!({
    world: "component:websocket-plugin/websocket-plugin",
    path: ["../../wit/plugin.wit", "wit/world.wit"],
    generate_all,
    with: {
        // Use the SDK's `data-value` types, so that `DataValue::pack` and `unpack` work on them.
        "drift:plugins/data-values@1.0.0": drift_plugin_sdk::bindings::drift::plugins::data_values,
    }
});

use drift::plugins::interop::{AsyncHandle, AsyncOutcome, FutureComputation};
use exports::drift::plugins::async_operations::Guest as AsyncOperations;
use exports::drift::plugins::network_transport::Guest as NetworkTransport;
use exports::drift::plugins::plugin_manifest::Guest as PluginManifest;

drift_plugin_sdk::manifest_into_wit!(exports::drift::plugins::plugin_manifest);

thread_local! {
    // A plugin instance keeps its memory between Drift's calls, so open sockets can wait here.
    static CONNECTIONS: RefCell<Connections<TungsteniteSocket>> = RefCell::default();
    // The plan for each open handle: `complete-async-operation` is not given it again.
    static PLANS: RefCell<HashMap<String, Plan>> = RefCell::default();
}

struct WebSocketPlugin;

impl PluginManifest for WebSocketPlugin {
    fn get_manifest() -> exports::drift::plugins::plugin_manifest::Manifest {
        Manifest::builder("websocket", env!("CARGO_PKG_VERSION"))
            .description("Example plugin: WebSocket transport for AsyncAPI request/reply")
            .capability(
                // The key is the AsyncAPI server protocol this transport handles.
                Capability::new("ws", CapabilityType::NetworkTransport).metadata("protocol", "ws"),
            )
            .build()
            .expect("the manifest is valid")
            .into()
    }
}

impl NetworkTransport for WebSocketPlugin {
    fn plan_transport(request: WitDataValue) -> FutureComputation {
        completed(unpack(&request).and_then(|request| {
            plan_transport(&request)
                .map(|plan| plan.to_data_value())
                .map_err(|e| e.to_string())
        }))
    }
}

impl AsyncOperations for WebSocketPlugin {
    fn begin_async_operation(
        _namespace: String,
        operation_id: String,
        inputs: WitDataValue,
    ) -> Result<AsyncHandle, String> {
        let plan = plan_from_inputs(&inputs)?;
        let socket = TungsteniteSocket::connect(&plan.url, plan.timeout_ms)?;
        let id = CONNECTIONS.with_borrow_mut(|c| c.begin(&operation_id, socket));
        PLANS.with_borrow_mut(|plans| plans.insert(id.clone(), plan));
        Ok(AsyncHandle { id })
    }

    fn publish_message(
        _namespace: String,
        operation_id: String,
        inputs: WitDataValue,
    ) -> FutureComputation {
        completed(unpack(&inputs).and_then(|inputs| {
            let text = payload_text(inputs.get("payload").unwrap_or(&DataValue::Null))?;
            CONNECTIONS.with_borrow_mut(|c| c.publish(&operation_id, &text))?;
            Ok(DataValue::Map(HashMap::new()))
        }))
    }

    fn complete_async_operation(
        _namespace: String,
        _operation_id: String,
        handle: AsyncHandle,
        outcome: AsyncOutcome,
    ) -> FutureComputation {
        let plan = PLANS.with_borrow_mut(|plans| plans.remove(&handle.id));
        if let AsyncOutcome::Error(error) = outcome {
            // Publishing failed. Release the socket and pass the error on.
            CONNECTIONS.with_borrow_mut(|c| c.abandon(&handle.id));
            return completed(Err(error));
        }
        let Some(plan) = plan else {
            return completed(Err(format!(
                "no WebSocket is open for handle '{}'",
                handle.id
            )));
        };
        let reply = CONNECTIONS.with_borrow_mut(|c| c.complete(&handle.id, plan.timeout_ms));
        completed(reply.map(|text| captured_message(text, &plan.url)))
    }
}

export!(WebSocketPlugin);

/// Drift passes the whole execution plan; the transport plan is under `transport`.
fn plan_from_inputs(inputs: &WitDataValue) -> Result<Plan, String> {
    let inputs = unpack(inputs)?;
    let transport = inputs
        .get("transport")
        .ok_or("the execution plan has no transport plan")?;
    Plan::from_data_value(transport).map_err(|e| e.to_string())
}

/// The request to send. By the time it gets here, Drift has encoded the payload as text or bytes.
fn payload_text(payload: &DataValue) -> Result<String, String> {
    match payload {
        DataValue::String(text) => Ok(text.clone()),
        DataValue::Bytes(bytes) => String::from_utf8(bytes.clone()).map_err(|_| {
            "the payload is not UTF-8 text; this plugin sends text frames only".to_string()
        }),
        DataValue::Null => Ok(String::new()),
        other => Err(format!(
            "the payload must be text or bytes, got {}",
            other.type_name()
        )),
    }
}

/// A captured message in the shape the AsyncAPI plugin validates: `payload`, `headers`, `metadata`.
fn captured_message(text: String, url: &str) -> DataValue {
    let payload = if text.is_empty() {
        DataValue::Null
    } else {
        DataValue::String(text)
    };
    let metadata = HashMap::from([
        (
            "transport-protocol".to_string(),
            DataValue::String("ws".to_string()),
        ),
        ("url".to_string(), DataValue::String(url.to_string())),
    ]);
    DataValue::Map(HashMap::from([
        ("payload".to_string(), payload),
        ("headers".to_string(), DataValue::Map(HashMap::new())),
        ("metadata".to_string(), DataValue::Map(metadata)),
    ]))
}

fn unpack(value: &WitDataValue) -> Result<DataValue, String> {
    DataValue::unpack(value).map_err(|e| e.to_string())
}

/// Wraps a finished result. Drift reads an `Err` as the operation having failed.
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
