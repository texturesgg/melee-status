//! C99 ABI bindings for `melee-status` (MEP-2).

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr;
use std::slice;

use melee_status::{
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
    /// Remaining/elapsed seconds when `has_timer` is true.
    pub timer_secs: u32,
    /// Configured time limit in seconds when `has_time_limit` is true.
    pub time_limit_secs: u32,
    /// Whether `timer_secs` is present.
    pub has_timer: bool,
    /// Whether `time_limit_secs` is present.
    pub has_time_limit: bool,
    /// Whether teams mode is enabled.
    pub teams: bool,
    /// Whether the game is paused.
    pub paused: bool,
    /// Whether `frame` is present.
    pub has_frame: bool,
    /// Current match frame counter.
    pub frame: i32,
    /// Pointer to `player_count` players.
    pub players: *const MeleeStatusPlayer,
    /// Number of entries in `players`.
    pub player_count: usize,
}

/// C-compatible online status snapshot (private lobby codes intentionally omitted).
#[repr(C)]
pub struct MeleeStatusOnline {
    /// Online state string (e.g. `"idle"`, `"searching"`, `"lobby_waiting"`).
    pub state: *const c_char,
    /// Optional queue label.
    pub queue: *const c_char,
    /// Elapsed search time in milliseconds when `has_search_ms` is true.
    pub search_ms: u64,
    /// Whether `search_ms` is present.
    pub has_search_ms: bool,
    /// Pointer to `player_count` player name pointers.
    pub players: *const *const c_char,
    /// Number of entries in `players`.
    pub player_count: usize,
    /// Whether a lobby is active.
    pub has_lobby: bool,
    /// Lobby host name when `has_lobby` is true.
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
        timer_secs: m.has_timer.then_some(m.timer_secs),
        time_limit_secs: (m.has_time_limit && m.time_limit_secs > 0).then_some(m.time_limit_secs),
        teams: m.teams,
        paused: m.paused,
        frame: m.has_frame.then_some(m.frame),
        players,
    }
}

/// Starts a MEP-2 status server in the default platform registry directory
/// (or `dir_override` if non-NULL and non-empty). Returns `NULL` on error.
///
/// # Safety
/// All non-NULL string pointers must point to valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_bind(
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
/// `server` must be NULL or a valid pointer returned by `melee_status_server_bind`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_poll(server: *mut MeleeStatusServer, now_ms: u64) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(s) = unsafe { server.as_mut() } {
            s.inner.poll(now_ms);
        }
    }));
}

/// Returns the number of currently connected observers.
///
/// # Safety
/// `server` must be NULL or a valid pointer returned by `melee_status_server_bind`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_observer_count(server: *const MeleeStatusServer) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { server.as_ref() }.map_or(0, |s| s.inner.observer_count())
    }))
    .unwrap_or(0)
}

/// Updates `session` state.
///
/// # Safety
/// `server` must be valid or NULL; non-NULL string pointers must be valid UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_set_session(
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_set_online(
    server: *mut MeleeStatusServer,
    online: *const MeleeStatusOnline,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let next = match unsafe { online.as_ref() } {
            None => OnlineState::idle(),
            Some(o) => {
                let state = unsafe { opt_cstr(o.state) }.unwrap_or_else(|| "idle".into());
                let lobby = o.has_lobby.then(|| LobbyInfo {
                    host: unsafe { opt_cstr(o.lobby_host) }.unwrap_or_default(),
                    players: unsafe { str_array(o.lobby_players, o.lobby_player_count) },
                    max: o.lobby_max,
                    code: None,
                });
                OnlineState {
                    state,
                    queue: unsafe { opt_cstr(o.queue) },
                    search_ms: o.has_search_ms.then_some(o.search_ms),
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_set_match(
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
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn melee_status_server_set_replay(
    server: *mut MeleeStatusServer,
    path: *const c_char,
    frame: i32,
    total_frames: u32,
    has_total_frames: bool,
    paused: bool,
    takeover: bool,
    now_ms: u64,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(s) = (unsafe { server.as_mut() }) else {
            return;
        };
        let next = unsafe { opt_cstr(path) }.map(|path| ReplayState {
            path,
            frame,
            total_frames: has_total_frames.then_some(total_frames),
            paused,
            takeover,
        });
        s.inner.set_replay(next, now_ms);
    }));
}

/// Emits a one-shot `match_ended` event.
///
/// # Safety
/// `server`, `final_match`, `winners`, and `end_reason` must be valid or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_emit_match_ended(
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_emit_replay_saved(server: *mut MeleeStatusServer, path: *const c_char) {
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_emit_restarting(server: *mut MeleeStatusServer) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(s) = unsafe { server.as_mut() } {
            let _ = s.inner.emit_event(EventMessage::Restarting);
        }
    }));
}

/// Stops the server, removes its registry descriptor and socket, and frees it.
///
/// # Safety
/// `server` must be NULL or a pointer previously returned by `melee_status_server_bind`
/// that has not already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn melee_status_server_free(server: *mut MeleeStatusServer) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !server.is_null() {
            drop(unsafe { Box::from_raw(server) });
        }
    }));
}
