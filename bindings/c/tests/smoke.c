/* Smoke test for melee_status.h (C99 + C++17). */
#define _CRT_SECURE_NO_WARNINGS
#include "melee_status.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void) {
    const char* tmp = getenv("TMPDIR");
#ifdef _WIN32
    if (tmp == NULL) {
        tmp = getenv("TEMP");
    }
#endif
    if (tmp == NULL) {
        tmp = "/tmp";
    }
    char dir[512];
    snprintf(dir, sizeof dir, "%s/melee-status-c-smoke", tmp);

    MeleeStatusServer* s = melee_status_server_bind("c-smoke-host", "1.0.0", dir);
    assert(s != NULL);
    assert(melee_status_server_observer_count(s) == 0);

    melee_status_server_set_session(s, "match", "competitive", NULL);

    MeleeStatusOnline online;
    memset(&online, 0, sizeof online);
    online.state = "lobby_waiting";
    online.has_lobby = 1;
    online.lobby_host = "saavy";
    online.lobby_max = 4;
    melee_status_server_set_online(s, &online);

    MeleeStatusPlayer p1;
    memset(&p1, 0, sizeof p1);
    p1.port = 1;
    p1.kind = MELEE_STATUS_PLAYER_HUMAN;
    p1.character_id = 2; /* fox */
    p1.stocks = 4;
    p1.percent = 34;

    MeleeStatusMatch match;
    memset(&match, 0, sizeof match);
    match.stage_id = 31; /* battlefield */
    match.match_kind = "stock";
    match.has_timer = 1;
    match.timer_secs = 462;
    match.has_time_limit = 1;
    match.time_limit_secs = 480;
    match.players = &p1;
    match.player_count = 1;

    melee_status_server_set_match(s, &match, 1000);
    melee_status_server_poll(s, 1016);

    uint8_t winners[1] = {1};
    melee_status_server_emit_match_ended(s, &match, winners, 1, "stocks");
    melee_status_server_emit_replay_saved(s, "/tmp/game.slp");
    melee_status_server_emit_restarting(s);

    /* Custom x.* state and events (MEP-2 Section 5.7). */
    assert(melee_status_server_set_custom(s, "session", "{\"spoof\":true}") == -1);
    assert(melee_status_server_set_custom(s, "x.tgg.demo", "{bad json") == -1);
    assert(melee_status_server_set_custom(s, "x.tgg.demo", "{\"score\":42}") == 0);
    assert(melee_status_server_set_custom(s, "x.tgg.demo", NULL) == 0);
    assert(melee_status_server_set_custom(s, "x.tgg.demo", "") == 0);

    assert(melee_status_server_emit_custom(s, "match_ended", "{}") == -1);
    assert(melee_status_server_emit_custom(s, "x.tgg.ping", "{bad") == -1);
    assert(melee_status_server_emit_custom(s, "x.tgg.ping", "{\"ok\":true}") == 0);
    assert(melee_status_server_emit_custom(s, "x.tgg.ping", NULL) == 0);
    assert(melee_status_server_emit_custom(s, "x.tgg.ping", "") == 0);

    melee_status_server_free(s);

    printf("melee_status C99 smoke OK\n");
    return 0;
}
