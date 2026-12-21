//! A WebSocket client over a plain TCP stream. In Drift, `std::net::TcpStream` is backed by WASI
//! sockets, which the host lets plugins use.

use std::io::ErrorKind;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::{Message, WebSocket};

use crate::connections::Socket;

/// An open `ws://` connection.
pub struct TungsteniteSocket {
    url: String,
    socket: WebSocket<TcpStream>,
}

/// How often to look for a reply while waiting.
const POLL: Duration = Duration::from_millis(10);

impl TungsteniteSocket {
    /// Opens a TCP connection to the URL's host and performs the WebSocket handshake.
    pub fn connect(url: &str) -> Result<Self, String> {
        let address = url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next())
            .filter(|host| !host.is_empty())
            .ok_or_else(|| format!("'{url}' is not a ws:// URL"))?;
        let stream =
            TcpStream::connect(address).map_err(|e| format!("cannot connect to {url}: {e}"))?;
        let (socket, _response) = tungstenite::client::client(url, stream)
            .map_err(|e| format!("WebSocket handshake with {url} failed: {e}"))?;
        Ok(Self {
            url: url.to_string(),
            socket,
        })
    }
}

impl Socket for TungsteniteSocket {
    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.socket
            .send(Message::Text(text.into()))
            .map_err(|e| format!("cannot send to {}: {e}", self.url))
    }

    /// Waits for the next text message. Control frames, such as pings, are skipped.
    ///
    /// The stream is switched to non-blocking and polled until the deadline, which works the same
    /// way on your machine and under WASI.
    fn read_text(&mut self, timeout_ms: u64) -> Result<String, String> {
        self.socket
            .get_mut()
            .set_nonblocking(true)
            .map_err(|e| format!("cannot wait for a reply from {}: {e}", self.url))?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => return Ok(text.as_str().to_string()),
                Ok(Message::Close(_)) => {
                    return Err(format!(
                        "{} closed the connection without a reply",
                        self.url
                    ))
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(format!("no reply from {} within {timeout_ms} ms", self.url));
                    }
                    thread::sleep(POLL);
                }
                Err(e) => return Err(format!("cannot read from {}: {e}", self.url)),
            }
        }
    }

    fn close(&mut self) {
        // Best effort: the operation's result does not depend on a clean close.
        let _ = self.socket.close(None);
        let _ = self.socket.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    /// Starts a one-connection server. `reply` maps each request to an optional reply.
    fn server(reply: fn(&str) -> Option<String>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            while let Ok(Message::Text(text)) = ws.read() {
                if let Some(answer) = reply(text.as_str()) {
                    let _ = ws.send(Message::Text(answer));
                }
            }
        });
        format!("ws://{addr}/quotes")
    }

    #[test]
    fn sends_a_request_and_reads_the_reply() {
        let url = server(|req| Some(format!("echo:{req}")));
        let mut socket = TungsteniteSocket::connect(&url).unwrap();
        socket.send_text("hello").unwrap();
        assert_eq!(socket.read_text(2000).unwrap(), "echo:hello");
        socket.close();
    }

    #[test]
    fn read_times_out_with_url_and_timeout_in_the_message() {
        let url = server(|_| None);
        let mut socket = TungsteniteSocket::connect(&url).unwrap();
        socket.send_text("hello").unwrap();
        let e = socket.read_text(200).unwrap_err();
        assert!(e.contains(&url) && e.contains("200 ms"), "{e}");
    }

    #[test]
    fn connect_failure_names_the_url() {
        let e = TungsteniteSocket::connect("ws://127.0.0.1:1/nothing")
            .err()
            .expect("connecting to port 1 fails");
        assert!(e.contains("ws://127.0.0.1:1/nothing"), "{e}");
    }
}
