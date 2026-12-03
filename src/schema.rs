use std::net::{IpAddr, SocketAddr};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Error, character_slug, stage_info};

/// Current MEP-2 protocol major version (`1`).
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum NDJSON line length in bytes, excluding trailing `\n` (16 KiB).
pub const MAX_LINE_BYTES: usize = 16 * 1024;
/// Maximum byte length of a custom `x.*` topic or event name (MEP-2 Section 5.7).
pub const MAX_CUSTOM_NAME_BYTES: usize = 128;
/// Environment variable for secondary launcher-initiated loopback push.
pub const PUSH_ENV_VAR: &str = "MELEE_STATUS_PUSH";

/// Validates a MEP-2 Section 5.7 custom extension topic or event name (`x.*`).
///
/// Names must start with `"x."`, have a non-empty suffix (`3..=128` bytes),
/// and consist strictly of printable non-whitespace ASCII (`0x21..=0x7E`).
/// This guarantees custom calls can never spoof core MEP-2 topics or events.
pub fn validate_custom_name(name: &str) -> Result<(), Error> {
    if name.len() <= 2 || name.len() > MAX_CUSTOM_NAME_BYTES {
        return Err(Error::Protocol(format!(
            "MEP-2 custom name `{name}` must be 3..={MAX_CUSTOM_NAME_BYTES} bytes starting with `x.`"
        )));
    }
    if !name.starts_with("x.") {
        return Err(Error::Protocol(format!(
            "MEP-2 custom name `{name}` must start with `x.`"
        )));
    }
    if !name.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
        return Err(Error::Protocol(format!(
            "MEP-2 custom name `{name}` must contain only printable non-whitespace ASCII"
        )));
    }
    Ok(())
}

/// Host identity reported in registry descriptors and `hello` messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    /// Client/host name (e.g. `"example-host"`).
    pub name: String,
    /// Client/host version string (e.g. `"1.0.0"`).
    pub version: String,
}

/// Transport endpoints advertised in a local registry descriptor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transport {
    /// POSIX Unix domain stream socket path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix: Option<String>,
    /// Loopback-only TCP address (`"127.0.0.1:<port>"` or `"[::1]:<port>"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp: Option<String>,
    /// Optional Windows named pipe path (`\\.\pipe\melee-status-<pid>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipe: Option<String>,
    /// Optional loopback-only HTTP Server-Sent Events URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_sse: Option<String>,
    /// Optional loopback-only WebSocket URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws: Option<String>,
}

impl Transport {
    /// Validates that at least one core transport is present and that any TCP,
    /// HTTP SSE, or WebSocket endpoint is strictly loopback.
    pub fn validate(&self) -> Result<(), Error> {
        if self.unix.is_none() && self.tcp.is_none() && self.pipe.is_none() {
            return Err(Error::NoSupportedTransport);
        }
        if let Some(addr) = &self.tcp
            && !is_loopback_address(addr)
        {
            return Err(Error::NonLoopback(addr.clone()));
        }
        if let Some(url) = &self.http_sse
            && !is_loopback_url(url)
        {
            return Err(Error::NonLoopback(url.clone()));
        }
        if let Some(url) = &self.ws
            && !is_loopback_url(url)
        {
            return Err(Error::NonLoopback(url.clone()));
        }
        Ok(())
    }
}

/// Local runtime registry descriptor written to `<registry_dir>/<pid>.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Descriptor {
    /// Protocol major version (MUST be `1`).
    pub v: u32,
    /// Unique identifier for this running host instance.
    pub instance_id: String,
    /// Host OS process ID.
    pub pid: u32,
    /// Host startup time in Unix epoch milliseconds.
    pub started_at_ms: u64,
    /// Host name and version.
    pub host: HostInfo,
    /// Transport endpoints observers may connect to.
    pub transport: Transport,
}

impl Descriptor {
    /// Validates protocol version, required fields, and local-only transport bounds.
    pub fn validate(&self) -> Result<(), Error> {
        if self.v != PROTOCOL_VERSION {
            return Err(Error::Protocol(format!(
                "unsupported MEP-2 version {} (expected {PROTOCOL_VERSION})",
                self.v
            )));
        }
        if self.instance_id.trim().is_empty() {
            return Err(Error::Protocol("descriptor `instance_id` must not be empty".into()));
        }
        if self.host.name.trim().is_empty() {
            return Err(Error::Protocol("descriptor `host.name` must not be empty".into()));
        }
        self.transport.validate()
    }
}

