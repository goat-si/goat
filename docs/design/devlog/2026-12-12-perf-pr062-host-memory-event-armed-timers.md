# Host memory idle timers

Base: `bb25a0a15b3414e254ce72c8082e48d9c47f96e8`. This is a partial slice: the memory service as a whole is not yet 0 Hz idle.

| Loop | Before | After / limitation |
|---|---|---|
| Model idle reaper | Polls every 30 s even when unloaded | Sleeps until the loaded model's idle deadline; watches state and use. Failed backend retry still polls because the backend exposes only a boolean retry predicate. |
| Dream scheduler | Periodic collection even with no known work | Unchanged: `DreamTurnSource` is a pull-only public source with no change event. Removing the tick can miss source changes. |
| Transactional dream scheduler | Periodic checks even with no work | Unchanged: eligibility depends on durable cursor, leadership and settings; their complete wake sources and deadlines need to be wired together. |
| Periodic GC | 60 s checks | Unchanged: `crates/goat2-memory/src/compaction.rs` also requires inbox expiry and an hourly idle sweep for time-based sync GC. Deadline and mutation signals must cover these before polling can be removed safely. |
| Status debounce | Waits on `Notify`, then sleeps only after a change | Already event-armed, unchanged. |
| Stage and semantic subscribers | Wait on watch changes | Already event-armed, unchanged. |

The paused-clock `idle_reaper_does_not_tick_when_unloaded` test measured 120 ticks in one idle hour on the base implementation and 0 after the change. The existing unload test also checks that use extends the deadline and the model unloads at the new deadline. Existing helper recovery coverage remains in place.

NOT RUN: paused-clock wake counts for the unchanged dream and GC loops; no claim of overall idle 0 Hz.
NOT RUN: cross-platform post-merge host validation; this branch is not merged.

Validation on the changed code:

- `cargo test -p goat2-host-memory`: 255 passed, 0 failed; doc tests 0.
- `cargo clippy -p goat2-host-memory --all-targets -- -D warnings`: finished successfully.
- `cargo fmt --check -p goat2-host-memory`: exit 0.
- `pnpm check:ratchets`: exit 0.
- Public signatures were not changed, so reverse-dependent checks were not required.
