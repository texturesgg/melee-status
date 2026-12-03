use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{
    Descriptor, Error, EventMessage, HostInfo, MAX_LINE_BYTES, MatchState, Message, OnlineState, PROTOCOL_VERSION,
    ReplayState, SessionState, StatusTracker, Transport, decode_line, encode_line, is_loopback_address,
    validate_custom_name,
};

/// Maximum concurrent read-only observers permitted per [`StatusServer`].
pub const MAX_OBSERVERS: usize = 16;
/// Default loopback HTTP SSE port for the OBS Browser Source bridge (`17501`, inspired by OSC 7501).
pub const DEFAULT_OBS_SSE_PORT: u16 = 17501;

const PER_CLIENT_TX_CAP: usize = 64 * 1024;

/// Returns the platform-standard MEP-2 local runtime registry directory:
/// - Linux: `$XDG_RUNTIME_DIR/melee-status` (fallback: `<temp>/melee-status`)
/// - macOS: `$TMPDIR/melee-status`
/// - Windows: `%LOCALAPPDATA%\melee-status`
#[must_use]
pub fn registry_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(tmp) = std::env::var("TMPDIR")
            && !tmp.is_empty()
        {
            return PathBuf::from(tmp).join("melee-status");
        }
        std::env::temp_dir().join("melee-status")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join("melee-status");
        }
        let suffix = std::env::var("USER").unwrap_or_else(|_| "user".into());
        std::env::temp_dir().join(format!("melee-status-{suffix}"))
    }
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA")
            && !local.is_empty()
        {
            return PathBuf::from(local).join("melee-status");
        }
        std::env::temp_dir().join("melee-status")
    }
}

/// Discovers running MEP-2 host descriptors in the default platform [`registry_dir`].
///
/// Invalid, malformed, non-loopback, or stale descriptor files are skipped cleanly.
pub fn discover_instances() -> Result<Vec<Descriptor>, Error> {
    discover_instances_in(&registry_dir())
}

/// Discovers running MEP-2 host descriptors in a specific registry directory.
pub fn discover_instances_in(dir: &Path) -> Result<Vec<Descriptor>, Error> {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };

    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if bytes.len() > MAX_LINE_BYTES {
            continue;
        }
        let Ok(desc) = serde_json::from_slice::<Descriptor>(&bytes) else {
            continue;
        };
        if desc.validate().is_err() {
            continue;
        }
        found.push(desc);
    }
    found.sort_by_key(|d| (d.started_at_ms, d.pid));
    Ok(found)
}

enum Listener {
    #[cfg(unix)]
    Unix {
        listener: UnixListener,
        path: PathBuf,
    },
    Tcp {
        listener: TcpListener,
    },
}

enum ClientStream {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => s.read(buf),
            Self::Tcp(s) => s.read(buf),
        }
    }
}

impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => s.write(buf),
            Self::Tcp(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => s.flush(),
            Self::Tcp(s) => s.flush(),
        }
    }
}

struct ObserverConn {
    stream: ClientStream,
    tx: VecDeque<u8>,
}

impl ObserverConn {
    fn enqueue_line(&mut self, line: &str) -> bool {
        let needed = line.len() + 1;
        if self.tx.len() + needed > PER_CLIENT_TX_CAP {
            return false;
        }
        self.tx.extend(line.as_bytes());
        self.tx.push_back(b'\n');
        true
    }

