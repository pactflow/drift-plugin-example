//! Turning the AsyncAPI plugin's request into a WebSocket plan: where to connect and how long to
//! wait. Nothing here opens a socket, so it can be tested on your machine.

use drift_plugin_sdk::DataValue;

/// How long to wait for a reply when the test case does not say.
pub const DEFAULT_TIMEOUT_MS: u64 = 5000;

/// The only execution mode this plugin supports.
pub const REQUEST_REPLY: &str = "async-request-reply";

/// Where to send the request, and how long to wait for the reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub url: String,
    pub timeout_ms: u64,
}

/// Why a plan could not be made or read.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PlanError {
    #[error("{0}")]
    Invalid(String),
}

/// Makes a plan from the request the AsyncAPI plugin sends. The request carries the execution mode,
/// the channel address, the chosen `server` (`host`, optional `pathname`) and the test case's
/// `parameters` as `testcase-overrides`.
///
/// The URL is `ws://<host><pathname><channel address>`, unless the test case sets `url`. The reply
/// timeout is the test case's `timeout-ms`, or [`DEFAULT_TIMEOUT_MS`].
pub fn plan_transport(request: &DataValue) -> Result<Plan, PlanError> {
    if request.as_map().is_none() {
        return invalid("the transport plan request must be a map");
    }
    let mode = text(request, "execution-mode").unwrap_or_default();
    if mode != REQUEST_REPLY {
        return invalid(&format!(
            "the WebSocket plugin supports only {REQUEST_REPLY}, but this operation needs '{mode}'"
        ));
    }
    let channel = text(request, "channel-address")
        .ok_or_else(|| PlanError::Invalid("channel-address is required".to_string()))?;
    let overrides = request.get("testcase-overrides");

    let url = match overrides.and_then(|o| text(o, "url")) {
        Some(url) => url.to_string(),
        None => {
            let server = request.get("server");
            let host = server.and_then(|s| text(s, "host")).unwrap_or("localhost");
            let pathname = server.and_then(|s| text(s, "pathname")).unwrap_or("");
            format!("ws://{host}{}", join_path(pathname, channel))
        }
    };
    if !url.starts_with("ws://") {
        return invalid(&format!(
            "the WebSocket plugin can only connect to ws:// URLs, not '{url}'"
        ));
    }

    let timeout_ms = overrides
        .and_then(|o| o.get("timeout-ms"))
        .and_then(positive)
        .unwrap_or(DEFAULT_TIMEOUT_MS);
    Ok(Plan { url, timeout_ms })
}

impl Plan {
    /// The plan as Drift stores it. Drift hands it back, unchanged, to the later calls.
    pub fn to_data_value(&self) -> DataValue {
        DataValue::Map(
            [
                ("url", DataValue::String(self.url.clone())),
                ("timeout-ms", DataValue::Integer(self.timeout_ms as i64)),
                (
                    "execution-mode",
                    DataValue::String(REQUEST_REPLY.to_string()),
                ),
                ("transport-protocol", DataValue::String("ws".to_string())),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        )
    }

    /// Reads back a plan made by [`Plan::to_data_value`].
    pub fn from_data_value(value: &DataValue) -> Result<Plan, PlanError> {
        let url = text(value, "url")
            .ok_or_else(|| PlanError::Invalid("the plan has no url".to_string()))?
            .to_string();
        let timeout_ms = value
            .get("timeout-ms")
            .and_then(positive)
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        Ok(Plan { url, timeout_ms })
    }
}

fn invalid<T>(message: &str) -> Result<T, PlanError> {
    Err(PlanError::Invalid(message.to_string()))
}

fn text<'a>(value: &'a DataValue, key: &str) -> Option<&'a str> {
    value.get(key).and_then(DataValue::as_string)
}

fn positive(value: &DataValue) -> Option<u64> {
    match value {
        DataValue::Integer(n) if *n > 0 => Some(*n as u64),
        DataValue::UInteger(n) if *n > 0 => Some(*n),
        _ => None,
    }
}