/// Parsed `MELEE_STATUS_PUSH=127.0.0.1:<port>:<token>` launcher target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    /// Loopback TCP socket address (`127.0.0.1:<port>`).
    pub addr: SocketAddr,
    /// Non-empty bearer token to include in the outbound `hello` message.
    pub token: String,
}

/// Parses and validates a `MELEE_STATUS_PUSH` value (`127.0.0.1:<port>:<token>`).
///
/// Rejects non-loopback hosts, invalid ports, and empty tokens.
pub fn parse_push_env(raw: &str) -> Result<PushTarget, Error> {
    let trimmed = raw.trim();
    let Some((host_port, token)) = trimmed.rsplit_once(':') else {
        return Err(Error::Protocol(
            "MELEE_STATUS_PUSH must be `<loopback>:<port>:<token>`".into(),
        ));
    };
    if token.is_empty() || token.chars().any(char::is_control) {
        return Err(Error::Protocol("MELEE_STATUS_PUSH token must be non-empty".into()));
    }
    if !is_loopback_address(host_port) {
        return Err(Error::NonLoopback(host_port.to_owned()));
    }
    let addr: SocketAddr = host_port
        .parse()
        .map_err(|e| Error::Protocol(format!("invalid MELEE_STATUS_PUSH address `{host_port}`: {e}")))?;
    if addr.port() == 0 {
        return Err(Error::Protocol("MELEE_STATUS_PUSH port must be non-zero".into()));
    }
    Ok(PushTarget {
        addr,
        token: token.to_owned(),
    })
}

/// Returns `true` if `addr` is a valid `SocketAddr` on a loopback IP (`127.0.0.0/8` or `::1`)
/// with a non-zero port.
#[must_use]
pub fn is_loopback_address(addr: &str) -> bool {
    addr.parse::<SocketAddr>()
        .is_ok_and(|sa| sa.port() != 0 && sa.ip().is_loopback())
}

fn is_loopback_url(url: &str) -> bool {
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("ws://"));
    let Some(rest) = rest else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if is_loopback_address(authority) {
        return true;
    }
    if let Some((host, port_s)) = authority.rsplit_once(':')
        && port_s.parse::<u16>().is_ok_and(|p| p != 0)
    {
        return host.eq_ignore_ascii_case("localhost")
            || host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
    }
    false
}

/// Initial handshake sent once per connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Protocol major version (MUST be `1`).
    pub v: u32,
    /// Unique identifier for this running host instance.
    pub instance_id: String,
    /// Host OS process ID.
    pub pid: u32,
    /// Host name and version.
    pub host: HostInfo,
    /// Supported topics / features (e.g. `["session", "online", "match", "replay", "events"]`).
    #[serde(default)]
    pub caps: Vec<String>,
    /// Optional bearer token (included ONLY on `MELEE_STATUS_PUSH` outbound connections).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// Session-level host activity snapshot (`topic == "session"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    /// High-level activity (`"idle"`, `"menu"`, `"match"`, `"training"`, `"replay"`, ...).
    pub activity: String,
    /// Optional ruleset or mod-set label.
    #[serde(default)]
    pub profile: Option<String>,
    /// Active replay file path when `activity == "replay"`, else `None`.
    #[serde(default)]
    pub replay_path: Option<String>,
}

/// Public lobby/room metadata (`lobby` field in [`OnlineState`]).
///
/// Private join codes, invite links, and sign-in tokens are intentionally
/// excluded from MEP-2 (join mechanisms vary by port and exposing them on
/// observer streams risks accidental stream sniping).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LobbyInfo {
    /// Display name of the lobby host.
    #[serde(default)]
    pub host: String,
    /// Players currently in the lobby.
    #[serde(default)]
    pub players: Vec<String>,
    /// Maximum players supported by the lobby.
    #[serde(default)]
    pub max: u16,
}

/// Online matchmaking/lobby status snapshot (`topic == "online"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineState {
    /// High-level online state (`"idle"`, `"connecting"`, `"searching"`, `"matched"`,
    /// `"lobby_waiting"`, `"lobby_playing"`, `"ended"`, ...).
    pub state: String,
    /// Optional queue label (e.g. `"Unranked"`, `"Ranked"`).
    #[serde(default)]
    pub queue: Option<String>,
    /// Elapsed matchmaking search duration in milliseconds, if searching.
    #[serde(default)]
    pub search_ms: Option<u64>,
    /// Connected opponent/match player names.
    #[serde(default)]
    pub players: Vec<String>,
    /// Active lobby metadata, if in a lobby.
    #[serde(default)]
    pub lobby: Option<LobbyInfo>,
    /// Optional human-readable disconnect/failure reason.
    #[serde(default)]
    pub reason: Option<String>,
}