    /// Drains any inbound bytes (strictly read-only: observers cannot send commands)
    /// and flushes queued outbound bytes without blocking. Returns `false` if the
    /// observer disconnected or errored.
    fn pump(&mut self) -> bool {
        let mut discard = [0u8; 512];
        loop {
            match self.stream.read(&mut discard) {
                Ok(0) => return false,
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }

        while !self.tx.is_empty() {
            let (front, _) = self.tx.as_slices();
            if front.is_empty() {
                self.tx.make_contiguous();
                continue;
            }
            match self.stream.write(front) {
                Ok(0) => return false,
                Ok(n) => {
                    self.tx.drain(..n);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }
        true
    }
}

/// Non-blocking, strictly read-only MEP-2 publisher server.
///
/// Publishes `<registry_dir>/<pid>.json`, listens on a Unix domain socket (`0600`)
/// on POSIX or loopback TCP (`127.0.0.1`) on Windows, caps observers at
/// [`MAX_OBSERVERS`], ignores all inbound bytes, and removes its descriptor and
/// socket cleanly on [`Drop`].
pub struct StatusServer {
    descriptor: Descriptor,
    descriptor_path: PathBuf,
    listener: Listener,
    tracker: StatusTracker,
    observers: Vec<ObserverConn>,
}

impl StatusServer {
    /// Starts a MEP-2 status server in the default platform [`registry_dir`].
    pub fn bind(host: HostInfo) -> Result<Self, Error> {
        Self::bind_in(&registry_dir(), host)
    }

    /// Starts a MEP-2 status server in a custom registry directory (useful for tests).
    pub fn bind_in(dir: &Path, host: HostInfo) -> Result<Self, Error> {
        ensure_private_dir(dir)?;
        let pid = std::process::id();
        let started_at_ms = now_unix_ms();
        let instance_id = format!("{pid}-{started_at_ms}");

        #[cfg(unix)]
        let (listener, transport) = {
            let sock_path = dir.join(format!("{pid}.sock"));
            let _ = fs::remove_file(&sock_path);
            let ul = UnixListener::bind(&sock_path).map_err(|e| Error::io(&sock_path, e))?;
            ul.set_nonblocking(true).map_err(|e| Error::io(&sock_path, e))?;
            let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
            let transport = Transport {
                unix: Some(sock_path.to_string_lossy().into_owned()),
                ..Transport::default()
            };
            (
                Listener::Unix {
                    listener: ul,
                    path: sock_path,
                },
                transport,
            )
        };

        #[cfg(not(unix))]
        let (listener, transport) = Self::bind_loopback_tcp()?;

        Self::finish_bind(dir, pid, started_at_ms, instance_id, host, listener, transport)
    }

    /// Starts a MEP-2 status server explicitly using loopback TCP (`127.0.0.1:0`)
    /// on any platform.
    pub fn bind_tcp_in(dir: &Path, host: HostInfo) -> Result<Self, Error> {
        ensure_private_dir(dir)?;
        let pid = std::process::id();
        let started_at_ms = now_unix_ms();
        let instance_id = format!("{pid}-{started_at_ms}");
        let (listener, transport) = Self::bind_loopback_tcp()?;
        Self::finish_bind(dir, pid, started_at_ms, instance_id, host, listener, transport)
    }

    fn bind_loopback_tcp() -> Result<(Listener, Transport), Error> {
        let tl = TcpListener::bind("127.0.0.1:0").map_err(Error::io_plain)?;
        tl.set_nonblocking(true).map_err(Error::io_plain)?;
        let addr = tl.local_addr().map_err(Error::io_plain)?;
        let transport = Transport {
            tcp: Some(addr.to_string()),
            ..Transport::default()
        };
        Ok((Listener::Tcp { listener: tl }, transport))
    }

    fn finish_bind(
        dir: &Path,
        pid: u32,
        started_at_ms: u64,
        instance_id: String,
        host: HostInfo,
        listener: Listener,
        transport: Transport,
    ) -> Result<Self, Error> {
        let descriptor = Descriptor {
            v: PROTOCOL_VERSION,
            instance_id: instance_id.clone(),
            pid,
            started_at_ms,
            host: host.clone(),
            transport,
        };
        descriptor.validate()?;

        let descriptor_path = dir.join(format!("{pid}.json"));
        let tmp_path = dir.join(format!("{pid}.json.tmp"));
        let mut json = serde_json::to_string_pretty(&descriptor)?;
        json.push('\n');
        fs::write(&tmp_path, json.as_bytes()).map_err(|e| Error::io(&tmp_path, e))?;
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp_path, &descriptor_path).map_err(|e| Error::io(&descriptor_path, e))?;

        Ok(Self {
            descriptor,
            descriptor_path,
            listener,
            tracker: StatusTracker::new(instance_id, pid, host),
            observers: Vec::new(),
        })
    }

    /// Returns the published registry [`Descriptor`].
    #[must_use]
    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    /// Returns the number of currently connected observers.
    #[must_use]
    pub fn observer_count(&self) -> usize {
        self.observers.len()
    }

    /// Accepts pending observers, sends initial sync to new connections, drains
    /// inbound bytes, flushes throttled updates, and pumps outbound buffers.
    ///
    /// Designed to be called once per frame with zero blocking.
    pub fn poll(&mut self, now_ms: u64) {
        self.accept_pending();
        let flushed = self.tracker.flush_throttled(now_ms);
        for msg in flushed {
            let _ = self.broadcast_message(&msg);
        }
        self.observers.retain_mut(ObserverConn::pump);
    }

    /// Updates `session` state and broadcasts immediately if changed.
    pub fn set_session(&mut self, next: SessionState) {
        if let Some(msg) = self.tracker.set_session(next) {
            let _ = self.broadcast_message(&msg);
        }
    }

    /// Updates `online` state and broadcasts if changed.
    pub fn set_online(&mut self, next: OnlineState) {
        if let Some(msg) = self.tracker.set_online(next) {
            let _ = self.broadcast_message(&msg);
        }
    }

    /// Updates `match` state with structural-immediate / continuous-throttled rules.
    pub fn set_match(&mut self, next: Option<MatchState>, now_ms: u64) {
        if let Some(msg) = self.tracker.set_match(next, now_ms) {
            let _ = self.broadcast_message(&msg);
        }
    }

    /// Updates `replay` state with structural-immediate / continuous-throttled rules.
    pub fn set_replay(&mut self, next: Option<ReplayState>, now_ms: u64) {
        if let Some(msg) = self.tracker.set_replay(next, now_ms) {
            let _ = self.broadcast_message(&msg);
        }
    }

    /// Broadcasts a one-shot [`EventMessage`] immediately to all connected observers.
    pub fn emit_event(&mut self, event: EventMessage) -> Result<(), Error> {
        self.broadcast_message(&Message::Event(event))
    }

    /// Updates or clears a namespaced `x.*` custom state topic (MEP-2 Section 5.7).
    ///
    /// Active custom topics are replayed to newly connecting observers alongside
    /// `session`, `online`, `match`, and `replay`. Passing `None` (or
    /// `Some(serde_json::Value::Null)`) removes the topic and broadcasts
    /// `"data": null` if it was previously active.
    pub fn set_custom_state(&mut self, topic: &str, data: Option<serde_json::Value>) -> Result<(), Error> {
        if let Some(msg) = self.tracker.set_custom_state(topic, data)? {
            self.broadcast_message(&msg)?;
        }
        Ok(())
    }

    /// Broadcasts a one-shot namespaced `x.*` custom event (MEP-2 Section 5.7)
    /// immediately to all connected observers.
    pub fn emit_custom_event(&mut self, event: &str, data: serde_json::Value) -> Result<(), Error> {
        validate_custom_name(event)?;
        self.broadcast_message(&Message::Event(EventMessage::Unknown {
            name: event.to_owned(),
            data,
        }))
    }

    fn broadcast_message(&mut self, msg: &Message) -> Result<(), Error> {
        let line = encode_line(msg)?;
        self.observers.retain_mut(|conn| {
            let _ = conn.enqueue_line(&line);
            conn.pump()
        });
        Ok(())
    }

    fn accept_pending(&mut self) {
        loop {
            let accepted = match &self.listener {
                #[cfg(unix)]
                Listener::Unix { listener, .. } => match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(true);
                        Some(ClientStream::Unix(stream))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
                    Err(_) => None,
                },
                Listener::Tcp { listener } => match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(true);
                        let _ = stream.set_nodelay(true);
                        Some(ClientStream::Tcp(stream))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
                    Err(_) => None,
                },
            };

            let Some(stream) = accepted else {
                break;
            };
            if self.observers.len() >= MAX_OBSERVERS {
                drop(stream);
                continue;
            }
            let mut conn = ObserverConn {
                stream,
                tx: VecDeque::new(),
            };
            if let Ok(lines) = self.tracker.initial_sync_lines() {
                for line in lines {
                    let _ = conn.enqueue_line(&line);
                }
            }
            if conn.pump() {
                self.observers.push(conn);
            }
        }
    }
}

