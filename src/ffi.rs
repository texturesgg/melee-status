//! C99 / C++17 FFI implementation for `melee-status` (MEP-2).
//!
//! Enabled via the opt-in `c-api` feature. Pure C/C++ hosts link the prebuilt
//! `melee-status-c` (`bindings/c`) static/shared library; Rust-bundling hosts
//! (like a single-staticlib C/Rust game port) can enable `features = ["c-api"]`
//! and invoke [`crate::export_c_api!`] in their staticlib crate so all
//! `melee_status_server_*` symbols are exported with zero boilerplate.
//!
//! All boolean flags use explicit `u8` (`0` = false, non-zero = true) rather
//! than C `bool` so hosts compiled with `-Dbool=int` (such as Melee decomp
//! ports) never hit ABI layout mismatches across C99/C17/C23/MSVC.

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr;
use std::slice;

pub use crate::C_HEADER;
use crate::{
    CharacterRef, EventMessage, HostInfo, LobbyInfo, MatchEndReason, MatchEndedEvent, MatchState, OnlineState,
    PlayerKind, PlayerState, ReplaySavedEvent, ReplayState, SessionState, StageRef, StatusServer,
};

/// Opaque C handle wrapping [`StatusServer`].
pub struct MeleeStatusServer {
    inner: StatusServer,
}

/// C-compatible per-port player snapshot.
#[repr(C)]
pub struct MeleeStatusPlayer {
    /// 1-based port number.
    pub port: u8,
    /// `0` = human, `1` = cpu, `2` = demo.
    pub kind: u8,
    /// Canonical external CSS character ID (`CKIND_*`).
    pub character_id: u16,
    /// Costume index.
    pub costume: u8,
    /// Remaining stocks.
    pub stocks: u16,
    /// Current damage percent.
    pub percent: u16,
    /// Team index.
    pub team: u8,
    /// Optional UTF-8 character slug (`NULL` auto-fills from `character_id`).
    pub character_slug: *const c_char,
    /// Optional UTF-8 nametag.
    pub tag: *const c_char,
    /// Optional UTF-8 connect code.
    pub connect_code: *const c_char,
}

/// C-compatible match snapshot.
///
/// Boolean flags (`has_timer`, `has_time_limit`, `teams`, `paused`, `has_frame`)
/// use explicit `u8` (`0` = false, non-zero = true).
#[repr(C)]
pub struct MeleeStatusMatch {
    /// Canonical stage ID (`stkind`).
    pub stage_id: u16,
    /// Optional UTF-8 stage slug (`NULL` auto-fills from `stage_id`).
    pub stage_slug: *const c_char,
    /// Optional UTF-8 stage display name (`NULL` auto-fills from `stage_id`).
    pub stage_name: *const c_char,
    /// `"stock"`, `"time"`, or `"coin"` (`NULL` defaults to `"stock"`).
    pub match_kind: *const c_char,
    /// Remaining/elapsed seconds when `has_timer != 0`.
    pub timer_secs: u32,
    /// Configured time limit in seconds when `has_time_limit != 0`.
    pub time_limit_secs: u32,
    /// Non-zero when `timer_secs` is present.
    pub has_timer: u8,
    /// Non-zero when `time_limit_secs` is present.
    pub has_time_limit: u8,
    /// Non-zero when teams mode is enabled.
    pub teams: u8,
    /// Non-zero when the game is paused.
    pub paused: u8,
    /// Non-zero when `frame` is present.
    pub has_frame: u8,
    /// Current match frame counter.
    pub frame: i32,
    /// Pointer to `player_count` players.
    pub players: *const MeleeStatusPlayer,
    /// Number of entries in `players`.
    pub player_count: usize,
}

/// C-compatible online status snapshot.
///
/// Boolean flags (`has_search_ms`, `has_lobby`) use explicit `u8`
/// (`0` = false, non-zero = true).
#[repr(C)]
pub struct MeleeStatusOnline {
    /// Online state string (e.g. `"idle"`, `"searching"`, `"lobby_waiting"`).
    pub state: *const c_char,
    /// Optional queue label.
    pub queue: *const c_char,
    /// Elapsed search time in milliseconds when `has_search_ms != 0`.
    pub search_ms: u64,
    /// Non-zero when `search_ms` is present.
    pub has_search_ms: u8,
    /// Pointer to `player_count` player name pointers.
    pub players: *const *const c_char,
    /// Number of entries in `players`.
    pub player_count: usize,
    /// Non-zero when a lobby is active.
    pub has_lobby: u8,
    /// Lobby host name when `has_lobby != 0`.
    pub lobby_host: *const c_char,
    /// Pointer to `lobby_player_count` lobby player name pointers.
    pub lobby_players: *const *const c_char,
    /// Number of entries in `lobby_players`.
    pub lobby_player_count: usize,
    /// Maximum players in the lobby.
    pub lobby_max: u16,
    /// Optional disconnect/end reason.
    pub reason: *const c_char,
}

