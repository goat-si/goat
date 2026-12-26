# Async Inbox Ask + Agent Self-Withdrawal Guidance

- **Topic:** `FEAT-ASYNC-INBOX-ASK-WITHDRAW-GUIDANCE` (Work Class C3)
- **Base:** `origin/goat2` (`926720eed4`)

## Summary

Standardized non-blocking Inbox decision/question asks (`request.ask { nonBlocking: true }`) and clean agent self-withdrawal (`handoff.withdraw`) across host dispatch, actor resolution, MCP tool catalog, and built-in session orchestration instructions.

## Changes

1. **Withdraw agent-opened `Question` requests with `item_id` + bidirectional mutual exclusion**
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/handoffs.rs`: Allowed `handoff.withdraw` for agent-opened (`origin == Some(RequestOrigin::Agent)`) thread-level (`run_id.is_none()`) `RequestKind::Question` requests carrying a timeline `item_id` (both blocking and `nonBlocking: true`). Tightened `origin` per owner ruling I-8 (absent origin means engine) and kept engine-owned (`run_id.is_some()`, runless session requests with `item.is_some()`, recovered restart `Message` questions, `origin: Engine`/`None`) and `RequestKind::Handoff` (browser tab / computer use) requests strictly non-withdrawable. Replaced unconditional `append` with a bounded `Host::append_if` CAS loop against `card_cursor`.
   - `crates/goat2-host-core/src/core/host_publish.rs`: Exposed `Host::append_if` as `pub` for sibling dispatch crate CAS writes.
   - `crates/goat2-host-core/src/core/actor/accept.rs` & `crates/goat2-host-core/src/core/actor/resolve.rs`: Re-checked under the thread write lock (`append_decided`) that every `LogEvent::RequestResolved` is still present in `fold.open_requests`, closing the reverse TOCTOU race against `handoff.withdraw` so exactly one resolution commits with zero spurious wakes.
   - `crates/goat2-host-core/src/bot/routing.rs`: Re-checked `fold.open_requests` in `routing::opened_inner` before inserting a route or waking a worker's parent thread.
   - `crates/goat2-host-mcp/src/mcp/handlers.rs` & `crates/goat2-host-mcp/src/mcp/core_signature_tests.rs`: Added `"handoff.withdraw"` to `PLAN_MODE_ASK_REPORT_PATHS` so Plan-mode threads that open `request.ask` can withdraw their own unanswered asks.
2. **`request.ask { nonBlocking: true }` idempotency & edge cases**
   - `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/attachments_requests.rs`: Added argument-equality validation (`idempotency_mismatch`) on `clientRequestId` reuse using `whole_log` lines directly (avoiding synchronous disk reads on async workers), and updated the `"resolved"` retry message so it no longer claims a newly posted ask.
3. **MCP tool catalog & built-in orchestration instructions**
   - `crates/goat2-host-mcp-catalog/src/registry.json` & `crates/goat2-host-mcp-catalog/src/catalog/core_extra.json`: Documented `nonBlocking: true` (decision/question, never approval), optional `expiresAt`, and `handoff.withdraw` across `request.ask`, `handoff.withdraw`, and `decision.request`.
   - `crates/goat2-host-ports/src/core/instructions.rs`, `crates/goat2-host-ports/src/core/instructions_framing.rs`, `crates/goat2-host-core/src/core/prompt_budget.json`, `crates/goat2-host-core/src/core/instructions_tests.rs`: Added `- Inbox:` rule gated strictly on `listed("request.ask")` and `listed("handoff.withdraw")`, tightened existing orchestration prose to stay under the `<= 2,000 B` (without Visuals) / `<= 2,400 B` (total) ceilings, and deduplicated repeated external-sender format literals in `instructions_framing.rs` with byte-identical output so `prompt-budget` dropped from 15,124 B to 14,910 B (cap 15,129 B).

## Independent Audits (PABCD)

- **Phase A Plan Audit** (`antigravity` / `gemini-4-neon`, `thought_level: "high"`): Identified 3 P1s (orchestration byte ceilings, `call_pipeline` vs direct `request.ask` idempotency contract, `handoff.withdraw` TOCTOU CAS) and 3 P2s (`origin: None` per I-8, Plan-mode `handoff.withdraw`, worker routing fast-withdraw race). All resolved before/during Phase B.
- **Phase C Code Review Round 1** (`antigravity` / `gemini-4-neon`, `thought_level: "high"`): Identified 1 P1 (reverse TOCTOU race in `Actor::resolve_inner` / `Actor::write_accepted`), 2 P2s (redundant sync disk read in `attachments_requests.rs`, concurrency + worker-routing test gaps), and 2 P3s (`cas_exhausted` reset on `None`, trailing `;` in `- Workspaces:`). All fixed.
- **Phase C Code Review Round 2** (`continueFrom`, `antigravity` / `gemini-4-neon`, `thought_level: "high"`): **APPROVE (0 P0, 0 P1)**.

## Verification

- Red -> green: initial 3 new tests in `process_and_async_ask_tests` failed before the fix (`InvalidRequest` on withdrawing blocking agent `Question` with `item_id`, `eng_untyped` accepted with `origin: None`, stale resolved retry message) and all 5 new tests pass after the fix.
- `cargo fmt --all -- --check`: PASS
- `cargo clippy -p goat2-host-mcp-dispatch -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-core -p goat2-host-ports --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-host-mcp-catalog`: PASS (43 passed, 0 failed)
- `cargo test -p goat2-host-mcp`: PASS (503 passed, 0 failed, 1 ignored); `core_signature_tests` re-run after R1 fixes: PASS (7 passed, 0 failed)
- `cargo test -p goat2-host-core --lib core::instructions`: PASS (34 passed, 0 failed)
- `cargo test -p goat2-host-mcp-dispatch --lib process_and_async_ask_tests`: PASS (10 passed, 0 failed, including 16-round concurrent withdraw/resolve race and worker fast-withdraw routing test)
- `cargo test -p goat2-host-mcp-dispatch --lib handoff_tests`: PASS (28 passed, 0 failed)
- `cargo test -p goat2-host-mcp-dispatch --lib mcp3b_contract_tests`: PASS
- `node scripts/mcp-catalog-codegen.ts --check`: PASS (in sync)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `prompt-budget`: 14,910 / 15,129 B (no ratchet increase)
- `NOT RUN:` Full workspace `cargo test --workspace`, `cargo clippy --workspace`, and `pnpm check:ratchets` (TypeScript `node_modules` not installed in this worktree; `ratchets-prompt-budget.ts` and `mcp-catalog-codegen.ts` ran directly).
