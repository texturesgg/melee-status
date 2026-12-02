# AGENTS.md

Standalone MIT-licensed Rust crate (`texturesgg/melee-status`) implementing
**MEP-2 (Melee Game Status Protocol)**: typed NDJSON framing, canonical Melee
character/stage slug tables, non-blocking read-only local status server &
subscriber client, and an optional loopback HTTP SSE bridge for OBS Browser
Sources.

## Policy

- License: MIT (`Saavylab LLC`). Keep the crate standalone and client-agnostic
  with zero client-, port-, or catalog-specific keys or dependencies.
- Privacy & security: strictly read-only (hosts ignore inbound observer bytes),
  local-only (`0700` dir / `0600` socket on POSIX; loopback-only TCP/SSE), and
  no secrets or unredacted private lobby codes on default streams.
- Changes land via branch + PR (agents may merge once CI is green) or direct
  commits to `main` after local checks pass.
- `v*` release tags and registry publishing are owner-only.

## Verification

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo clippy --locked --no-default-features --all-targets -- -D warnings
cargo clippy --locked --no-default-features --target wasm32-unknown-unknown -- -D warnings
cargo test --locked
cargo test --locked --all-features
cargo test --locked --no-default-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --all-features
cargo package --locked
```
