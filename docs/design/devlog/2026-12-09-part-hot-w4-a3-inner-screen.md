# PART HOT W4 lane A3: `Inner.screen` sub-struct

## Goal
Lane A3 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 14 Screen fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `ScreenState` owned by `core/host_screen.rs`, with its 2 locks
private to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `0e9bd65fba` (A2 #4658, B1b #4657 and lane R #4652 landed). `PART_HOT_W4_measure.py inner`: 133 fields,
  52 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved: `screen cell_journals site_notes ephemeral_scripts sandbox_probe screen_relay tab_port browser_preview_frames
  devices cursor cursor_phases computer_use_state computer_use_control_lock computer_use_stop_clock` (the script's Screen tag),
  declared in their old relative order. Accessors keep the field names, except the supervisor (`inner.screen.supervisor()`,
  since `inner.screen.screen()` reads badly).
- `ScreenState` and `Inner.screen` are `pub(crate)`: `supervisor`, `cell_journals`, `screen_relay`, `tab_port`, `devices`
  and `computer_use_state` were already `pub(crate)` and are read from `thread_actions`, `mcp`, `control`, `bot` and
  `screen` tests; those six accessors are `pub(crate)`, the other six `pub(super)`. Every accessor returns a reference.
- Locks: `computer_use_control_lock` and `computer_use_stop_clock` (and `EmergencyStopClock`, now private) are only taken in
  `host_screen.rs`. The code that takes them moved there verbatim: `ActiveStopGuard`, `ActiveResumeGuard`,
  `Host::emergency_stop_computer_use` and `Host::resume_computer_use_emergency_stop` (from `core/commands/computer_use.rs`)
  and the app engine control state observer (from `Host::open` in `core/host_open.rs`, now
  `host_screen::attach_app_engine_observer(&host)` at the same point). Only field paths changed inside them; every guard
  scope and the order (stop clock, publish, control lock, stop clock) are as before.
- `ScreenState::new` takes the same locals `Host::open` built and builds the empty values (`ephemeral_scripts`, the two
  locks) itself. The Supervisor expression stays inline as its first argument, so it is still evaluated at the old
  `screen:` position, before `tab_port`, `site_notes`, `cursor_phases` and `computer_use_state` are moved.
- Drop order: `screen` sits where the old `screen` field was, so `devices`, `cursor`, `cursor_phases` and the three
  `computer_use_*` fields now drop before `waiters` .. `lan` instead of after. All are `Arc`s or plain values whose
  `Drop` (`DeviceService`: abort its own idle and presence tasks; watch sender: close its receivers) reaches no other
  `Inner` field, and shutdown stops devices explicitly (`host_lifecycle.rs`, `devices().shutdown_all()`) before `Inner` drops.
- `docs/lanes/PART_HOT_W4_measure.py` unchanged: its Screen tag already names `screen`, which is now the handle.
  `scripts/ratchets.json` untouched (lowered after the A train).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a3_inner_screen` | PART_HOT W4 lane A3 | ScreenState sub-struct | see PR |

## Verification Proofs
Observed on the code tip:
- `PART_HOT_W4_measure.py inner`: 120 fields (133 - 14 + 1), 50 Mutex/RwLock (52 - 2), 0 `pub`.
- `PART_HOT_W4_measure.py locks`: 23 pairs, 15 cross-domain; the pair set is identical to base once the `e.g.` file is
  stripped. "fns taking an Inner lock" 129 -> 127: the stop and resume functions took `computer_use_control_lock`, which is
  no longer an `Inner` field. Neither Screen lock ever paired with a lock of another domain.
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1476 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib --locked`: 109 passed, 0 failed.
- `pnpm check:ratchets` exit 0 (`host-core-inner-fields` 120 / 143, `host-core-inner-locks` 50 / 54, LOWERABLE, not lowered here);
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Review: Grok 4.7 (read-only, one round) APPROVE, no findings.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds (platform-neutral moves).