impl OnlineState {
    /// Returns an idle online state.
    #[must_use]
    pub fn idle() -> Self {
        Self {
            state: "idle".into(),
            queue: None,
            search_ms: None,
            players: Vec::new(),
            lobby: None,
            reason: None,
        }
    }
}

/// Canonical stage identifier paired with a stable lowercase slug and optional name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRef {
    /// Canonical Melee stage ID (`stkind`).
    pub id: u16,
    /// Stable lowercase slug (e.g. `"battlefield"`).
    pub slug: String,
    /// Optional human-readable display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl StageRef {
    /// Constructs a [`StageRef`] from a canonical Melee `stkind`, filling in the
    /// standard slug and name when known.
    #[must_use]
    pub fn from_id(id: u16) -> Self {
        match stage_info(id) {
            Some((slug, name)) => Self {
                id,
                slug: slug.into(),
                name: Some(name.into()),
            },
            None => Self {
                id,
                slug: format!("stage-{id}"),
                name: None,
            },
        }
    }
}

/// Canonical external CSS character ID (`CKIND_*`, matching `.slp`) paired with a slug.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterRef {
    /// Canonical Melee external CSS character ID (`CKIND_*`).
    pub id: u16,
    /// Stable lowercase slug (e.g. `"fox"`, `"falco"`).
    pub slug: String,
}

impl CharacterRef {
    /// Constructs a [`CharacterRef`] from a canonical Melee external CSS `ckind`.
    #[must_use]
    pub fn from_id(id: u16) -> Self {
        let slug = character_slug(id)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("character-{id}"));
        Self { id, slug }
    }
}

/// Kind of player occupying a port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerKind {
    /// Human-controlled player.
    Human,
    /// CPU-controlled player.
    Cpu,
    /// Attract/demo-controlled player.
    Demo,
}

/// Per-port fighter snapshot inside [`MatchState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerState {
    /// 1-based port number (`1..=4`, extensible for >4 players).
    pub port: u8,
    /// Controller kind (`human`, `cpu`, `demo`).
    pub kind: PlayerKind,
    /// Selected character ID + slug.
    pub character: CharacterRef,
    /// Costume color index.
    pub costume: u8,
    /// Remaining stocks (0 when eliminated).
    pub stocks: u16,
    /// Current damage percentage (integer).
    pub percent: u16,
    /// Team index (0..3 in teams mode).
    pub team: u8,
    /// Optional in-game nametag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Optional connect code (e.g. `"FOX#001"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_code: Option<String>,
}

/// Active match/training/replay gameplay snapshot (`topic == "match"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchState {
    /// Active stage ID, slug, and optional display name.
    pub stage: StageRef,
    /// Match ruleset kind (`"stock"`, `"time"`, `"coin"`, ...).
    pub match_kind: String,
    /// Remaining or elapsed match timer in whole seconds, or `None` when untimed.
    #[serde(default)]
    pub timer_secs: Option<u32>,
    /// Configured time limit in seconds (`None` or `Some(0)` when untimed).
    #[serde(default)]
    pub time_limit_secs: Option<u32>,
    /// Whether team battle is enabled.
    pub teams: bool,
    /// Whether the game is currently paused.
    pub paused: bool,
    /// Optional current match frame counter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<i32>,
    /// Active players in port order.
    pub players: Vec<PlayerState>,
}

impl MatchState {
    /// Returns `true` if every structural field matches (everything except
    /// continuous numeric counters: `timer_secs`, `frame`, and `players[*].percent`).
    #[must_use]
    pub fn structural_eq(&self, other: &Self) -> bool {
        self.stage == other.stage
            && self.match_kind == other.match_kind
            && self.time_limit_secs == other.time_limit_secs
            && self.teams == other.teams
            && self.paused == other.paused
            && self.players.len() == other.players.len()
            && self.players.iter().zip(&other.players).all(|(a, b)| {
                a.port == b.port
                    && a.kind == b.kind
                    && a.character == b.character
                    && a.costume == b.costume
                    && a.stocks == b.stocks
                    && a.team == b.team
                    && a.tag == b.tag
                    && a.connect_code == b.connect_code
            })
    }
}

