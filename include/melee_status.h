/*
 * melee_status.h - C99 ABI for melee-status (MEP-2: Melee Game Status Protocol)
 *
 * Strictly read-only, non-blocking local NDJSON status publisher for Melee
 * ports, emulators, and bridges.
 *
 * SPDX-License-Identifier: MIT
 */

#ifndef MELEE_STATUS_H
#define MELEE_STATUS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define MELEE_STATUS_VERSION_MAJOR 0
#define MELEE_STATUS_VERSION_MINOR 2
#define MELEE_STATUS_VERSION_PATCH 2

#ifndef MELEE_STATUS_API
#if defined(_WIN32) && !defined(MELEE_STATUS_STATIC)
#if defined(MELEE_STATUS_EXPORTS)
#define MELEE_STATUS_API __declspec(dllexport)
#else
#define MELEE_STATUS_API __declspec(dllimport)
#endif
#else
#define MELEE_STATUS_API
#endif
#endif

/* Opaque handle to a running MEP-2 StatusServer. */
typedef struct MeleeStatusServer MeleeStatusServer;

/* Player controller kind (`MeleeStatusPlayer.kind`). */
typedef uint8_t MeleeStatusPlayerKind;
enum {
    MELEE_STATUS_PLAYER_HUMAN = 0,
    MELEE_STATUS_PLAYER_CPU = 1,
    MELEE_STATUS_PLAYER_DEMO = 2
};

/* Per-port player snapshot inside `MeleeStatusMatch`. */
typedef struct MeleeStatusPlayer {
    uint8_t port;              /* 1-based port number (1..=4) */
    MeleeStatusPlayerKind kind;
    uint16_t character_id;     /* canonical external CSS ID (CKIND_*) */
    uint8_t costume;
    uint16_t stocks;
    uint16_t percent;
    uint8_t team;
    const char* character_slug; /* optional UTF-8; NULL auto-fills from character_id */
    const char* tag;            /* optional UTF-8; NULL omits */
    const char* connect_code;   /* optional UTF-8; NULL omits */
} MeleeStatusPlayer;

/* Match/training/replay gameplay snapshot (`topic == "match"`).
 * Boolean flags use explicit `uint8_t` (0 = false, non-zero = true) so hosts
 * compiled with `-Dbool=int` (such as Melee decomp ports) never mismatch ABI. */
typedef struct MeleeStatusMatch {
    uint16_t stage_id;          /* canonical stage ID (stkind) */
    const char* stage_slug;     /* optional UTF-8; NULL auto-fills from stage_id */
    const char* stage_name;     /* optional UTF-8; NULL auto-fills from stage_id */
    const char* match_kind;     /* "stock" | "time" | "coin" (NULL defaults to "stock") */
    uint32_t timer_secs;
    uint32_t time_limit_secs;
    uint8_t has_timer;
    uint8_t has_time_limit;
    uint8_t teams;
    uint8_t paused;
    uint8_t has_frame;
    int32_t frame;
    const MeleeStatusPlayer* players;
    size_t player_count;
} MeleeStatusMatch;

/* Online matchmaking/lobby snapshot (`topic == "online"`).
 * Private lobby codes and sign-in secrets are intentionally excluded. */
typedef struct MeleeStatusOnline {
    const char* state;          /* "idle" | "connecting" | "searching" | "matched" | "lobby_waiting" | "lobby_playing" | "ended" */
    const char* queue;          /* optional UTF-8 */
    uint64_t search_ms;
    uint8_t has_search_ms;
    const char* const* players;
    size_t player_count;
    uint8_t has_lobby;
    const char* lobby_host;
    const char* const* lobby_players;
    size_t lobby_player_count;
    uint16_t lobby_max;
    const char* reason;         /* optional UTF-8 */
} MeleeStatusOnline;

/* Starts a MEP-2 status server in the default platform registry directory
 * (or `dir_override` if non-NULL and non-empty). Returns NULL on error. */
MELEE_STATUS_API MeleeStatusServer* melee_status_server_bind(
    const char* host_name,
    const char* host_version,
    const char* dir_override);

/* Non-blocking per-frame poll: accepts new observers (up to 16), drains and
 * ignores inbound bytes, flushes throttled updates, and pumps outbound buffers. */
MELEE_STATUS_API void melee_status_server_poll(MeleeStatusServer* server, uint64_t now_ms);

/* Returns the number of currently connected read-only observers. */
MELEE_STATUS_API size_t melee_status_server_observer_count(const MeleeStatusServer* server);

/* Updates `session` state (`profile` and `replay_path` may be NULL or empty). */
MELEE_STATUS_API void melee_status_server_set_session(
    MeleeStatusServer* server,
    const char* activity,
    const char* profile,
    const char* replay_path);

/* Updates `online` state (`online == NULL` resets to idle). */
MELEE_STATUS_API void melee_status_server_set_online(
    MeleeStatusServer* server,
    const MeleeStatusOnline* online);

/* Updates `match` state (`match == NULL` clears active match). Structural
 * changes emit immediately; continuous numeric changes coalesce to <= 4 Hz. */
MELEE_STATUS_API void melee_status_server_set_match(
    MeleeStatusServer* server,
    const MeleeStatusMatch* match,
    uint64_t now_ms);

/* Updates `replay` state (`path == NULL` or empty clears replay state). */
MELEE_STATUS_API void melee_status_server_set_replay(
    MeleeStatusServer* server,
    const char* path,
    int32_t frame,
    uint32_t total_frames,
    uint8_t has_total_frames,
    uint8_t paused,
    uint8_t takeover,
    uint64_t now_ms);

/* Emits a one-shot `match_ended` event (`final_match` may be NULL; `end_reason`
 * is "stocks" | "time" | "lras" | "disconnect" | "unknown"). */
MELEE_STATUS_API void melee_status_server_emit_match_ended(
    MeleeStatusServer* server,
    const MeleeStatusMatch* final_match,
    const uint8_t* winners,
    size_t winner_count,
    const char* end_reason);

/* Emits a one-shot `replay_saved` event. */
MELEE_STATUS_API void melee_status_server_emit_replay_saved(
    MeleeStatusServer* server,
    const char* path);

/* Emits a one-shot `restarting` event. */
MELEE_STATUS_API void melee_status_server_emit_restarting(MeleeStatusServer* server);

/* Updates or clears a custom `x.*` state topic (MEP-2 Section 5.7).
 * `topic` must start with "x." and be 3..=128 bytes of printable non-whitespace
 * ASCII. `data_json == NULL || data_json[0] == '\0'` clears the custom topic.
 * Returns 0 on success, -1 on invalid topic, invalid JSON, topic cap, or >16 KiB line. */
MELEE_STATUS_API int32_t melee_status_server_set_custom(
    MeleeStatusServer* server,
    const char* topic,
    const char* data_json);

/* Broadcasts a one-shot custom `x.*` event (MEP-2 Section 5.7).
 * `event` must start with "x." and be 3..=128 bytes of printable non-whitespace
 * ASCII. `data_json == NULL || data_json[0] == '\0'` emits `{}`.
 * Returns 0 on success, -1 on invalid event, invalid JSON, or >16 KiB line. */
MELEE_STATUS_API int32_t melee_status_server_emit_custom(
    MeleeStatusServer* server,
    const char* event,
    const char* data_json);

/* Stops the server, removes its registry descriptor and socket, and frees it. */
MELEE_STATUS_API void melee_status_server_free(MeleeStatusServer* server);

#ifdef __cplusplus
}
#endif

#endif /* MELEE_STATUS_H */
