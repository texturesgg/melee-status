use std::collections::BTreeMap;

use serde_json::Value;

use crate::{
    Error, Hello, HostInfo, MatchState, Message, OnlineState, PROTOCOL_VERSION, ReplayState, SessionState,
    StateMessage, encode_line, validate_custom_name,
};

/// Default continuous-counter coalesce interval in milliseconds (`250 ms` = 4 Hz).
pub const DEFAULT_THROTTLE_MS: u64 = 250;
/// Maximum number of distinct active custom `x.*` state topics per server/tracker.
pub const MAX_CUSTOM_TOPICS: usize = 64;

/// Tracks current MEP-2 state snapshots, emits structural changes immediately,
/// coalesces continuous numeric changes (`percent`, `timer_secs`, `frame`) to
/// `<= 4 Hz` (250 ms), and generates initial-sync frames for new observers.
#[derive(Clone, Debug)]
pub struct StatusTracker {
    hello: Hello,
    session: SessionState,
    online: OnlineState,
    match_state: Option<MatchState>,
    replay: Option<ReplayState>,
    custom: BTreeMap<String, Value>,
    throttle_ms: u64,
    last_match_emit_ms: Option<u64>,
    last_replay_emit_ms: Option<u64>,
    pending_match: Option<MatchState>,
    pending_replay: Option<ReplayState>,
}

impl StatusTracker {
    /// Creates a new tracker for a host instance.
    #[must_use]
    pub fn new(instance_id: impl Into<String>, pid: u32, host: HostInfo) -> Self {
        Self {
            hello: Hello {
                v: PROTOCOL_VERSION,
                instance_id: instance_id.into(),
                pid,
                host,
                caps: vec![
                    "session".into(),
                    "online".into(),
                    "match".into(),
                    "replay".into(),
                    "events".into(),
                ],
                token: None,
            },
            session: SessionState {
                activity: "idle".into(),
                profile: None,
                replay_path: None,
            },
            online: OnlineState::idle(),
            match_state: None,
            replay: None,
            custom: BTreeMap::new(),
            throttle_ms: DEFAULT_THROTTLE_MS,
            last_match_emit_ms: None,
            last_replay_emit_ms: None,
            pending_match: None,
            pending_replay: None,
        }
    }

    /// Sets the continuous numeric update coalesce interval (default `250 ms`).
    #[must_use]
    pub fn with_throttle_ms(mut self, throttle_ms: u64) -> Self {
        self.throttle_ms = throttle_ms;
        self
    }

    /// Returns the `hello` handshake metadata.
    #[must_use]
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// Returns the complete initial-sync message sequence (`hello`, all 4 core
    /// topics, and any active `x.*` custom topics) for a newly connected observer.
    #[must_use]
    pub fn initial_sync_messages(&self) -> Vec<Message> {
        let mut msgs = Vec::with_capacity(5 + self.custom.len());
        msgs.push(Message::Hello(self.hello.clone()));
        msgs.push(Message::State(StateMessage::Session(self.session.clone())));
        msgs.push(Message::State(StateMessage::Online(self.online.clone())));
        msgs.push(Message::State(StateMessage::Match(self.match_state.clone())));
        msgs.push(Message::State(StateMessage::Replay(self.replay.clone())));
        for (topic, data) in &self.custom {
            msgs.push(Message::State(StateMessage::Unknown {
                topic: topic.clone(),
                data: data.clone(),
            }));
        }
        msgs
    }

    /// Returns the currently active custom `x.*` state topics.
    #[must_use]
    pub fn custom_states(&self) -> &BTreeMap<String, Value> {
        &self.custom
    }

    /// Encodes [`Self::initial_sync_messages`] as NDJSON lines (without trailing `\n`).
    pub fn initial_sync_lines(&self) -> Result<Vec<String>, Error> {
        self.initial_sync_messages().iter().map(encode_line).collect()
    }

    /// Updates the `session` topic, returning `Some(Message)` immediately if changed.
    pub fn set_session(&mut self, next: SessionState) -> Option<Message> {
        if self.session == next {
            return None;
        }
        self.session = next.clone();
        Some(Message::State(StateMessage::Session(next)))
    }

    /// Updates the `online` topic, returning `Some(Message)` immediately if changed.
    pub fn set_online(&mut self, next: OnlineState) -> Option<Message> {
        if self.online == next {
            return None;
        }
        self.online = next.clone();
        Some(Message::State(StateMessage::Online(next)))
    }

