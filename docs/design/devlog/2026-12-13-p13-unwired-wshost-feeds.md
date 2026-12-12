# P13: required WsHost feeds

Base: `868bcae59b7c62c678e97236722f6f97f0fc9038` (`origin/goat2`). WP2 plan and A-Gate: `docs/design/devlog/2026-12-13-p13-ratchet-burn.md` at `56fd4f70f9a5c3c83b5295d20557757f4efdc319`.

`crates/goat2-host-ports/src/api.rs` requires attention, project-clone, settings and host-status watches; project watching keeps the forge error result. The product host already provided these watches. Missing settings was possible only on a test double; computer use still checks its setting and the live-access fence. Fleet usage still checks its capability. Inbox recovery and phone availability remain optional.

Test hosts provide explicit receivers; wrappers around a real host forward to it. The fake-only `attention_without_a_feed_is_refused_with_its_sub_id` test was removed, and the attention case was removed from `inbox_without_a_feed_is_refused_with_its_sub_id`; that test still verifies inbox refusal. No refusal was reworded. `scripts/ratchets.json` lowers the unwired ceiling to 27.

## Verification in progress

- `scripts/disk-preflight.sh`: exit 0; 317 GB free.
- `CI=true pnpm install --frozen-lockfile`: exit 0.
- `pnpm check:ratchets`: exit 0; unwired 27/27; host facade 14354/14355.
- `cargo fmt --all --check`: exit 0 after test-wrapper forwarding.
- `cargo check --workspace --all-targets --locked`: exit 0; wrapper forwarding changed while compiling; rerun required.
- `RUST_TEST_THREADS=4 cargo clippy --no-deps -p goat2-host-ports -p goat2-host-ws -p goat2-host-core -p goat2-host -p goat2-host-bot -p goat2-host-mcp-dispatch --all-targets --locked -- -D warnings`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0, 0 findings (before commit; rerun on the committed diff).
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ports`: exit 0; 240 passed, 0 failed, 0 ignored.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ws`: exit 0; 424 passed, 0 failed, 1 ignored.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core`: interrupted (exit 130) during compilation after 1-minute load rose to 30.99 on 18 cores; no result.
- NOT RUN: remaining Rust test suites pending; PART1.md requires waiting for load below core count.