/// Active replay playback snapshot (`topic == "replay"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayState {
    /// Path to the replay file being played.
    pub path: String,
    /// Current playback frame.
    pub frame: i32,
    /// Total frames in the replay, if known.
    #[serde(default)]
    pub total_frames: Option<u32>,
    /// Whether playback is currently paused.
    pub paused: bool,
    /// Whether live player takeover is currently active.
    #[serde(default)]
    pub takeover: bool,
}

impl ReplayState {
    /// Returns `true` if structural fields (`path`, `total_frames`, `paused`, `takeover`) match.
    #[must_use]
    pub fn structural_eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.total_frames == other.total_frames
            && self.paused == other.paused
            && self.takeover == other.takeover
    }
}

/// Reason a match ended in [`MatchEndedEvent`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchEndReason {
    /// A player or team ran out of stocks.
    Stocks,
    /// Match timer expired.
    Time,
    /// L+R+A+Start / manual quit.
    Lras,
    /// Online peer disconnected.
    Disconnect,
    /// Unknown or unclassified end reason.
    #[serde(other)]
    Unknown,
}

/// Payload for one-shot `match_ended` events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchEndedEvent {
    /// Final match snapshot, if available.
    #[serde(default)]
    pub match_state: Option<MatchState>,
    /// 1-based winning port numbers (empty on draw/no-contest).
    #[serde(default)]
    pub winners: Vec<u8>,
    /// Why the match ended.
    pub end_reason: MatchEndReason,
}

/// Payload for one-shot `replay_saved` events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaySavedEvent {
    /// Filesystem path of the newly saved replay file.
    pub path: String,
}

/// State-topic update (`type == "state"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateMessage {
    /// `topic == "session"`.
    Session(SessionState),
    /// `topic == "online"`.
    Online(OnlineState),
    /// `topic == "match"` (`None` when no match is active).
    Match(Option<MatchState>),
    /// `topic == "replay"` (`None` outside replay playback).
    Replay(Option<ReplayState>),
    /// Unrecognized topic preserved for forward compatibility.
    Unknown {
        /// Topic string as sent on the wire.
        topic: String,
        /// Raw JSON `data` value.
        data: Value,
    },
}

/// One-shot event (`type == "event"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventMessage {
    /// `name == "match_ended"`.
    MatchEnded(MatchEndedEvent),
    /// `name == "replay_saved"`.
    ReplaySaved(ReplaySavedEvent),
    /// `name == "restarting"`.
    Restarting,
    /// Unrecognized event name preserved for forward compatibility.
    Unknown {
        /// Event name as sent on the wire.
        name: String,
        /// Raw JSON `data` value.
        data: Value,
    },
}

/// One MEP-2 NDJSON wire message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Initial handshake (`type == "hello"`).
    Hello(Hello),
    /// Incremental or initial state snapshot (`type == "state"`).
    State(StateMessage),
    /// One-shot lifecycle event (`type == "event"`).
    Event(EventMessage),
    /// Unrecognized message `type` preserved for forward compatibility.
    Unknown {
        /// Message `type` string as sent on the wire.
        msg_type: String,
        /// Raw JSON object value.
        raw: Value,
    },
}

/// Encodes one MEP-2 [`Message`] into a compact UTF-8 NDJSON line (WITHOUT
/// trailing `\n`), enforcing the 16 KiB MEP-2 line limit.
pub fn encode_line(msg: &Message) -> Result<String, Error> {
    let val = message_to_value(msg)?;
    let line = serde_json::to_string(&val)?;
    if line.len() > MAX_LINE_BYTES {
        return Err(Error::LineTooLong { len: line.len() });
    }
    if line.contains('\n') || line.contains('\r') {
        return Err(Error::Protocol("encoded NDJSON line contained raw newline".into()));
    }
    Ok(line)
}

