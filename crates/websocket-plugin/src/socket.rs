//! A WebSocket client over a plain TCP stream. In Drift, `std::net::TcpStream` is backed by WASI
//! sockets, which the host lets plugins use.

use std::io::ErrorKind;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::handshake::HandshakeError;
use tungstenite::{Message, WebSocket};

use crate::connections::Socket;

/// An open `ws://` connection.
pub struct TungsteniteSocket {
    url: String,
    timeout_ms: u64,
    socket: WebSocket<TcpStream>,
}

/// How often to look for progress while waiting.
const POLL: Duration = Duration::from_millis(10);

impl TungsteniteSocket {
    /// Opens a TCP connection to the URL's host and performs the WebSocket handshake.
    ///
    /// The stream is non-blocking from the start, so the handshake, and later the send, give up
    /// after `timeout_ms` instead of waiting forever for a server that accepts the connection but
    /// never answers. The TCP connection itself uses the system's connect timeout.
    pub fn connect(url: &str, timeout_ms: u64) -> Result<Self, String> {
        let address = url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next())
            .filter(|host| !host.is_empty())
            .ok_or_else(|| format!("'{url}' is not a ws:// URL"))?;
        let stream =
            TcpStream::connect(address).map_err(|e| format!("cannot connect to {url}: {e}"))?;
        stream
            .set_nonblocking(true)
            .map_err(|e| format!("cannot connect to {url}: {e}"))?;

        let deadline = deadline(timeout_ms);
        let mut attempt = tungstenite::client::client(url, stream);
        let socket = loop {
            match attempt {
                Ok((socket, _response)) => break socket,
                Err(HandshakeError::Interrupted(handshake)) => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "WebSocket handshake with {url} did not finish within {timeout_ms} ms"
                        ));
                    }
                    thread::sleep(POLL);
                    attempt = handshake.handshake();
                }
                Err(HandshakeError::Failure(e)) => {
                    return Err(format!("WebSocket handshake with {url} failed: {e}"))
                }
            }
        };
        Ok(Self {
            url: url.to_string(),
            timeout_ms,
            socket,
        })
    }
}

fn deadline(timeout_ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(timeout_ms)
}

fn would_block(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(e) if e.kind() == ErrorKind::WouldBlock)
}

impl Socket for TungsteniteSocket {
    /// Sends one text frame, waiting up to the connection's timeout for it to be written.
    fn send_text(&mut self, text: &str) -> Result<(), String> {
        let deadline = deadline(self.timeout_ms);
        let mut result = self.socket.send(Message::Text(text.into()));
        loop {
            match result {
                Ok(()) => return Ok(()),
                // The frame is queued; keep flushing until it is written.
                Err(ref e) if would_block(e) => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "could not send to {} within {} ms",
                            self.url, self.timeout_ms
                        ));
                    }
                    thread::sleep(POLL);
                    result = self.socket.flush();
                }
                Err(e) => return Err(format!("cannot send to {}: {e}", self.url)),
            }
        }
    }

    /// Waits for the next text message. Control frames, such as pings, are skipped.
    ///
    /// The stream is non-blocking, so this polls until the deadline. That works the same way on
    /// your machine and under WASI.
    fn read_text(&mut self, timeout_ms: u64) -> Result<String, String> {
        let deadline = deadline(timeout_ms);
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
                Err(ref e) if would_block(e) => {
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
        let mut socket = TungsteniteSocket::connect(&url, 2000).unwrap();
        socket.send_text("hello").unwrap();
        assert_eq!(socket.read_text(2000).unwrap(), "echo:hello");
        socket.close();
    }

    #[test]
    fn read_times_out_with_url_and_timeout_in_the_message() {
        let url = server(|_| None);
        let mut socket = TungsteniteSocket::connect(&url, 2000).unwrap();
        socket.send_text("hello").unwrap();
        let e = socket.read_text(200).unwrap_err();
        assert!(e.contains(&url) && e.contains("200 ms"), "{e}");
    }

    #[test]
    fn connect_failure_names_the_url() {
        let e = TungsteniteSocket::connect("ws://127.0.0.1:1/nothing", 2000)
            .err()
            .expect("connecting to port 1 fails");
        assert!(e.contains("ws://127.0.0.1:1/nothing"), "{e}");
    }

    #[test]
    fn handshake_times_out_when_the_server_never_upgrades() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            // Accept the TCP connection, then say nothing.
            let (_stream, _) = listener.accept().unwrap();
            thread::sleep(std::time::Duration::from_secs(3));
        });
        let url = format!("ws://{addr}/quotes");
        let started = std::time::Instant::now();
        let e = TungsteniteSocket::connect(&url, 200)
            .err()
            .expect("the handshake times out");
        assert!(e.contains(&url) && e.contains("200 ms"), "{e}");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn server_closing_first_is_an_error_not_a_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let ws = tungstenite::accept(stream).unwrap();
            drop(ws);
        });
        let url = format!("ws://{addr}/quotes");
        let mut socket = TungsteniteSocket::connect(&url, 2000).unwrap();
        let _ = socket.send_text("hello");
        let e = socket.read_text(2000).unwrap_err();
        assert!(e.contains(&url) && !e.contains("within"), "{e}");
    }
}