unsafe fn opt_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
    if s.is_empty() { None } else { Some(s.to_owned()) }
}

unsafe fn str_array(ptr: *const *const c_char, count: usize) -> Vec<String> {
    if ptr.is_null() || count == 0 {
        return Vec::new();
    }
    let slice = unsafe { slice::from_raw_parts(ptr, count.min(32)) };
    slice.iter().filter_map(|&p| unsafe { opt_cstr(p) }).collect()
}

unsafe fn convert_match(m: &MeleeStatusMatch) -> MatchState {
    let mut stage = StageRef::from_id(m.stage_id);
    if let Some(slug) = unsafe { opt_cstr(m.stage_slug) } {
        stage.slug = slug;
    }
    if let Some(name) = unsafe { opt_cstr(m.stage_name) } {
        stage.name = Some(name);
    }

    let match_kind = unsafe { opt_cstr(m.match_kind) }.unwrap_or_else(|| "stock".into());
    let players = if m.players.is_null() || m.player_count == 0 {
        Vec::new()
    } else {
        let raw = unsafe { slice::from_raw_parts(m.players, m.player_count.min(16)) };
        raw.iter()
            .map(|p| {
                let mut character = CharacterRef::from_id(p.character_id);
                if let Some(slug) = unsafe { opt_cstr(p.character_slug) } {
                    character.slug = slug;
                }
                let kind = match p.kind {
                    1 => PlayerKind::Cpu,
                    2 => PlayerKind::Demo,
                    _ => PlayerKind::Human,
                };
                PlayerState {
                    port: p.port,
                    kind,
                    character,
                    costume: p.costume,
                    stocks: p.stocks,
                    percent: p.percent,
                    team: p.team,
                    tag: unsafe { opt_cstr(p.tag) },
                    connect_code: unsafe { opt_cstr(p.connect_code) },
                }
            })
            .collect()
    };

    MatchState {
        stage,
        match_kind,
        timer_secs: (m.has_timer != 0).then_some(m.timer_secs),
        time_limit_secs: (m.has_time_limit != 0 && m.time_limit_secs > 0).then_some(m.time_limit_secs),
        teams: m.teams != 0,
        paused: m.paused != 0,
        frame: (m.has_frame != 0).then_some(m.frame),
        players,
    }
}

/// Starts a MEP-2 status server in the default platform registry directory
/// (or `dir_override` if non-NULL and non-empty). Returns `NULL` on error.
///
/// # Safety
/// All non-NULL string pointers must point to valid NUL-terminated UTF-8 strings.
pub unsafe extern "C" fn server_bind(
    host_name: *const c_char,
    host_version: *const c_char,
    dir_override: *const c_char,
) -> *mut MeleeStatusServer {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(name) = (unsafe { opt_cstr(host_name) }) else {
            return ptr::null_mut();
        };
        let version = unsafe { opt_cstr(host_version) }.unwrap_or_else(|| "0.0.0".into());
        let host = HostInfo { name, version };
        let res = match unsafe { opt_cstr(dir_override) } {
            Some(dir) => StatusServer::bind_in(Path::new(&dir), host),
            None => StatusServer::bind(host),
        };
        match res {
            Ok(inner) => Box::into_raw(Box::new(MeleeStatusServer { inner })),
            Err(_) => ptr::null_mut(),
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Non-blocking per-frame poll.
///
/// # Safety
/// `server` must be NULL or a valid pointer returned by [`server_bind`].
pub unsafe extern "C" fn server_poll(server: *mut MeleeStatusServer, now_ms: u64) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(s) = unsafe { server.as_mut() } {
            s.inner.poll(now_ms);
        }
    }));
}

/// Returns the number of currently connected observers.
///
/// # Safety
/// `server` must be NULL or a valid pointer returned by [`server_bind`].
pub unsafe extern "C" fn server_observer_count(server: *const MeleeStatusServer) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { server.as_ref() }.map_or(0, |s| s.inner.observer_count())
    }))
    .unwrap_or(0)
}

