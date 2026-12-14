# 2026-12-14 — Personal Extensible Bot Connectors (Phase 1)

- **Baseline:** `origin/goat2` @ `e57b5f3a47f`
- **Class:** C4 (OAuth 2.1, cross-machine Pen 2 proxy, prompt-injection defense, bot tool scoping, public contracts, secret redaction/sealing, Web/Desktop + Mobile UI)
- **Status:** In Progress — Phase B (Unit 1: Contracts + `crates/goat2-host-connectors`)

## Decisions Locked
- **D1 (Crate extraction):** New Layer-3 crate `crates/goat2-host-connectors` (trait-driven inversion of control, zero upward dep on L5 `goat2-host-mcp`), re-exported via `crates/goat2-host-ports` so `goat2-host-core` adds 0 internal crate deps (34/34), 0 `Inner` fields (50/50), and minimal net lines; `goat2-host/src` adds `+0` lines; `prompt-budget` adds `+0` bytes.
- **D2 (Phase 2 non-Turing boundary):** Phase 2 declarative recipe metadata (`generic-rest-api-key`, `inbound-outbound-webhook`, `smart-home-rest`) stays strictly non-Turing metadata-only (zero JS/Wasm sandbox, zero dead UI stubs).
- **D3 (1st-party OAuth 2.1 + open catalog):** Explicit pre-registered/BYO Client ID → SEP-991 CIMD (only when host CIMD metadata URL is configured & verified) → RFC 7591 DCR; separate response caps (`256 KiB` token/metadata, `1 MiB` DCR, `16 MiB` gateway stream); multi-account OAuth keys separated from server identity; `-32001` batch-aware re-auth classification; registered mobile app deep-link schemes (`goat2`, `goat2-dev`, `goat2-preview`).
- **D4 (Draft-by-default + indirect injection hard block):** Agent-installed connectors persist `enabled: false` (`PendingApproval`) with an immutable `approval_hash` and a human-only approval record (rejected by `decision.answer` and agent RPCs). Host `RunProvenanceTracker` + `TurnProvenanceGuard` hard-refuses (`install_requires_user_decision`) any untrusted or unknown turn provenance; zero network or process side effects occur before human approval.
- **D5 (Read-only always-allow + 4-tuple StandingGrant + Email Draft→Send):** Preserves `mcp_write_tools_always_allow = false` (unverified `readOnlyHint` not trusted). External sends require per-call human consent or 4-tuple `(account_id, connector_id, action, recipient_or_target)` standing grant without wildcards. Email Draft→Send approval (binding To/Cc/Bcc/Subject/Body/Attachments and resolved draft contents) is enforced before `FullAccess` and `StandingGrant`; permanent email deletion is unconditionally hard-blocked.

## Unit Checklist
- [x] Gate D-1: Design Auditor PASS (0 P0/P1, v4 spec SHA-256 `739ada1fa51c`, R1–R4 resolved all 8 P1s and P2/P3 items)
- [ ] Unit 1: `goat2-contracts` + `packages/contracts-rs` + `crates/goat2-host-connectors`
- [ ] Unit 2: `bot/tools.rs` scoped unblock + OAuth 2.1 hardening + Pen 2 `/peer/mcp/proxy/{id}` + 3-form streaming redaction & fail-closed keychain sealing
- [ ] Unit 3: 10 `connector.*` MCP tools + `RunProvenanceTracker` / `TurnProvenanceGuard` + `ApprovalOrigin`
- [ ] Unit 4: Web/Desktop Unified Connectors Hub + `ToolsCard` + Approval Cards + Mobile `Settings → Connectors` (via owner-phone router)
- [ ] Gate D-2: Design Auditor visual/UX audit PASS (Light & Dark captures)
- [ ] Phase C: Independent Code Auditor #1 + Cross-Model Code Auditor #2 PASS on final HEAD

## Audit & Verification Log
- Baseline `pnpm check:ratchets` on `e57b5f3a47f`: PASS (tight ceilings: `host-core-internal-deps` 34/34, `host-core-inner-fields` 50/50, `prompt-budget` 15,090/15,129, `react-effect-hooks` 139/139, `react-effect-hooks-justified` 395/395, `web-components-dir-files` 711/711).
- Gate D-1 (Design Auditor `codex / gpt-6.3-astra`, `reasoningEffort: high`, `serviceTier: default`): PASS (0 P0 / 0 P1) in Round 4 on v4 spec (`739ada1fa51c`). All 8 R1 P1s resolved prior to production code.
- `NOT RUN:` iOS Simulator Release Hermes verification (queued for simulator verification lane after final HEAD handoff).
