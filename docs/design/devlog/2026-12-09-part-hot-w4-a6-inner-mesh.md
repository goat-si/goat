# PART HOT W4 lane A6: `Inner.mesh` sub-struct

## Goal
Lane A6 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 18 Mesh fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `MeshState` owned by `core/host_mesh.rs`, with its four locks private
to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `762b1efcaf` (A5 #4665 landed). `PART_HOT_W4_measure.py inner`: 100 fields, 44 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved: `fleet_work live_heads machine remote_links pen_service control_plane overflow_trigger pen_links
  fleet_observers remote_dispatch ssh_transport ssh_connector identity_probes goat_probe code_joins phones identity_alerts
  lan` (the script's Mesh tag), declared in their old relative order. Locks: `fleet_work`, `live_heads`, `pen_links`,
  `ssh_transport`.
- Plain fields get reference accessors (`inner.mesh.remote_dispatch()`, `inner.mesh.phones()`, ...); accessors used only
  inside `core/` are `pub(super)`, the rest `pub(crate)`.
- `fleet_work` / `live_heads`: `with_fleet_work(f)` and `with_live_heads(f)` take the lock with the old
  `.expect(..)`, run `f` and drop the guard when it returns. In `core/host_background.rs` the card task's blocks that
  returned from the loop under the guard now return `None` from the closure and the task returns in a `let ... else`,
  so every guard covers the same work as before.
- `pen_links` (a slot the Pen service in `goat2-host` fills through `Host::pen_links_slot`): `pen_links()` replaces
  `.lock().unwrap_or_else(|p| p.into_inner()).clone()`, `pen_links_expect()` the 15 `.lock().expect("pen links").clone()`
  sites (poison still panics there), and `with_pen_links(f)` the sites that worked on the links under the guard
  (`control/machine.rs`, `mcp/host_status.rs`, `mcp/remote_dispatch/{remote_list,remote_launch}.rs`,
  `core/commands.rs`). `pen_links_slot()` hands out the shared `Arc` only where it is kept or passed on: the facade, the
  peer dialer, the search client, the fleet observer guard and functions that take the slot.
- `ssh_transport`: `ssh_transport()` / `set_ssh_transport(t)` with the old poison handling.
- `MeshState::new(&opts.data_dir, pen_links)` runs the old initialisers in the old order at the old place in the `Inner`
  literal (`core/host_open.rs`); `lan: Default::default()` moved up from later in the literal, a pure default.
- Drop order: `mesh` sits where `fleet_work` was. The three Mesh types with a `Drop` (`RemoteLinks`, `PenLinks`,
  `RemoteDispatchService`) were all between `pressure` and `fleet_updater` and still drop there; only `phones`,
  `identity_alerts` and `lan` (no `Drop`) now drop a few fields earlier.
- `docs/lanes/PART_HOT_W4_measure.py`: the `mesh` handle is added to the Mesh tag. `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a6_inner_mesh` | PART_HOT W4 lane A6 | MeshState sub-struct | see PR |

## Verification Proofs
Observed on the code commit `190ca11b2b`:
- `PART_HOT_W4_measure.py inner`: 83 fields (100 - 18 + 1), 40 Mutex/RwLock (44 - 4), 0 `pub`.
- `PART_HOT_W4_measure.py locks`: 112 fns taking an Inner lock, 22 pairs, 15 cross-domain. Against base, the only
  difference is the Mesh-internal `fleet_work + live_heads` pair (`core/host_background.rs`), whose locks are no longer
  `Inner` fields; that function still takes them one after the other in the same order. The 15 cross-domain pairs are
  identical.
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- \`cargo test -p goat2-host-core --lib --locked\`: 1445 passed, 0 failed, 3 ignored. \`cargo test -p goat2-host --lib --locked\`:
  109 passed, 0 failed.
- \`pnpm check:ratchets\` exit 0 (\`host-core-inner-fields\` 83 / 143, \`host-core-inner-locks\` 40 / 54, LOWERABLE, not lowered);
  \`node scripts/check-discipline.ts origin/goat2 HEAD\` 0 findings.
- Review: Grok 4.7 (read-only, one round) APPROVE, no findings.
- NOT RUN: \`cargo test --workspace\`, macOS/Windows builds (platform-neutral moves).