/// Updates `session` state.
///
/// # Safety
/// `server` must be valid or NULL; non-NULL string pointers must be valid UTF-8 C strings.
pub unsafe extern "C" fn server_set_session(
    server: *mut MeleeStatusServer,
    activity: *const c_char,
    profile: *const c_char,
    replay_path: *const c_char,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let activity = unsafe { opt_cstr(activity) }.unwrap_or_else(|| "menu".into());
        s.inner.set_session(SessionState {
            activity,
            profile: unsafe { opt_cstr(profile) },
            replay_path: unsafe { opt_cstr(replay_path) },
        });
    }));
}

/// Updates `online` state (`online == NULL` resets to idle).
///
/// # Safety
/// `server` and `online` must be valid or NULL, with valid UTF-8 C strings and arrays.
pub unsafe extern "C" fn server_set_online(server: *mut MeleeStatusServer, online: *const MeleeStatusOnline) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let next = match unsafe { online.as_ref() } {
            None => OnlineState::idle(),
            Some(o) => {
                let state = unsafe { opt_cstr(o.state) }.unwrap_or_else(|| "idle".into());
                let lobby = (o.has_lobby != 0).then(|| LobbyInfo {
                    host: unsafe { opt_cstr(o.lobby_host) }.unwrap_or_default(),
                    players: unsafe { str_array(o.lobby_players, o.lobby_player_count) },
                    max: o.lobby_max,
                });
                OnlineState {
                    state,
                    queue: unsafe { opt_cstr(o.queue) },
                    search_ms: (o.has_search_ms != 0).then_some(o.search_ms),
                    players: unsafe { str_array(o.players, o.player_count) },
                    lobby,
                    reason: unsafe { opt_cstr(o.reason) },
                }
            }
        };
        s.inner.set_online(next);
    }));
}

/// Updates `match` state (`match_state == NULL` clears active match).
///
/// # Safety
/// `server` and `match_state` must be valid or NULL, with valid UTF-8 strings and player arrays.
pub unsafe extern "C" fn server_set_match(
    server: *mut MeleeStatusServer,
    match_state: *const MeleeStatusMatch,
    now_ms: u64,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let next = unsafe { match_state.as_ref() }.map(|m| unsafe { convert_match(m) });
        s.inner.set_match(next, now_ms);
    }));
}

/// Updates `replay` state (`path == NULL` or empty clears replay state).
///
/// # Safety
/// `server` and `path` must be valid or NULL.
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn server_set_replay(
    server: *mut MeleeStatusServer,
    path: *const c_char,
    frame: i32,
    total_frames: u32,
    has_total_frames: u8,
    paused: u8,
    takeover: u8,
    now_ms: u64,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let next = unsafe { opt_cstr(path) }.map(|path| ReplayState {
            path,
            frame,
            total_frames: (has_total_frames != 0).then_some(total_frames),
            paused: paused != 0,
            takeover: takeover != 0,
        });
        s.inner.set_replay(next, now_ms);
    }));
}

/// Emits a one-shot `match_ended` event.
///
/// # Safety
/// `server`, `final_match`, `winners`, and `end_reason` must be valid or NULL.
pub unsafe extern "C" fn server_emit_match_ended(
    server: *mut MeleeStatusServer,
    final_match: *const MeleeStatusMatch,
    winners: *const u8,
    winner_count: usize,
    end_reason: *const c_char,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let match_state = unsafe { final_match.as_ref() }.map(|m| unsafe { convert_match(m) });
        let winners_vec = if winners.is_null() || winner_count == 0 {
            Vec::new()
        } else {
            unsafe { slice::from_raw_parts(winners, winner_count.min(16)) }.to_vec()
        };
        let reason = match unsafe { opt_cstr(end_reason) }.as_deref() {
            Some("stocks") => MatchEndReason::Stocks,
            Some("time") => MatchEndReason::Time,
            Some("lras") => MatchEndReason::Lras,
            Some("disconnect") => MatchEndReason::Disconnect,
            _ => MatchEndReason::Unknown,
        };
        let _ = s.inner.emit_event(EventMessage::MatchEnded(MatchEndedEvent {
            match_state,
            winners: winners_vec,
            end_reason: reason,
        }));
    }));
}