/// Decodes one MEP-2 NDJSON line (with or without trailing `\r\n` / `\n`),
/// enforcing the 16 KiB line limit, `v == 1` on `hello`, and forward-compatible
/// parsing of unknown types, topics, events, and extra fields.
pub fn decode_line(raw: &str) -> Result<Message, Error> {
    let line = raw.strip_suffix('\n').unwrap_or(raw);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.len() > MAX_LINE_BYTES {
        return Err(Error::LineTooLong { len: line.len() });
    }
    let val: Value = serde_json::from_str(line)?;
    let Some(obj) = val.as_object() else {
        return Err(Error::Protocol("MEP-2 message must be a JSON object".into()));
    };
    let Some(msg_type) = obj.get("type").and_then(Value::as_str) else {
        return Err(Error::Protocol("MEP-2 message missing string `type` field".into()));
    };

    match msg_type {
        "hello" => {
            let hello: Hello = serde_json::from_value(val)?;
            if hello.v != PROTOCOL_VERSION {
                return Err(Error::Protocol(format!(
                    "unsupported MEP-2 hello version {} (expected {PROTOCOL_VERSION})",
                    hello.v
                )));
            }
            Ok(Message::Hello(hello))
        }
        "state" => {
            let Some(topic) = obj.get("topic").and_then(Value::as_str) else {
                return Err(Error::Protocol("MEP-2 state message missing `topic`".into()));
            };
            let data = obj.get("data").cloned().unwrap_or(Value::Null);
            let state = match topic {
                "session" => StateMessage::Session(serde_json::from_value(data)?),
                "online" => StateMessage::Online(serde_json::from_value(data)?),
                "match" => StateMessage::Match(serde_json::from_value(data)?),
                "replay" => StateMessage::Replay(serde_json::from_value(data)?),
                other => StateMessage::Unknown {
                    topic: other.to_owned(),
                    data,
                },
            };
            Ok(Message::State(state))
        }
        "event" => {
            let Some(name) = obj.get("name").and_then(Value::as_str) else {
                return Err(Error::Protocol("MEP-2 event message missing `name`".into()));
            };
            let data = obj.get("data").cloned().unwrap_or(Value::Null);
            let event = match name {
                "match_ended" => {
                    #[derive(Deserialize)]
                    struct WireMatchEnded {
                        #[serde(rename = "match", default)]
                        match_state: Option<MatchState>,
                        #[serde(default)]
                        winners: Vec<u8>,
                        end_reason: MatchEndReason,
                    }
                    let wire: WireMatchEnded = serde_json::from_value(data)?;
                    EventMessage::MatchEnded(MatchEndedEvent {
                        match_state: wire.match_state,
                        winners: wire.winners,
                        end_reason: wire.end_reason,
                    })
                }
                "replay_saved" => EventMessage::ReplaySaved(serde_json::from_value(data)?),
                "restarting" => EventMessage::Restarting,
                other => EventMessage::Unknown {
                    name: other.to_owned(),
                    data,
                },
            };
            Ok(Message::Event(event))
        }
        other => Ok(Message::Unknown {
            msg_type: other.to_owned(),
            raw: val,
        }),
    }
}

fn message_to_value(msg: &Message) -> Result<Value, Error> {
    match msg {
        Message::Hello(h) => {
            let mut map = match serde_json::to_value(h)? {
                Value::Object(m) => m,
                _ => unreachable!(),
            };
            map.insert("type".into(), Value::String("hello".into()));
            Ok(Value::Object(map))
        }
        Message::State(state) => {
            let (topic, data) = match state {
                StateMessage::Session(s) => ("session", serde_json::to_value(s)?),
                StateMessage::Online(o) => ("online", serde_json::to_value(o)?),
                StateMessage::Match(m) => ("match", serde_json::to_value(m)?),
                StateMessage::Replay(r) => ("replay", serde_json::to_value(r)?),
                StateMessage::Unknown { topic, data } => (topic.as_str(), data.clone()),
            };
            Ok(serde_json::json!({
                "type": "state",
                "topic": topic,
                "data": data,
            }))
        }
        Message::Event(event) => {
            let (name, data) = match event {
                EventMessage::MatchEnded(ev) => (
                    "match_ended",
                    serde_json::json!({
                        "match": ev.match_state,
                        "winners": ev.winners,
                        "end_reason": ev.end_reason,
                    }),
                ),
                EventMessage::ReplaySaved(ev) => ("replay_saved", serde_json::to_value(ev)?),
                EventMessage::Restarting => ("restarting", serde_json::json!({})),
                EventMessage::Unknown { name, data } => (name.as_str(), data.clone()),
            };
            Ok(serde_json::json!({
                "type": "event",
                "name": name,
                "data": data,
            }))
        }
        Message::Unknown { raw, .. } => Ok(raw.clone()),
    }
}