impl Drop for StatusServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.descriptor_path);
        #[cfg(unix)]
        if let Listener::Unix { path, .. } = &self.listener {
            let _ = fs::remove_file(path);
        }
    }
}

/// Blocking MEP-2 subscriber client with bounded 16 KiB line reads.
pub struct StatusClient {
    reader: BufReader<ClientStream>,
}

impl StatusClient {
    /// Connects to a validated MEP-2 host [`Descriptor`].
    ///
    /// Rejects non-loopback `tcp` descriptors per MEP-2 Section 6.
    pub fn connect(descriptor: &Descriptor) -> Result<Self, Error> {
        descriptor.validate()?;

        #[cfg(unix)]
        if let Some(path) = &descriptor.transport.unix {
            let stream = UnixStream::connect(path).map_err(|e| Error::io(path, e))?;
            return Ok(Self {
                reader: BufReader::new(ClientStream::Unix(stream)),
            });
        }

        if let Some(addr) = &descriptor.transport.tcp {
            if !is_loopback_address(addr) {
                return Err(Error::NonLoopback(addr.clone()));
            }
            let stream = TcpStream::connect(addr).map_err(Error::io_plain)?;
            let _ = stream.set_nodelay(true);
            return Ok(Self {
                reader: BufReader::new(ClientStream::Tcp(stream)),
            });
        }

        Err(Error::NoSupportedTransport)
    }