/// Emits a one-shot `replay_saved` event.
///
/// # Safety
/// `server` and `path` must be valid or NULL.
pub unsafe extern "C" fn server_emit_replay_saved(server: *mut MeleeStatusServer, path: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        if let Some(path) = unsafe { opt_cstr(path) } {
            let _ = s.inner.emit_event(EventMessage::ReplaySaved(ReplaySavedEvent { path }));
        }
    }));
}

/// Emits a one-shot `restarting` event.
///
/// # Safety
/// `server` must be valid or NULL.
pub unsafe extern "C" fn server_emit_restarting(server: *mut MeleeStatusServer) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(s) = unsafe { server.as_mut() } {
            let _ = s.inner.emit_event(EventMessage::Restarting);
        }
    }));
}

/// Updates or clears a custom `x.*` state topic (MEP-2 Section 5.7).
///
/// Passing `data_json == NULL` or `""` clears the topic. Returns `0` on
/// success, or `-1` on NULL server/topic, invalid `x.*` topic name, invalid
/// JSON, topic limit overflow, or line > 16 KiB.
///
/// # Safety
/// `server`, `topic`, and `data_json` must be valid pointers or NULL.
pub unsafe extern "C" fn server_set_custom(
    server: *mut MeleeStatusServer,
    topic: *const c_char,
    data_json: *const c_char,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return -1;
        };
        if topic.is_null() {
            return -1;
        }
        let Ok(topic_str) = unsafe { CStr::from_ptr(topic) }.to_str() else {
            return -1;
        };
        let data = if data_json.is_null() {
            None
        } else {
            let Ok(raw) = unsafe { CStr::from_ptr(data_json) }.to_str() else {
                return -1;
            };
            if raw.is_empty() {
                None
            } else {
                let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
                    return -1;
                };
                Some(val)
            }
        };
        match s.inner.set_custom_state(topic_str, data) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }))
    .unwrap_or(-1)
}

/// Broadcasts a one-shot custom `x.*` event (MEP-2 Section 5.7).
///
/// Passing `data_json == NULL` or `""` emits `{}`. Returns `0` on success, or
/// `-1` on NULL server/event, invalid `x.*` event name, invalid JSON, or
/// line > 16 KiB.
///
/// # Safety
/// `server`, `event`, and `data_json` must be valid pointers or NULL.
pub unsafe extern "C" fn server_emit_custom(
    server: *mut MeleeStatusServer,
    event: *const c_char,
    data_json: *const c_char,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return -1;
        };
        if event.is_null() {
            return -1;
        }
        let Ok(event_str) = unsafe { CStr::from_ptr(event) }.to_str() else {
            return -1;
        };
        let val = if data_json.is_null() {
            serde_json::json!({})
        } else {
            let Ok(raw) = unsafe { CStr::from_ptr(data_json) }.to_str() else {
                return -1;
            };
            if raw.is_empty() {
                serde_json::json!({})
            } else {
                let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) else {
                    return -1;
                };
                parsed
            }
        };
        match s.inner.emit_custom_event(event_str, val) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }))
    .unwrap_or(-1)
}

/// Stops the server, removes its registry descriptor and socket, and frees it.
///
/// # Safety
/// `server` must be NULL or a pointer previously returned by [`server_bind`]
/// that has not already been freed.
pub unsafe extern "C" fn server_free(server: *mut MeleeStatusServer) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !server.is_null() {
            drop(unsafe { Box::from_raw(server) });
        }
    }));
}