    /// Updates the `match` topic at timestamp `now_ms`.
    ///
    /// Structural changes (`None <-> Some`, stage, rules, pause, players,
    /// characters, costumes, stocks, teams) emit immediately; continuous numeric
    /// changes (`percent`, `timer_secs`, `frame`) coalesce to `throttle_ms`.
    pub fn set_match(&mut self, next: Option<MatchState>, now_ms: u64) -> Option<Message> {
        if self.match_state == next {
            self.pending_match = None;
            return None;
        }
        let structural = match (&self.match_state, &next) {
            (Some(prev), Some(cur)) => !prev.structural_eq(cur),
            _ => true,
        };
        let elapsed_ok = self
            .last_match_emit_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= self.throttle_ms);

        if structural || elapsed_ok {
            self.match_state = next.clone();
            self.pending_match = None;
            self.last_match_emit_ms = Some(now_ms);
            Some(Message::State(StateMessage::Match(next)))
        } else {
            self.pending_match = next;
            None
        }
    }

    /// Updates the `replay` topic at timestamp `now_ms`.
    ///
    /// Structural changes (`path`, `total_frames`, `paused`, `takeover`, `None <-> Some`)
    /// emit immediately; continuous `frame` updates coalesce to `throttle_ms`.
    pub fn set_replay(&mut self, next: Option<ReplayState>, now_ms: u64) -> Option<Message> {
        if self.replay == next {
            self.pending_replay = None;
            return None;
        }
        let structural = match (&self.replay, &next) {
            (Some(prev), Some(cur)) => !prev.structural_eq(cur),
            _ => true,
        };
        let elapsed_ok = self
            .last_replay_emit_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= self.throttle_ms);

        if structural || elapsed_ok {
            self.replay = next.clone();
            self.pending_replay = None;
            self.last_replay_emit_ms = Some(now_ms);
            Some(Message::State(StateMessage::Replay(next)))
        } else {
            self.pending_replay = next;
            None
        }
    }

    /// Updates or clears a custom `x.*` state topic (MEP-2 Section 5.7).
    ///
    /// Passing `Some(data)` (non-null) stores the latest snapshot for initial
    /// sync replay and returns `Ok(Some(Message))` when changed. Passing `None`
    /// (or `Some(Value::Null)`) removes the topic and returns `Ok(Some(Message))`
    /// with `"data": null` if it was previously active.
    pub fn set_custom_state(&mut self, topic: &str, data: Option<Value>) -> Result<Option<Message>, Error> {
        validate_custom_name(topic)?;
        match data {
            None | Some(Value::Null) => {
                if self.custom.remove(topic).is_some() {
                    Ok(Some(Message::State(StateMessage::Unknown {
                        topic: topic.to_owned(),
                        data: Value::Null,
                    })))
                } else {
                    Ok(None)
                }
            }
            Some(val) => {
                let msg = Message::State(StateMessage::Unknown {
                    topic: topic.to_owned(),
                    data: val.clone(),
                });
                let _ = encode_line(&msg)?;
                if !self.custom.contains_key(topic) && self.custom.len() >= MAX_CUSTOM_TOPICS {
                    return Err(Error::Protocol(format!(
                        "MEP-2 custom topic limit ({MAX_CUSTOM_TOPICS}) exceeded"
                    )));
                }
                if self.custom.get(topic) == Some(&val) {
                    return Ok(None);
                }
                self.custom.insert(topic.to_owned(), val);
                Ok(Some(msg))
            }
        }
    }

    /// Flushes any throttled `match` or `replay` updates once `throttle_ms` has elapsed.
    pub fn flush_throttled(&mut self, now_ms: u64) -> Vec<Message> {
        let mut out = Vec::new();
        if let Some(pending) = self.pending_match.as_ref()
            && self
                .last_match_emit_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= self.throttle_ms)
        {
            let next = Some(pending.clone());
            self.pending_match = None;
            self.match_state = next.clone();
            self.last_match_emit_ms = Some(now_ms);
            out.push(Message::State(StateMessage::Match(next)));
        }
        if let Some(pending) = self.pending_replay.as_ref()
            && self
                .last_replay_emit_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= self.throttle_ms)
        {
            let next = Some(pending.clone());
            self.pending_replay = None;
            self.replay = next.clone();
            self.last_replay_emit_ms = Some(now_ms);
            out.push(Message::State(StateMessage::Replay(next)));
        }
        out
    }
}