/// Joins a server path and a channel address with exactly one `/` between them.
fn join_path(pathname: &str, channel: &str) -> String {
    let base = pathname.trim_end_matches('/');
    let channel = channel.trim_start_matches('/');
    let base = if base.is_empty() || base.starts_with('/') {
        base.to_string()
    } else {
        format!("/{base}")
    };
    format!("{base}/{channel}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn map(pairs: Vec<(&str, DataValue)>) -> DataValue {
        DataValue::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect::<HashMap<_, _>>(),
        )
    }

    fn s(v: &str) -> DataValue {
        DataValue::String(v.to_string())
    }

    fn request(
        mode: &str,
        pathname: Option<&str>,
        channel: Option<&str>,
        overrides: Vec<(&str, DataValue)>,
    ) -> DataValue {
        let mut server = vec![("host", s("localhost:8080")), ("protocol", s("ws"))];
        if let Some(p) = pathname {
            server.push(("pathname", s(p)));
        }
        let mut fields = vec![("execution-mode", s(mode)), ("server", map(server))];
        if let Some(c) = channel {
            fields.push(("channel-address", s(c)));
        }
        if !overrides.is_empty() {
            fields.push(("testcase-overrides", map(overrides)));
        }
        map(fields)
    }

    #[test]
    fn builds_url_from_server_and_channel() {
        let plan = plan_transport(&request(REQUEST_REPLY, None, Some("/quotes"), vec![])).unwrap();
        assert_eq!(plan.url, "ws://localhost:8080/quotes");
    }

    #[test]
    fn joins_pathname_and_channel_without_double_slashes() {
        let plan = plan_transport(&request(
            REQUEST_REPLY,
            Some("/api/"),
            Some("quotes"),
            vec![],
        ))
        .unwrap();
        assert_eq!(plan.url, "ws://localhost:8080/api/quotes");
    }

    #[test]
    fn url_override_wins() {
        let r = request(
            REQUEST_REPLY,
            None,
            Some("/quotes"),
            vec![("url", s("ws://other:9000/q"))],
        );
        assert_eq!(plan_transport(&r).unwrap().url, "ws://other:9000/q");
    }

    #[test]
    fn timeout_defaults_and_overrides() {
        let plain = request(REQUEST_REPLY, None, Some("/q"), vec![]);
        assert_eq!(
            plan_transport(&plain).unwrap().timeout_ms,
            DEFAULT_TIMEOUT_MS
        );
        let set = request(
            REQUEST_REPLY,
            None,
            Some("/q"),
            vec![("timeout-ms", DataValue::Integer(250))],
        );
        assert_eq!(plan_transport(&set).unwrap().timeout_ms, 250);
        let zero = request(
            REQUEST_REPLY,
            None,
            Some("/q"),
            vec![("timeout-ms", DataValue::Integer(0))],
        );
        assert_eq!(
            plan_transport(&zero).unwrap().timeout_ms,
            DEFAULT_TIMEOUT_MS
        );
    }

    #[test]
    fn rejects_other_execution_modes() {
        let e = plan_transport(&request("async-observe", None, Some("/q"), vec![])).unwrap_err();
        assert!(e.to_string().contains(REQUEST_REPLY), "{e}");
    }

    #[test]
    fn requires_channel_address() {
        let e = plan_transport(&request(REQUEST_REPLY, None, None, vec![])).unwrap_err();
        assert!(e.to_string().contains("channel-address"), "{e}");
    }

    #[test]
    fn rejects_non_ws_url_override() {
        for url in ["wss://secure/q", "http://plain/q"] {
            let r = request(REQUEST_REPLY, None, Some("/q"), vec![("url", s(url))]);
            let e = plan_transport(&r).unwrap_err();
            assert!(e.to_string().contains("ws://"), "{e}");
        }
    }

    #[test]
    fn rejects_non_map_request() {
        assert!(plan_transport(&s("nope")).is_err());
    }

    #[test]
    fn plan_round_trips_through_data_value() {
        let plan = Plan {
            url: "ws://localhost:8080/quotes".to_string(),
            timeout_ms: 750,
        };
        assert_eq!(Plan::from_data_value(&plan.to_data_value()).unwrap(), plan);
    }
}