/// Defines and exports all 13 `#[unsafe(no_mangle)]` `melee_status_server_*`
/// C99 ABI symbols in the invoking crate.
///
/// Invoke this once in a `staticlib`/`cdylib` crate (such as `melee-status-c`
/// or a single-staticlib C/Rust game host) so every symbol is exported cleanly
/// on Linux, macOS, and Windows DLL/LIB targets without duplicating FFI code.
#[macro_export]
macro_rules! export_c_api {
    () => {
        /// Starts a MEP-2 status server.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_bind`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_bind(
            host_name: *const ::std::ffi::c_char,
            host_version: *const ::std::ffi::c_char,
            dir_override: *const ::std::ffi::c_char,
        ) -> *mut $crate::ffi::MeleeStatusServer {
            unsafe { $crate::ffi::server_bind(host_name, host_version, dir_override) }
        }

        /// Non-blocking per-frame poll.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_poll`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_poll(server: *mut $crate::ffi::MeleeStatusServer, now_ms: u64) {
            unsafe { $crate::ffi::server_poll(server, now_ms) }
        }

        /// Returns the number of currently connected observers.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_observer_count`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_observer_count(
            server: *const $crate::ffi::MeleeStatusServer,
        ) -> usize {
            unsafe { $crate::ffi::server_observer_count(server) }
        }

        /// Updates `session` state.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_set_session`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_set_session(
            server: *mut $crate::ffi::MeleeStatusServer,
            activity: *const ::std::ffi::c_char,
            profile: *const ::std::ffi::c_char,
            replay_path: *const ::std::ffi::c_char,
        ) {
            unsafe { $crate::ffi::server_set_session(server, activity, profile, replay_path) }
        }

        /// Updates `online` state.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_set_online`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_set_online(
            server: *mut $crate::ffi::MeleeStatusServer,
            online: *const $crate::ffi::MeleeStatusOnline,
        ) {
            unsafe { $crate::ffi::server_set_online(server, online) }
        }

        /// Updates `match` state.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_set_match`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_set_match(
            server: *mut $crate::ffi::MeleeStatusServer,
            match_state: *const $crate::ffi::MeleeStatusMatch,
            now_ms: u64,
        ) {
            unsafe { $crate::ffi::server_set_match(server, match_state, now_ms) }
        }

        /// Updates `replay` state.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_set_replay`].
        #[unsafe(no_mangle)]
        #[allow(clippy::too_many_arguments)]
        pub unsafe extern "C" fn melee_status_server_set_replay(
            server: *mut $crate::ffi::MeleeStatusServer,
            path: *const ::std::ffi::c_char,
            frame: i32,
            total_frames: u32,
            has_total_frames: u8,
            paused: u8,
            takeover: u8,
            now_ms: u64,
        ) {
            unsafe {
                $crate::ffi::server_set_replay(
                    server,
                    path,
                    frame,
                    total_frames,
                    has_total_frames,
                    paused,
                    takeover,
                    now_ms,
                )
            }
        }

        /// Emits a one-shot `match_ended` event.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_emit_match_ended`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_emit_match_ended(
            server: *mut $crate::ffi::MeleeStatusServer,
            final_match: *const $crate::ffi::MeleeStatusMatch,
            winners: *const u8,
            winner_count: usize,
            end_reason: *const ::std::ffi::c_char,
        ) {
            unsafe { $crate::ffi::server_emit_match_ended(server, final_match, winners, winner_count, end_reason) }
        }

        /// Emits a one-shot `replay_saved` event.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_emit_replay_saved`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_emit_replay_saved(
            server: *mut $crate::ffi::MeleeStatusServer,
            path: *const ::std::ffi::c_char,
        ) {
            unsafe { $crate::ffi::server_emit_replay_saved(server, path) }
        }

        /// Emits a one-shot `restarting` event.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_emit_restarting`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_emit_restarting(server: *mut $crate::ffi::MeleeStatusServer) {
            unsafe { $crate::ffi::server_emit_restarting(server) }
        }

        /// Updates or clears a custom `x.*` state topic.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_set_custom`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_set_custom(
            server: *mut $crate::ffi::MeleeStatusServer,
            topic: *const ::std::ffi::c_char,
            data_json: *const ::std::ffi::c_char,
        ) -> i32 {
            unsafe { $crate::ffi::server_set_custom(server, topic, data_json) }
        }

        /// Broadcasts a one-shot custom `x.*` event.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_emit_custom`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_emit_custom(
            server: *mut $crate::ffi::MeleeStatusServer,
            event: *const ::std::ffi::c_char,
            data_json: *const ::std::ffi::c_char,
        ) -> i32 {
            unsafe { $crate::ffi::server_emit_custom(server, event, data_json) }
        }

        /// Stops and frees a status server.
        ///
        /// # Safety
        /// See [`melee_status::ffi::server_free`].
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn melee_status_server_free(server: *mut $crate::ffi::MeleeStatusServer) {
            unsafe { $crate::ffi::server_free(server) }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_header_contains_matching_version() {
        let ver = env!("CARGO_PKG_VERSION");
        let parts: Vec<&str> = ver.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(C_HEADER.contains(&format!("#define MELEE_STATUS_VERSION_MAJOR {}", parts[0])));
        assert!(C_HEADER.contains(&format!("#define MELEE_STATUS_VERSION_MINOR {}", parts[1])));
        assert!(C_HEADER.contains(&format!("#define MELEE_STATUS_VERSION_PATCH {}", parts[2])));
    }
}
