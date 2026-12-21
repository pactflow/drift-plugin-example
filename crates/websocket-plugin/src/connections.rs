//! The sockets that are open between Drift's calls.
//!
//! Request/reply takes three calls: `begin-async-operation` opens the socket, `publish-message`
//! sends the request, and `complete-async-operation` waits for the reply. The socket has to live
//! between them. A plugin instance keeps its memory between calls, so the sockets are kept here,
//! by handle id and by operation id (`publish-message` is not given the handle).

use std::collections::HashMap;

/// What the plugin needs from a WebSocket. The real one is in `socket.rs`; the tests use a fake.
pub trait Socket {
    fn send_text(&mut self, text: &str) -> Result<(), String>;
    fn read_text(&mut self, timeout_ms: u64) -> Result<String, String>;
    fn close(&mut self);
}

/// The open sockets, keyed by handle id.
pub struct Connections<S: Socket> {
    next_id: u64,
    sockets: HashMap<String, S>,
    by_operation: HashMap<String, String>,
}

impl<S: Socket> Default for Connections<S> {
    fn default() -> Self {
        Self {
            next_id: 0,
            sockets: HashMap::new(),
            by_operation: HashMap::new(),
        }
    }
}

impl<S: Socket> Connections<S> {
    /// Keeps an open socket for an operation and returns its new handle id.
    pub fn begin(&mut self, operation_id: &str, socket: S) -> String {
        self.next_id += 1;
        let handle_id = format!("ws-{}", self.next_id);
        // A socket left over from an earlier run of the same operation is closed, not leaked.
        if let Some(old) = self
            .by_operation
            .insert(operation_id.to_string(), handle_id.clone())
        {
            self.abandon(&old);
        }
        self.sockets.insert(handle_id.clone(), socket);
        handle_id
    }

    /// Sends the request on the socket opened for this operation.
    pub fn publish(&mut self, operation_id: &str, text: &str) -> Result<(), String> {
        let socket = self
            .by_operation
            .get(operation_id)
            .and_then(|handle_id| self.sockets.get_mut(handle_id))
            .ok_or_else(|| format!("no WebSocket is open for operation '{operation_id}'"))?;
        socket.send_text(text)
    }

    /// Waits for the reply, then closes the socket, whether or not a reply came.
    pub fn complete(&mut self, handle_id: &str, timeout_ms: u64) -> Result<String, String> {
        let mut socket = self.take(handle_id)?;
        let reply = socket.read_text(timeout_ms);
        socket.close();
        reply
    }

    /// Closes a socket without reading from it, for when an earlier step failed.
    pub fn abandon(&mut self, handle_id: &str) {
        if let Ok(mut socket) = self.take(handle_id) {
            socket.close();
        }
    }

    fn take(&mut self, handle_id: &str) -> Result<S, String> {
        self.by_operation.retain(|_, handle| handle != handle_id);
        self.sockets
            .remove(handle_id)
            .ok_or_else(|| format!("no WebSocket is open for handle '{handle_id}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Log {
        sent: Vec<String>,
        closed: bool,
    }

    struct FakeSocket {
        log: Rc<RefCell<Log>>,
        reply: Result<String, String>,
    }

    fn fake(reply: Result<&str, &str>) -> (FakeSocket, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        let socket = FakeSocket {
            log: log.clone(),
            reply: reply.map(str::to_string).map_err(str::to_string),
        };
        (socket, log)
    }

    impl Socket for FakeSocket {
        fn send_text(&mut self, text: &str) -> Result<(), String> {
            self.log.borrow_mut().sent.push(text.to_string());
            Ok(())
        }
        fn read_text(&mut self, _timeout_ms: u64) -> Result<String, String> {
            self.reply.clone()
        }
        fn close(&mut self) {
            self.log.borrow_mut().closed = true;
        }
    }

    #[test]
    fn publish_uses_the_socket_opened_for_the_operation() {
        let mut c = Connections::default();
        let (socket, log) = fake(Ok("reply"));
        c.begin("op1", socket);
        c.publish("op1", "hi").unwrap();
        assert_eq!(log.borrow().sent, vec!["hi".to_string()]);
    }

    #[test]
    fn publish_without_begin_is_an_error() {
        let mut c: Connections<FakeSocket> = Connections::default();
        let e = c.publish("op1", "hi").unwrap_err();
        assert!(e.contains("op1"), "{e}");
    }

    #[test]
    fn complete_returns_reply_and_removes_connection() {
        let mut c = Connections::default();
        let (socket, log) = fake(Ok("reply"));
        let handle = c.begin("op1", socket);
        assert_eq!(c.complete(&handle, 100).unwrap(), "reply");
        assert!(log.borrow().closed);
        assert!(c.publish("op1", "again").is_err());
    }

    #[test]
    fn complete_removes_connection_on_error() {
        let mut c = Connections::default();
        let (socket, log) = fake(Err("timed out"));
        let handle = c.begin("op1", socket);
        assert_eq!(c.complete(&handle, 100).unwrap_err(), "timed out");
        assert!(log.borrow().closed);
        assert!(c.complete(&handle, 100).is_err());
    }

    #[test]
    fn abandon_closes_and_removes() {
        let mut c = Connections::default();
        let (socket, log) = fake(Ok("reply"));
        let handle = c.begin("op1", socket);
        c.abandon(&handle);
        assert!(log.borrow().closed);
        assert!(c.publish("op1", "x").is_err());
    }

    #[test]
    fn handles_are_unique() {
        let mut c = Connections::default();
        let a = c.begin("op1", fake(Ok("")).0);
        let b = c.begin("op2", fake(Ok("")).0);
        assert_ne!(a, b);
    }
}
