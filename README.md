# melee-status

Clean-room Rust reference implementation of **MEP-2 (Melee Game Status Protocol)** — a small, client-agnostic, strictly **read-only** local NDJSON status stream for *Super Smash Bros. Melee* ports, emulators, OBS overlays, Discord Rich Presence, and tournament auto-reporters.

`melee-status` is MIT-licensed, zero-`unsafe` by default (`#![forbid(unsafe_code)]` on all Rust core modules), and has minimal dependencies (`serde`, `serde_json`, `thiserror` only — no async runtime or C dependencies).

## Features

- **MEP-2 v1 typed NDJSON schema**: `hello`, `state` (`session`, `online`, `match`, `replay`), and one-shot `event` (`match_ended`, `replay_saved`, `restarting`), with forward-compatible parsing of unknown types/topics/events/fields and strict `16 KiB` line limits.
- **Canonical Melee IDs & slugs**: built-in lookup helpers mapping external CSS character IDs (`CKIND_*`, matching `.slp`) and stage IDs (`stkind`) to stable lowercase slugs (`fox`, `battlefield`, etc.).
- **Smart throttling (`StatusTracker`)**: emits structural changes immediately (activity, stocks, pause, stage, players) and coalesces continuous numeric changes (`percent`, `timer_secs`, `frame`) to `<= 4 Hz` (250 ms).
- **Local discovery & non-blocking read-only server (`transport` feature, default on)**:
  - Publishes/discovers `$XDG_RUNTIME_DIR/melee-status/<pid>.json` (Linux), `$TMPDIR/melee-status/<pid>.json` (macOS), or `%LOCALAPPDATA%\melee-status\<pid>.json` (Windows).
  - Streams over Unix domain sockets (`0600`) on POSIX and loopback-only TCP (`127.0.0.1`) on Windows, ignoring inbound bytes, capping observers at 16, and never stalling 60fps gameplay.
  - Enforces loopback-only validation on `tcp` descriptors and `MELEE_STATUS_PUSH`.
- **Optional CLI & OBS Browser Source overlay + SSE bridge (`cli` feature)**:
  - `melee-status list` — list running MEP-2 hosts.
  - `melee-status watch` — stream live status updates from a running host.
  - `melee-status obs [--port 17501]` — serves a ready-to-use transparent OBS Browser Source scoreboard overlay at `http://127.0.0.1:17501/` ([`examples/obs-overlay.html`](examples/obs-overlay.html)) and the raw Server-Sent Events stream at `http://127.0.0.1:17501/events`.
- **WASM-friendly core**: `--no-default-features` compiles cleanly to `wasm32-unknown-unknown`.
- **C99 / C++17 ABI (`bindings/c` & `c-api` feature)**: drop-in `melee_status.h` (using explicit `uint8_t` flags — safe under `-Dbool=int`) + static/shared archives (`libmelee_status.a/.so/.dylib`, `melee_status.lib/.dll`), plus `melee_status::export_c_api!()` for Rust-bundling hosts.

## Install

```sh
cargo add melee-status
```

Or install the CLI + OBS bridge:

```sh
cargo install melee-status --features cli
```

## Quick example

```rust,no_run
use melee_status::{StatusClient, discover_instances};

for desc in discover_instances()? {
    println!("Found {} {} (pid {})", desc.host.name, desc.host.version, desc.pid);
    let mut client = StatusClient::connect(&desc)?;
    while let Some(msg) = client.next_message()? {
        println!("{msg:?}");
    }
}
# Ok::<(), melee_status::Error>(())
```

## License

MIT — see [LICENSE](LICENSE).
