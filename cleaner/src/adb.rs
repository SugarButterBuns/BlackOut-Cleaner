//! A small ADB client that talks straight to adbd over TCP, without the `adb` program.
//!
//! On the TV, this app connects to its own adbd at `127.0.0.1:5555` (open while
//! "Network debugging" is on). adbd runs commands as the `shell` user, which may
//! uninstall apps for the user, change secure settings and grant permissions: the
//! things a normal app can't do. The same code also runs on a PC for testing.
//!
//! Protocol (AOSP `packages/modules/adb/protocol.txt`): every message is a 24-byte
//! little-endian header `command, arg0, arg1, data_length, data_check, magic`
//! followed by `data_length` bytes. `magic` is `command ^ 0xffffffff`.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

use crate::adbkey::AdbKey;

const A_CNXN: u32 = 0x4e58_4e43;
const A_AUTH: u32 = 0x4854_5541;
const A_OPEN: u32 = 0x4e45_504f;
const A_OKAY: u32 = 0x5941_4b4f;
const A_CLSE: u32 = 0x4553_4c43;
const A_WRTE: u32 = 0x4554_5257;
const A_STLS: u32 = 0x534c_5453;

const A_VERSION: u32 = 0x0100_0001;
const MAX_PAYLOAD: u32 = 256 * 1024;

const AUTH_TOKEN: u32 = 1;
const AUTH_SIGNATURE: u32 = 2;
const AUTH_RSAPUBLICKEY: u32 = 3;

/// How long we wait for the user to answer "Allow USB debugging?" on the TV.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long one command may run. `dumpsys package` on a slow TV takes a few seconds.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(90);

struct Message {
    command: u32,
    arg0: u32,
    arg1: u32,
    data: Vec<u8>,
}

pub struct AdbConnection {
    stream: TcpStream,
    /// Largest payload adbd accepts in one message, from its CNXN reply.
    max_payload: usize,
    next_local_id: u32,
    pub device_banner: String,
}

/// What happened while connecting, reported so the UI can tell the user what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectStage {
    /// adbd rejected our signature: it doesn't know the key yet, so the TV now shows
    /// "Allow USB debugging?".
    WaitingForApproval,
}

impl AdbConnection {
    /// Connects and logs in. `on_stage` is called when the user must act on the TV.
    pub fn connect(
        addr: &str,
        key: &AdbKey,
        key_name: &str,
        on_stage: &mut dyn FnMut(ConnectStage),
    ) -> Result<Self> {
        let sock: SocketAddr = addr
            .to_socket_addrs()
            .with_context(|| format!("bad address {addr}"))?
            .next()
            .ok_or_else(|| anyhow!("bad address {addr}"))?;
        let stream = TcpStream::connect_timeout(&sock, Duration::from_secs(4))
            .with_context(|| format!("nothing is listening on {addr}"))?;
        stream.set_nodelay(true).ok();
        // A frozen adbd that keeps the socket open must not block a write forever: the
        // app is busy (every button ignored) until the command ends.
        stream.set_write_timeout(Some(Duration::from_secs(30))).ok();

        let mut conn = Self {
            stream,
            max_payload: 4096,
            next_local_id: 1,
            device_banner: String::new(),
        };
        conn.send(A_CNXN, A_VERSION, MAX_PAYLOAD, b"host::blackout-cleaner\0")?;

        let mut sent_signature = false;
        let mut sent_public_key = false;
        loop {
            let timeout = if sent_public_key { PROMPT_TIMEOUT } else { Duration::from_secs(10) };
            let msg = conn.recv(timeout).map_err(|e| {
                if sent_public_key {
                    anyhow!("the TV didn't allow the connection in time ({e})")
                } else {
                    e
                }
            })?;
            match msg.command {
                A_CNXN => {
                    conn.max_payload = (msg.arg1 as usize).clamp(4096, MAX_PAYLOAD as usize);
                    conn.device_banner = String::from_utf8_lossy(&msg.data)
                        .trim_end_matches('\0')
                        .to_string();
                    return Ok(conn);
                }
                A_AUTH if msg.arg0 == AUTH_TOKEN => {
                    if !sent_signature {
                        // Try the key the TV may already trust.
                        let sig = key.sign_token(&msg.data)?;
                        conn.send(A_AUTH, AUTH_SIGNATURE, 0, &sig)?;
                        sent_signature = true;
                    } else if !sent_public_key {
                        // Not trusted yet: offer the public key, which shows the prompt.
                        conn.send(A_AUTH, AUTH_RSAPUBLICKEY, 0, &key.public_key_message(key_name))?;
                        sent_public_key = true;
                        on_stage(ConnectStage::WaitingForApproval);
                    } else {
                        bail!("the TV refused the connection");
                    }
                }
                A_STLS => bail!(
                    "this TV wants a TLS (Wireless debugging) connection. \
                     Turn on Network debugging instead, or run `adb tcpip 5555` once from a PC"
                ),
                other => log::debug!("ignoring {other:#x} during login"),
            }
        }
    }

