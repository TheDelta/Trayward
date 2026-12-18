//! A TLS server's connection, the same on every system that has one: a TCP stream whose
//! reads wait in turns and end at a deadline ([`Polled`]), under the system's TLS
//! ([`Session`]: SChannel's on Windows, OpenSSL's on Linux), as [`ServerStream`].

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Instant;

/// A TCP stream whose reads that run out of time say `WouldBlock`, and from its deadline
/// on read nothing more. The deadline holds also in the middle of a TLS record, where the
/// system's TLS reads on by itself while bytes come: a client that sends one now and then
/// would otherwise keep it reading.
pub struct Polled {
    pub tcp: TcpStream,
    pub until: Option<Instant>,
}

impl Read for Polled {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.until.is_some_and(|until| Instant::now() >= until) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.tcp.read(out).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut => io::ErrorKind::WouldBlock.into(),
            _ => e,
        })
    }
}

impl Write for Polled {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.tcp.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// The system's TLS over a [`Polled`] stream, once the handshake is made.
pub trait Session: Read + Write {
    /// The stream under it.
    fn polled(&mut self) -> &mut Polled;

    /// Ends it the TLS way (a close notification).
    fn close(&mut self);
}

/// The server's side of a TLS connection. Its reads wait at most the socket's read time
/// limit, then say `WouldBlock` (what was read so far is kept): the caller looks at the time
/// and whether to stop, and reads on. (On Windows, a socket shut down from another thread
/// doesn't wake a read waiting on it: the reading thread has to look.) Past its deadline
/// ([`ServerStream::set_deadline`]) a read says `WouldBlock` at once. Each system makes it
/// with its own `accept`.
pub struct ServerStream<S>(pub(super) S);

impl<S: Session> ServerStream<S> {
    /// From `until` on, reads get nothing more: they say `WouldBlock` at once.
    pub fn set_deadline(&mut self, until: Instant) {
        self.0.polled().until = Some(until);
    }

    /// Ends the connection the TLS way (a close notification), before it closes.
    pub fn close(&mut self) {
        self.0.close();
    }
}

impl<S: Session> Read for ServerStream<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}

impl<S: Session> Write for ServerStream<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
