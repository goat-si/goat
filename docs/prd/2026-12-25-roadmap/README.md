# GOAT 2 Roadmap PRD — 2026-12-25 (P0 / P1 / P2)

> **Audited baseline:** `origin/goat2 @ e7168acd8a8a2929fe41827ebed43528faf96bf0` (PR `#7279`, 2026-12-25)  
> **Status 2027-01-02:** dated plan. The wave pull requests merged by 2026-12-27; the `Status` lines in the tier files name them and what is open. The summaries, shipped and in-flight lists below describe 2026-12-25. Live work is in [GitHub issues](https://github.com/goat-si/goat/issues) and the [backlog](../../backlog/README.md).  
> **Verification mode:** Static source inspection (`git show` / `git grep`) against `origin/goat2`. Runtime builds, tests, and hardware checks are tracked per implementation PR.  
> **Architecture guardrails:** Never raise ratchet caps in `scripts/ratchets.json`. Place new reusable host logic in `crates/goat2-host-kit` or cohesive domain crates to preserve `host-core-src-lines` (`88,000` cap) and `goat2-host-src-lines` (`8,000` cap) headroom.

---

## Document Map

| File | Tier | Count | Summary |
| --- | --- | ---: | --- |
| [`P0.md`](./P0.md) | **P0 — Critical / Blocking** | 8 | Release signing & hold guards, ACP temp/orphan cleanup, Phone curtain epoch & iOS remote pairing, cross-engine Claude 5.6 contract parity, SQLite bind-mount WAL guard, Live Voice v2 default cutover, bounded image decoding |
| [`P1.md`](./P1.md) | **P1 — Core / High** | 19 | ACP recovery, MCP OAuth CIMD/DCR & `SessionScope`, harness verification integrity & loop guards, M4A dictation & TTS prefetch, Telegram albums & automation safety, GitHub PR delta cache & redaction rules, Phone/CUA/Browser parity, Kani+TLA+ formal CI, Codex/Claude/Grok engine hardening, Artifacts P2–P4, Sandbox egress/AST, Connectors P2–P3 & M365/Miro, MCP elicitation/sampling, iOS extensions & cross-surface UX, Office search & skill watcher, Pen multi-relay HA & bot governance, CI/OTLP/CLI diagnostics, Desktop Stage/Updater UX |
| [`P2.md`](./P2.md) | **P2 — Backlog / Polish** | 10 groups | Mobile Rust consolidation & APK diet (`#6844`), daily web/desktop UX suite, floating companion & macOS Focus/rollout/notices, terminal/WASM/storage precision, security/CSP/browser polish, harness/memory backlog, Forge/CLI ergonomics, Android/Phone extras, structural ratchet burn-down, long-term opt-in architecture |

---

## Non-Duplication Boundary (Already Shipped or In Flight as of `e7168acd8a8`)

To keep parallel implementation lanes focused on genuine open work, this roadmap **excludes**:

### Recently Shipped on `origin/goat2` (`#7026`–`#7279`)
- Windows `mcp-keys.sqlite-wal` ACE hardening (`#7029`, `#7257`), Linux ACP terminal memory scopes (`#7031`), Claude 5.6 pricing & `2.1.355` in `goat2-engine-claude` (`#7030`)
- Public webhook ingress Stage 2 relay & Settings UI (`#7046`), signed `.g2dt` binary delta OTA across host/desktop/release (`#7049`)
- Desktop agent-tab permission lockdown, frozen covered window detection, macOS `AXWatchdog`/`AXDropdownSelector`/`AXClosedMenu`, `app.observe` delta, `app.findText`, Windows token ACL guard (`#7050`, `#7085`, `#7132`, `#7186`, `#7198`, `#7199`, `#7203`, `#7206`, `#7207`, `#7266`)
- Proactive main-bot briefing default-on (`#7053`), unified channel live progress for Telegram/Discord/Slack (`#7055`, `#7074`, `#7084`), keyword/web/feed watch & routine expiry (`#7172`)
- 3-OS sandbox repository control-file protection, `filesystemAsk`, `stream_redact`, macOS/Windows `allowLocalPorts` (`#7056`), E2EE sealed push backend & clients (`#7057`), web wake probe & adaptive terminal flow (`#7062`), host storage GC (`#7064`), WSL2 & offload UI (`#7075`)
- React Native app retirement (`#7118`, `#7142`), `host-core` & `goat2-host` headroom & `android-prod-reflection` `0` (`#7044`, `#7171`, `#7268`), multi-account 1–3 (`#7067`, `#7103`, `#7109`), cloud agents (`#7212`–`#7258`), Secret Vault core (`#7094`–`#7231`), sidebar Collapse/Expand all (`#7251`)

### In-Flight Pull Requests & Active Tracks (Avoid Overlapping Files)
- Theme Studio & inline marks (`#7254`, `#7252`, `#7281`, `#7270`)
- Media Studio options & gallery (`#7063`, `#7054`, `#7058`, `#7060`)
- Large-thread scale & external MCP job batching (`#7271`, perf lanes)
- Bot Home UI, links, autocomplete scale, bot list sort, cross-thread artifact links, Google OAuth setup, bot `@mention` tags (`#7272`, `#7277`, `#7278`, `#7280`, `#7282`, `#7183`, `#5939`)
- Installers/updaters (`#7259`, `#7260`, `#7263`, `#7265`, `#7273`, `#7283`), Phone Use QA polish (`#7274`), disk hygiene (`#7111`), draft owner review bundle (`#6526`)
- Open bug/feature tracks: `#7245` (auto account switch), `#7241` (`>64 KB` payload spill), `#7237` (bulk delete & update window), Secret Vault follow-ups

---

## Parallel Execution Waves (Conflict-Free Ownership)

| Wave | Lane ID | Priority | Scope Summary | Primary Owned Paths |
| --- | --- | --- | --- | --- |
| **Owner Gate** | `W1-P0-KEY` | P0 | ML-DSA-65 trust key, `GOAT2_STABLE_HOLD` drift guard, SignPath enforcement, official ADEMark host | `crates/goat2-host-service/src/update/`, `.github/workflows/goat2-{release,promote,rollback}.yml`, `scripts/bench/ademark/machines.json` |
| **Wave 1** | `W1-L1` | P0/P1 | ACP standalone `TMPDIR` & orphan GC, recovery variants, count quota | `crates/goat2-engine-acp/` |
| **Wave 1** | `W1-L2` | P1 | `rmcp 3.16`, MCP OAuth CIMD DCR, refresh lock, IPv6 loopback, `SessionScope` | `Cargo.toml`, `crates/goat2-contracts/src/skills_mcp.rs`, `crates/goat2-host-mcp/`, `crates/goat2-host-mcp-dispatch/`, `crates/goat2-host-ws/src/mcp_oauth_*` |
| **Wave 1** | `W1-L3` | P0/P1 | Verification receipt integrity, loop/markup guards, `DecisionPending` tool IDs, usage `accepted=false`, cross-engine Claude 5.6 parity | `crates/goat2-host-kit/`, `crates/goat2-contracts/src/decision.rs`, `crates/goat2-host-engines/src/providers/usage_ledger/`, `crates/goat2-engine-opencode/`, `crates/goat2-host-core/src/core/settle.rs` |
| **Wave 1** | `W1-L4` | P0/P1 | Live Voice v2 default cutover, `LiveV2Work` approval payload, `/stop` route, M4A decode, TTS prefetch, DTLS/grace | `crates/goat2-host-speech/`, `crates/goat2-contracts/src/live_voice_v2.rs`, `apps/web/src/voice/` |
| **Wave 1** | `W1-L5` | P0/P1 | SQLite bind-mount WAL guard, Telegram albums/draft/Slack Stop, attachment `O_NOFOLLOW`, scheduler hardening, turn-scoped Stop | `crates/goat2-host-channels/`, `crates/goat2-host-scheduler/`, `crates/goat2-host-ports/src/scheduled_tasks/`, `crates/goat2-contracts/src/subscribe/client_frame_workspace_turns.rs` |
| **Wave 1** | `W1-L6` | P0/P1 | GitHub PR `updatedAt` delta/stats cache, `.git/config.lock` retry, `otpauth://`/`ops_` redaction, bounded image decoders | `crates/goat2-host-forge/`, `packages/secret-redaction/`, `crates/goat2-secret-redaction/`, `crates/goat2-host-cua/src/cua/desktop/windows_confine.rs`, `crates/goat2-host-screen/src/direct_cdp/ops_live.rs` |
| **Wave 2** | `W2-L1`..`W2-L6` | P0/P1 | Phone Use hardening (`W2-L1`), Desktop CUA & `direct_cdp` parity (`W2-L2`), Kani+TLA+ CI (`W2-L3`), Codex/Claude/Grok engines (`W2-L4`), Artifacts P2–P4 (`W2-L5`), Sandbox egress proxy & AST policy (`W2-L6`) | See [`P1.md`](./P1.md) |
| **Wave 3** | `W3-L1`..`W3-L7` | P1 | Connectors P2–P3 & M365/Miro (`W3-L1`), MCP elicitation/sampling (`W3-L2`), iOS extensions & Bot UX (`W3-L3`), Office search & skill watcher (`W3-L4`), Pen HA & bot governance (`W3-L5`), CI/OTLP/CLI doctor (`W3-L6`), Desktop Stage & updater UX (`W3-L7`) | See [`P1.md`](./P1.md) |
| **Wave 4** | `P2-01`..`P2-10` | P2 | Native mobile diet, daily UX, floating companion, terminal/WASM precision, security/browser polish, ecosystem backlog | See [`P2.md`](./P2.md) |