    /// Runs a shell command and returns its output (stdout and stderr mixed).
    pub fn shell(&mut self, command: &str) -> Result<String> {
        let out = self.run_service(&format!("shell:{command}"), None)?;
        Ok(String::from_utf8_lossy(&out).replace("\r\n", "\n"))
    }

    /// Installs an APK by streaming it to `cmd package install`, like `adb install` does.
    /// Nothing is written to shared storage on the way.
    pub fn install_apk(&mut self, apk: &[u8]) -> Result<String> {
        let service = format!("exec:cmd package install -r -S {}", apk.len());
        let out = self.run_service(&service, Some(apk))?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Opens a stream to `service`, optionally writes `input` to it, and collects
    /// everything it sends back until it closes.
    fn run_service(&mut self, service: &str, input: Option<&[u8]>) -> Result<Vec<u8>> {
        let local = self.next_local_id;
        self.next_local_id = self.next_local_id.wrapping_add(1).max(1);
        let mut name = service.as_bytes().to_vec();
        name.push(0);
        self.send(A_OPEN, local, 0, &name)?;

        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let remote = loop {
            let msg = self.recv_until(deadline)?;
            match msg.command {
                A_OKAY if msg.arg1 == local => break msg.arg0,
                A_CLSE if msg.arg1 == local => bail!("the TV refused to run `{service}`"),
                _ => {} // stale message from an earlier stream
            }
        };

        let mut output = Vec::new();
        if let Some(input) = input {
            // Flow control: after each WRTE, wait for adbd's OKAY before sending more.
            for chunk in input.chunks(self.max_payload) {
                self.send(A_WRTE, local, remote, chunk)?;
                loop {
                    let msg = self.recv_until(deadline)?;
                    match msg.command {
                        A_OKAY if msg.arg1 == local => break,
                        A_WRTE if msg.arg1 == local => {
                            output.extend_from_slice(&msg.data);
                            self.send(A_OKAY, local, remote, &[])?;
                        }
                        A_CLSE if msg.arg1 == local => {
                            bail!("the TV stopped the transfer: {}", String::from_utf8_lossy(&output))
                        }
                        _ => {}
                    }
                }
            }
        }

        loop {
            let msg = self.recv_until(deadline)?;
            if msg.arg1 != local {
                continue;
            }
            match msg.command {
                A_WRTE => {
                    output.extend_from_slice(&msg.data);
                    self.send(A_OKAY, local, remote, &[])?;
                }
                A_CLSE => {
                    self.send(A_CLSE, local, remote, &[])?;
                    return Ok(output);
                }
                _ => {}
            }
        }
    }

    fn send(&mut self, command: u32, arg0: u32, arg1: u32, data: &[u8]) -> Result<()> {
        let check: u32 = data.iter().map(|b| u32::from(*b)).fold(0, u32::wrapping_add);
        let mut buf = Vec::with_capacity(24 + data.len());
        for v in [command, arg0, arg1, data.len() as u32, check, command ^ 0xffff_ffff] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(data);
        self.stream.write_all(&buf).context("lost the connection to the TV")
    }

    fn recv_until(&mut self, deadline: Instant) -> Result<Message> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // An I/O error, so the worker drops the connection: the stream we gave up on
            // is still open on adbd, and anything it sends later would be out of step.
            return Err(io::Error::new(ErrorKind::TimedOut, "the TV took too long to answer").into());
        }
        self.recv(left)
    }

    fn recv(&mut self, timeout: Duration) -> Result<Message> {
        self.stream.set_read_timeout(Some(timeout)).ok();
        let mut header = [0u8; 24];
        self.stream
            .read_exact(&mut header)
            .context("no answer from the TV")?;
        let field = |i: usize| u32::from_le_bytes(header[i * 4..i * 4 + 4].try_into().unwrap());
        let (command, arg0, arg1, len, magic) = (field(0), field(1), field(2), field(3), field(5));
        // Either would leave us out of step with adbd, so both are I/O errors too.
        if magic != command ^ 0xffff_ffff {
            return Err(io::Error::new(ErrorKind::InvalidData, "garbled message from the TV").into());
        }
        // adbd never sends more than the payload size we offered in CNXN.
        if len > MAX_PAYLOAD {
            return Err(io::Error::new(ErrorKind::InvalidData, "message from the TV is too large").into());
        }
        let mut data = vec![0u8; len as usize];
        self.stream
            .read_exact(&mut data)
            .context("connection to the TV dropped mid-message")?;
        Ok(Message { command, arg0, arg1, data })
    }
}
