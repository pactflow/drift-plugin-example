use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

/// Serves the app on a free port and returns its address.
async fn serve(broken: bool) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, demo_server::app(broken))
            .await
            .unwrap();
    });
    addr.to_string()
}

async fn get_csv(addr: &str) -> (String, String) {
    let response = reqwest::get(format!("http://{addr}/products.csv"))
        .await
        .unwrap();
    let content_type = response.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_string();
    (content_type, response.text().await.unwrap())
}

/// Sends one message on /quotes and returns the reply, or None after 300 ms.
async fn quote(addr: &str, request: &str) -> Option<String> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/quotes"))
        .await
        .unwrap();
    ws.send(Message::Text(request.into())).await.unwrap();
    match tokio::time::timeout(Duration::from_millis(300), ws.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => Some(text.to_string()),
        _ => None,
    }
}

#[tokio::test]
async fn serves_products_as_csv() {
    let addr = serve(false).await;
    let (content_type, body) = get_csv(&addr).await;
    assert!(content_type.starts_with("text/csv"), "{content_type}");
    assert_eq!(body, "id,name,price\n1,Pen,1.5\n2,Notebook,4.25\n");
}

#[tokio::test]
async fn broken_csv_drops_the_price() {
    let addr = serve(true).await;
    assert_eq!(get_csv(&addr).await.1, "id,title\n1,Pen\n");
}

#[tokio::test]
async fn replies_with_a_quote() {
    let addr = serve(false).await;
    let reply = quote(&addr, r#"{"symbol":"ABC"}"#).await.unwrap();
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply, serde_json::json!({"symbol": "ABC", "price": 12.34}));
}

#[tokio::test]
async fn broken_quote_has_no_price() {
    let addr = serve(true).await;
    let reply = quote(&addr, r#"{"symbol":"ABC"}"#).await.unwrap();
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply, serde_json::json!({"ticker": "ABC"}));
}

#[tokio::test]
async fn slow_symbol_gets_no_reply() {
    let addr = serve(false).await;
    assert_eq!(quote(&addr, r#"{"symbol":"SLOW"}"#).await, None);
}