    /// Sets an optional read timeout on the underlying stream.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), Error> {
        match self.reader.get_ref() {
            #[cfg(unix)]
            ClientStream::Unix(s) => s.set_read_timeout(timeout).map_err(Error::io_plain),
            ClientStream::Tcp(s) => s.set_read_timeout(timeout).map_err(Error::io_plain),
        }
    }

    /// Reads the next raw NDJSON line (without trailing `\r\n` / `\n`), enforcing
    /// the 16 KiB MEP-2 maximum line length before unbounded allocation.
    ///
    /// Returns `Ok(None)` on clean EOF.
    pub fn next_raw_line(&mut self) -> Result<Option<String>, Error> {
        let mut buf = Vec::new();
        let max_with_crlf = MAX_LINE_BYTES + 2;
        loop {
            let available = self.reader.fill_buf().map_err(Error::io_plain)?;
            if available.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                if buf.len() + pos > max_with_crlf {
                    self.reader.consume(take);
                    return Err(Error::LineTooLong { len: buf.len() + pos });
                }
                buf.extend_from_slice(&available[..pos]);
                self.reader.consume(take);
                break;
            }
            let n = available.len();
            if buf.len() + n > max_with_crlf {
                return Err(Error::LineTooLong { len: buf.len() + n });
            }
            buf.extend_from_slice(available);
            self.reader.consume(n);
        }

        while buf.last() == Some(&b'\r') {
            buf.pop();
        }
        if buf.len() > MAX_LINE_BYTES {
            return Err(Error::LineTooLong { len: buf.len() });
        }
        let line = String::from_utf8(buf).map_err(|e| Error::Protocol(format!("invalid UTF-8: {e}")))?;
        Ok(Some(line))
    }

    /// Reads and parses the next MEP-2 [`Message`], returning `Ok(None)` on EOF.
    pub fn next_message(&mut self) -> Result<Option<Message>, Error> {
        let Some(line) = self.next_raw_line()? else {
            return Ok(None);
        };
        Ok(Some(decode_line(&line)?))
    }
}

/// Runs a zero-dependency, loopback-only (`127.0.0.1:<port>`) HTTP Server-Sent Events
/// bridge for OBS Browser Sources:
/// - `GET /` (or `/overlay`) serves a built-in transparent HTML/CSS/JS scoreboard overlay.
/// - `GET /events` streams live MEP-2 NDJSON lines as `data: <json>\n\n` with
///   `Access-Control-Allow-Origin: *`.
///
/// Automatically connects to the first reachable MEP-2 host in `dir` (or
/// [`registry_dir`] when `dir` is `None`) and reconnects if the host restarts.
pub fn run_obs_sse_bridge(port: u16, dir: Option<&Path>) -> Result<(), Error> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(Error::io_plain)?;
    let reg = dir.map(Path::to_path_buf).unwrap_or_else(registry_dir);

    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else {
            continue;
        };
        let reg_clone = reg.clone();
        std::thread::spawn(move || {
            let _ = handle_sse_client(&mut stream, &reg_clone);
        });
    }
    Ok(())
}

fn handle_sse_client(stream: &mut TcpStream, reg_dir: &Path) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut req = [0u8; 1024];
    let n = stream.read(&mut req)?;
    let first_line = std::str::from_utf8(&req[..n])
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("");
    let raw_target = first_line.split_whitespace().nth(1).unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/");

    if path != "/events" {
        let body = include_str!("../examples/obs-overlay.html");
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes())?;
        return Ok(());
    }

    let headers = "HTTP/1.1 200 OK\r\n\
                   Content-Type: text/event-stream\r\n\
                   Cache-Control: no-cache\r\n\
                   Connection: keep-alive\r\n\
                   Access-Control-Allow-Origin: *\r\n\r\n";
    stream.write_all(headers.as_bytes())?;
    stream.flush()?;

    loop {
        let client = discover_instances_in(reg_dir)
            .ok()
            .into_iter()
            .flatten()
            .find_map(|d| StatusClient::connect(&d).ok());

        let Some(mut client) = client else {
            stream.write_all(b": waiting for melee-status host\n\n")?;
            stream.flush()?;
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };

        while let Ok(Some(line)) = client.next_raw_line() {
            stream.write_all(b"data: ")?;
            stream.write_all(line.as_bytes())?;
            stream.write_all(b"\n\n")?;
            stream.flush()?;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), Error> {
    fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    #[cfg(unix)]
    {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| Error::io(dir, e))?;
    }
    Ok(())
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
