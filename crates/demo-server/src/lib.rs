//! The service the example plugins are tested against.
//!
//! * `GET /products.csv` returns a product list as CSV.
//! * `/quotes` is a WebSocket. Send `{"symbol":"ABC"}` and it replies `{"symbol":"ABC","price":12.34}`.
//!   It never replies to the symbol `SLOW`, so you can see a timeout.
//!
//! Started with `broken`, both break the contract, so you can see Drift report a failure.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

const PRODUCTS: &str = "id,name,price\n1,Pen,1.5\n2,Notebook,4.25\n";
const BROKEN_PRODUCTS: &str = "id,title\n1,Pen\n";
const PRICE: f64 = 12.34;

/// The routes. `broken` makes both endpoints break the contract.
pub fn app(broken: bool) -> Router {
    Router::new()
        .route("/products.csv", get(products))
        .route("/quotes", get(quotes))
        .with_state(broken)
}

async fn products(State(broken): State<bool>) -> impl IntoResponse {
    let body = if broken { BROKEN_PRODUCTS } else { PRODUCTS };
    ([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], body)
}

async fn quotes(upgrade: WebSocketUpgrade, State(broken): State<bool>) -> impl IntoResponse {
    upgrade.on_upgrade(move |socket| answer_quotes(socket, broken))
}

/// Replies to each quote request on the socket until the client closes it.
async fn answer_quotes(mut socket: WebSocket, broken: bool) {
    while let Some(Ok(message)) = socket.recv().await {
        let Message::Text(text) = message else {
            continue;
        };
        let Some(reply) = quote_reply(text.as_str(), broken) else {
            continue;
        };
        if socket.send(Message::Text(reply.into())).await.is_err() {
            break;
        }
    }
}

/// The reply to one request, or none for `SLOW` and for anything that is not a quote request.
fn quote_reply(request: &str, broken: bool) -> Option<String> {
    let request: Value = serde_json::from_str(request).ok()?;
    let symbol = request.get("symbol")?.as_str()?;
    if symbol == "SLOW" {
        return None;
    }
    let reply = if broken {
        json!({ "ticker": symbol })
    } else {
        json!({ "symbol": symbol, "price": PRICE })
    };
    Some(reply.to_string())
}
