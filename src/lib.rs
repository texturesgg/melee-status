//! Clean-room reference implementation of **MEP-2 (Melee Game Status Protocol)** —
//! a small, client-agnostic, strictly read-only local NDJSON status stream for
//! *Super Smash Bros. Melee* ports, emulators, OBS overlays, Discord Rich Presence,
//! and tournament auto-reporters.
//!
//! `melee-status` provides:
//! - Complete typed MEP-2 v1 NDJSON schema ([`Message`], [`Descriptor`],
//!   [`SessionState`], [`OnlineState`], [`MatchState`], [`ReplayState`],
//!   [`EventMessage`]) with forward-compatible unknown handling and `16 KiB` line bounds.
//! - Canonical Melee external CSS character ID (`CKIND_*`) and stage ID (`stkind`)
//!   slug lookup helpers ([`character_slug`], [`stage_info`]).
//! - Structural-vs-continuous throttling and snapshot tracking ([`StatusTracker`]).
//! - Cross-platform local registry discovery, non-blocking read-only
//!   [`StatusServer`], [`StatusClient`], and loopback HTTP SSE bridge for OBS
//!   Browser Sources (feature `transport`, enabled by default).
//!
//! Compile with `--no-default-features` for a pure-Rust, `wasm32-unknown-unknown`-compatible
//! core (schema, framing, canonical IDs, and state tracker).

#![cfg_attr(not(feature = "c-api"), forbid(unsafe_code))]

/// Optional C99/C++17 FFI bindings (`c-api` feature).
#[cfg(feature = "c-api")]
pub mod ffi;
#[forbid(unsafe_code)]
mod ids;
#[forbid(unsafe_code)]
mod schema;
#[forbid(unsafe_code)]
mod tracker;
#[cfg(feature = "transport")]
#[forbid(unsafe_code)]
mod transport;

use std::path::PathBuf;

/// Canonical C99/C++17 header (`include/melee_status.h`) bundled in the crate
/// tarball so C/C++ and Rust-bundling hosts can emit or include it directly
/// without duplicating ABI declarations.
pub const C_HEADER: &str = include_str!("../include/melee_status.h");

pub use ids::{character_name, character_slug, stage_info};
pub use schema::{
    CharacterRef, Descriptor, EventMessage, Hello, HostInfo, LobbyInfo, MAX_CUSTOM_NAME_BYTES, MAX_LINE_BYTES,
    MatchEndReason, MatchEndedEvent, MatchState, Message, OnlineState, PROTOCOL_VERSION, PUSH_ENV_VAR, PlayerKind,
    PlayerState, PushTarget, ReplaySavedEvent, ReplayState, SessionState, StageRef, StateMessage, Transport,
    decode_line, encode_line, is_loopback_address, parse_push_env, validate_custom_name,
};
pub use tracker::{DEFAULT_THROTTLE_MS, MAX_CUSTOM_TOPICS, StatusTracker};
#[cfg(feature = "transport")]
pub use transport::{
    DEFAULT_OBS_SSE_PORT, MAX_OBSERVERS, StatusClient, StatusServer, discover_instances, discover_instances_in,
    registry_dir, run_obs_sse_bridge,
};

/// Error encoding, decoding, discovering, serving, or subscribing to a MEP-2 stream.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Underlying I/O error.
    #[error("I/O error: {source}")]
    Io {
        /// Optional path associated with the error.
        path: Option<PathBuf>,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Invalid UTF-8 or malformed JSON payload.
    #[error("invalid MEP-2 JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// Line exceeded the 16 KiB MEP-2 framing limit.
    #[error("MEP-2 line length {len} exceeds maximum of {MAX_LINE_BYTES} bytes")]
    LineTooLong {
        /// Actual byte length (excluding `\n`).
        len: usize,
    },
    /// Unsupported protocol version or structurally invalid MEP-2 object.
    #[error("invalid MEP-2 protocol payload: {0}")]
    Protocol(String),
    /// Non-loopback address rejected by the MEP-2 local-only threat model.
    #[error("non-loopback MEP-2 address rejected: `{0}`")]
    NonLoopback(String),
    /// Descriptor had no supported transport for this platform.
    #[error("descriptor has no supported transport (`unix` or loopback `tcp`)")]
    NoSupportedTransport,
}

impl Error {
    #[cfg(feature = "transport")]
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: Some(path.into()),
            source,
        }
    }

    #[cfg(feature = "transport")]
    pub(crate) fn io_plain(source: std::io::Error) -> Self {
        Self::Io { path: None, source }
    }
}
