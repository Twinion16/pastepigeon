use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};

use serde::de::DeserializeOwned;
use serde::Serialize;
use snow::TransportState;

use crate::crypto::Established;
use crate::identity::device_id_from_public;
use crate::protocol::{read_frame, write_frame, MAX_FRAME_BYTES, MAX_MESSAGE_BYTES};
use crate::{Error, Result};

/// An encrypted, framed, ordered session with a remote device.
///
/// Each frame is one Noise transport message (ChaCha20-Poly1305). Noise
/// transport nonces make replayed or reordered frames fail authentication, so
/// no application-level replay window is required for v1.
pub struct Session {
    stream: TcpStream,
    transport: TransportState,
    remote_static: [u8; 32],
    sas: String,
    nonblocking: bool,
}

impl Session {
    pub(crate) fn new(stream: TcpStream, established: Established) -> Self {
        Self {
            stream,
            transport: established.transport,
            remote_static: established.remote_static,
            sas: established.sas,
            nonblocking: false,
        }
    }

    pub fn remote_static(&self) -> [u8; 32] {
        self.remote_static
    }

    pub fn remote_device_id(&self) -> String {
        device_id_from_public(&self.remote_static)
    }

    /// Six-digit short authentication string derived from the handshake.
    pub fn sas(&self) -> &str {
        &self.sas
    }

    pub fn peer_addr(&self) -> Result<SocketAddr> {
        Ok(self.stream.peer_addr()?)
    }

    pub fn set_nonblocking(&mut self, nonblocking: bool) -> Result<()> {
        self.stream.set_nonblocking(nonblocking)?;
        self.nonblocking = nonblocking;
        Ok(())
    }

    /// Bound blocking reads (used during handshake/admission, cleared once a
    /// session is live). Pass `None` to block indefinitely.
    pub fn set_read_timeout(&self, timeout: Option<std::time::Duration>) -> Result<()> {
        self.stream.set_read_timeout(timeout)?;
        Ok(())
    }

    pub fn set_write_timeout(&self, timeout: Option<std::time::Duration>) -> Result<()> {
        self.stream.set_write_timeout(timeout)?;
        Ok(())
    }

    pub fn shutdown(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    pub fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        let plaintext = serde_json::to_vec(message)?;
        if plaintext.len() > MAX_MESSAGE_BYTES {
            return Err(Error::TooLarge(plaintext.len(), MAX_MESSAGE_BYTES));
        }
        let mut ciphertext = vec![0u8; plaintext.len() + 64];
        let n = self.transport.write_message(&plaintext, &mut ciphertext)?;
        if self.nonblocking {
            // `try_recv` switches the socket into non-blocking mode for reads.
            // A full kernel send buffer would otherwise fail a send with
            // `WouldBlock` and tear down a healthy session, so writes briefly
            // switch the socket back to blocking mode.
            self.stream.set_nonblocking(false)?;
            let _ = self
                .stream
                .set_write_timeout(Some(std::time::Duration::from_secs(10)));
            let result = write_frame(&mut self.stream, &ciphertext[..n]);
            let restored = self.stream.set_nonblocking(true);
            result?;
            restored?;
            return Ok(());
        }
        write_frame(&mut self.stream, &ciphertext[..n])
    }

    /// Blocking receive. The stream must be in blocking mode.
    pub fn recv<T: DeserializeOwned>(&mut self) -> Result<T> {
        if self.nonblocking {
            self.stream.set_nonblocking(false)?;
            self.nonblocking = false;
            let result = self.recv_inner::<T>();
            self.stream.set_nonblocking(true)?;
            self.nonblocking = true;
            return result;
        }
        self.recv_inner()
    }

    fn recv_inner<T: DeserializeOwned>(&mut self) -> Result<T> {
        let frame = read_frame(&mut self.stream, MAX_FRAME_BYTES)?;
        let mut plaintext = vec![0u8; frame.len()];
        let n = self.transport.read_message(&frame, &mut plaintext)?;
        let message = serde_json::from_slice(&plaintext[..n])?;
        Ok(message)
    }

    /// Non-blocking poll for a single message. The stream must be in
    /// non-blocking mode. Returns `Ok(None)` when no complete frame has arrived
    /// yet and `Err(Error::Disconnected)` when the peer closed the connection.
    ///
    /// Once the first byte of a frame is readable, the remainder of the frame
    /// is read to completion in blocking mode so stream state is never lost.
    pub fn try_recv<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        if !self.nonblocking {
            self.stream.set_nonblocking(true)?;
            self.nonblocking = true;
        }
        let mut probe = [0u8; 1];
        match self.stream.peek(&mut probe) {
            Ok(0) => Err(Error::Disconnected),
            Ok(_) => {
                self.stream.set_nonblocking(false)?;
                let result = self.recv_inner::<T>();
                let restored = self.stream.set_nonblocking(true);
                if let Err(e) = restored {
                    return Err(Error::Io(e));
                }
                result.map(Some)
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e)
                if e.kind() == std::io::ErrorKind::ConnectionReset
                    || e.kind() == std::io::ErrorKind::ConnectionAborted
                    || e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                Err(Error::Disconnected)
            }
            Err(e) => Err(Error::Io(e)),
        }
    }
}

#[allow(dead_code)]
fn _assert_read_write_bounds<T: Read + Write>() {}
