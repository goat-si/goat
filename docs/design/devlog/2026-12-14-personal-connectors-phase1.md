# 2026-12-14 — Personal Extensible Bot Connectors (Phase 1)

- **Baseline:** `origin/goat2` @ `e57b5f3a47f`
- **Class:** C4 (OAuth 2.1, cross-machine Pen 2 proxy, prompt-injection defense, bot tool scoping, public contracts, secret redaction/sealing, Web/Desktop + Mobile UI)
- **Status:** Phase C — Ready for Final Dual Code Audit Sign-Off & PR Handoff

## Decisions Locked
- **D1 (Crate extraction):** New Layer-3 crate `crates/goat2-host-connectors` (trait-driven inversion of control, zero upward dep on L5 `goat2-host-mcp`), re-exported via `crates/goat2-host-ports` so `goat2-host-core` adds 0 internal crate deps (34/34), 0 `Inner` fields (50/50), and stays within `host-core-src-lines` (`91,494 / 91,495`); `goat2-host/src` adds `+0` lines; `prompt-budget` stays within ceiling.
- **D2 (Phase 2 non-Turing boundary):** Phase 2 declarative recipe metadata (`generic-rest-api-key`, `inbound-outbound-webhook`, `smart-home-rest`) stays strictly non-Turing metadata-only (zero JS/Wasm sandbox, zero dead UI stubs).
- **D3 (1st-party OAuth 2.1 + open catalog):** Explicit pre-registered/BYO Client ID → SEP-991 CIMD (only when host CIMD metadata URL is configured & verified) → RFC 7591 DCR; separate response caps (`256 KiB` token/metadata, `1 MiB` DCR/aux, `16 MiB` gateway stream); multi-account OAuth keys separated from server identity; `-32001` batch-aware re-auth classification; registered mobile app deep-link schemes (`goat2`, `goat2-dev`, `goat2-preview`).
- **D4 (Draft-by-default + indirect injection hard block):** Agent-installed connectors persist `enabled: false` (`PendingApproval`) with an immutable `approval_hash`, frozen draft manifest, and a human-only approval record (rejected by `decision.answer` and agent RPCs). Host `RunProvenanceTracker` + `TurnProvenanceGuard` (using `is_person_composed`, recalled-memory, external-skill, and steer taint) hard-refuses (`install_requires_user_decision`) any untrusted or unknown turn provenance; `connector.uninstall` never revokes/deletes directly from an agent tool call and opens a durable owner decision pointing to Settings → Connectors; zero network or process side effects occur before human approval.
- **D5 (Read-only always-allow + 4-tuple StandingGrant + Email Draft→Send):** Preserves `mcp_write_tools_always_allow = false` (unverified `readOnlyHint` not trusted; strict host read-only verb allowlist). External sends require per-call human consent or 4-tuple `(account_id, connector_id, action, recipient_or_target)` standing grant without wildcards. Email Draft→Send approval (resolving live upstream draft via `get_draft` with `messageFormat: FULL_CONTENT`, binding To/Cc/Bcc/Subject/Body/Attachments, re-checking draft hash before dispatch, atomic single-use receipt consumption) is enforced before `FullAccess` and `StandingGrant`; permanent email deletion is unconditionally hard-blocked.

## Unit Checklist
- [x] Gate D-1: Design Auditor PASS (0 P0/P1, v4 spec SHA-256 `739ada1fa51c`, R1–R4 resolved all 8 P1s and P2/P3 items)
- [x] Unit 1: `goat2-contracts` + `packages/contracts-rs` + `crates/goat2-host-connectors`
- [x] Unit 2: `bot/tools.rs` scoped unblock + OAuth 2.1 hardening + Pen 2 `/peer/mcp/proxy/{id}` + 3-form UTF-8-safe streaming redaction & fail-closed keychain sealing
- [x] Unit 3: 10 `connector.*` MCP tools + `RunProvenanceTracker` / `TurnProvenanceGuard` + `ApprovalOrigin`
- [x] Unit 4: Web/Desktop Unified Connectors Hub + `ToolsCard` + Approval Cards + Mobile `Settings → Connectors` (via owner-phone router)
- [x] Gate D-2: Design Auditor visual/UX audit PASS (R6 on `a09d4f2161d`, 0 P0 / 0 P1, 8 Light & Dark 1280×900 Playwright captures reviewed)
- [ ] Phase C: Independent Code Auditor #1 (`gpt-6.3-astra`) + Cross-Model Code Auditor #2 (`xai/grok-4.7`) PASS on final HEAD

## Audit & Verification Log
- Gate D-1 (Design Auditor `codex / gpt-6.3-astra`, `reasoningEffort: high`, `serviceTier: default`): PASS (0 P0 / 0 P1) in Round 4 on v4 spec (`739ada1fa51c`).
- Gate D-2 (Design Auditor `codex / gpt-6.3-astra`, `reasoningEffort: high`, `serviceTier: default`): PASS (0 P0 / 0 P1) in Round 6 on `a09d4f2161d`.
- Phase C Code Auditor #2 (`codex / xai/grok-4.7`): PASS (0 P0 / 0 P1 / 0 P2 / 2 P3) on `1bc59d735da` (re-verifying on exact final HEAD after closing Code Auditor #1 R3 P1s).
- Fresh local verification after Phase C R3 P1 fixes:
  - `cargo test --locked -p goat2-contracts --test generated`: 6 passed, 0 failed (`packages/contracts-rs` in sync).
  - `cargo test --locked -p goat2-host-connectors --lib`: 5 passed, 0 failed.
  - `cargo test --locked -p goat2-host-secrets --lib mcp_oauth`: 10 passed, 0 failed.
  - `cargo test --locked -p goat2-host-mcp --lib oauth::tests`: 49 passed, 0 failed.
  - `cargo test --locked -p goat2-host-ws --lib connectors_http`: 1 passed, 0 failed.
  - `cargo test --locked -p goat2-host-mcp-dispatch --lib core::mcp_ops::connectors`: 1 passed, 0 failed.
  - `cargo clippy --locked -p goat2-host-connectors -p goat2-host-secrets -p goat2-host-ports -p goat2-host-channels -p goat2-host-mcp -p goat2-host-ws -p goat2-host-mcp-dispatch --all-targets -- -D warnings`: 0 warnings.
  - `pnpm check:ratchets`: ALL 55/55 PASS (`host-core-src-lines: 91,494 / 91,495`, `mcp-catalog-codegen: in sync`, `check-layers: 0 violations`).
  - `pnpm --filter @goat2/web exec vitest run src/settings/connectors/ConnectorsHubSection.test.tsx src/settings/bot/ToolsCard.test.tsx`: 12 passed, 0 failed; `pnpm --filter @goat2/web typecheck`: 0 errors.
  - `pnpm --filter @goat/mobile exec vitest run --maxWorkers=6 src/features/settings/SettingsConnectorsRouteScreen.test.ts src/i18n/catalogs.test.ts src/colorClassCoverage.test.ts`: 21 passed, 0 failed; `pnpm --filter @goat/mobile exec tsc --noEmit`: 0 errors.
- `NOT RUN:` iOS Simulator Release Hermes verification (mobile UI/runtime changed; queued for coordinator simulator lane on exact final HEAD before merge).
- `NOT RUN:` Native Windows compilation/tests (verified `#[cfg(unix)]` / Windows cfg hygiene via static review and clippy on macOS).
