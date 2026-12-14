# Terminal protocol parity T3

## Goal and plan

Negotiate size control on the shared hc attach, preserve guarded resize order and expose leadership. Carry sanitized program snapshots and clears through the existing terminal status route. Keep per-watch state in the shared client and web atom. Retry only transient core failures within a bounded budget. Verify with fake-core streams, legacy and new contract round trips, client tests, the three affected Rust suites, workspace gates and independent diff review.

## Baseline and audit

- Base `deb3338fc8a7ea8a227ad40689290041c0c198ba`. The writer already shuts down pending calls and aborts the reader. Home-directory fallback and permission mapping already exist.
- `crates/goat2-host-ws/src/ws/remote_panel/stream/panel_stream.rs:535` limits terminal frame names. Extend status in place. A status without program state clears the snapshot.
- GOAT 1 `916b5ccc1b2` at `apps/server/src/terminal/Manager.ts:2736-2756` tracks viewer grids. GOAT 2 shares one core attach among its viewers, so leadership is relative to that attach.
