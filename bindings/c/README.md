# melee-status C99 ABI

Drop-in C99 / C++17 bindings (`melee_status.h`) for publishing **MEP-2 (Melee Game Status Protocol)** from C/C++ ports, emulators, and bridges with zero custom socket or JSON boilerplate.

## Build from source

```sh
cargo build --release --locked -p melee-status-c
```

Produces `target/release/libmelee_status.{a,so,dylib}` (or `melee_status.{lib,dll}` on Windows) alongside `include/melee_status.h`.
