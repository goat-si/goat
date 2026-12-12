# Pen Hub-Aligned Dreaming Leader, Proactive Hub Sync, and Dreaming Quality

## Goal
1. Elect the Memory Dreaming leader in strict precedence: Active ControlPlane `fleet_home` -> Active ControlPlane Raft `leader_machine` -> verified Pen Hub founder (`mesh.json`, fail-closed `RemoteHubPendingBinding` until TOFU binding completes) -> deterministic fallback only when founder is unknown or revoked.
2. Ensure non-hub devices proactively synchronize memory with the Pen Hub on boot/Pen attach, peer connect, new TOFU binding, member reachability transitions, bounded periodic reconciliation (5 min), and off-hub `memory_dream_now`, while recording offline/dial/protocol errors instead of swallowing them.
3. Fix Memory Extractor, Taxonomy, Search, Vector Auto-Sync, and Dreaming Quality defects:
   - Unicode/Korean fact slug safety (no `fact:---------` collisions) and legacy degenerate key re-derivation.
   - Strict `src:user` vs `src:assistant` attribution (reject agent relay envelopes, `sender_thread_id.is_some()` inputs, and per-line quoted `Assistant:`/`Model:`/`Bot:` prefixes).
   - Reject low-signal Markdown fragments (`####`, trailing-colon intros, table rows, bare list digits).
   - Keep `MEMORY.md` within its 2,500-char L1 prompt slot by demoting oldest dream-owned unpinned bullets to L2 `## History` before admitting newer `src:user` rules.
   - Debounced background semantic vector sync after `memory.edit`/mutation paths so `semantic.staleFiles` clears automatically, plus punctuation-split frontmatter title search (`title: Name (Alias)`).
   - Real-run Dreaming defects A–E:
     - **A (`USER.md` pollution & L1 gate):** Token-boundary pronoun matching (`"저는 "` no longer matches inside `"브라우저는 "`, `"내 "` no longer matches `"안내 "`, `"my "` no longer matches `"economy "`), reject assistant self-narration / raw colloquial profanity / ultra-short fragments from `USER.md`, and honor `require_l1_approval` for `USER.md` additions.
     - **B (Junk playbooks):** Reject Korean auxiliary/stopword verb phrases (e.g., `"할 수 있는 방법"`) and long unstructured transcripts from minting garbage `playbooks/*.md` files.
     - **C (Incidental entity pollution):** Scrub inline code/paths/URLs, ignore CLI invocations (`<tool> exec`), require subject position/repetition/topic syntax on long notes for short single-word entity names, and use majority consensus across multi-bullet entries.
     - **D (Operating rules in `tasks/open.md`):** Exclude standing rules/policy dumps and metadata/owner ISO date stamps from `is_task`, and remove causal `"due to ..."` false positives.
     - **E (Tier 1/2 LLM Dreaming wiring & visibility):** Add person-only `HostSettings::memory_dream_authorized_providers` synced to `.dream/model_policy.json` (preserving empty fail-closed default), include single-file topic pages (`!is_family`) in Tier 1/2 semantic consolidation, wire `HostDreamProviderPool::active_provider_hint()` from `text_generation_model_selection`, bump semantic timeout to 60s with error logging, and surface `executedTier` + `fallbackReason` on `MemoryDreamReport`.

## Baseline & Audit Evidence
- Baseline commit: `origin/goat2` @ `14dc6e785b6` (2026-12-12).
- Inferred from reading code at `14dc6e785b6`:
  - `crates/goat2-host-mesh/src/memory/dream.rs`: `resolve_host_dream_leader` chose lexicographical `.min()` device ID when `ControlPlaneState::Disabled` and ignored `fleet_home` when `ControlPlaneState::Active`.
  - `crates/goat2-host-mesh/src/pen_links/usage.rs`: `sync_memory_all` discarded `sync_memory_peer` errors (`let _ = ...`), lacked offline short-circuit/timeout, and did not record peer sync failures.
  - `crates/goat2-host-core/src/core/host_services.rs`: `spawn_memory_sync_trigger_loop` reacted only to `LocalWrite`/`SyncNow` with no peer-connect/TOFU/periodic reconciliation; `HostDreamProviderPool` omitted `active_provider_hint()`; `HostDreamSemanticConsolidator` swallowed `generate_text` errors.
  - `crates/goat2-host-memory/src/memory/dream/topics.rs`: `is_user_profile_fact` used plain `.contains(...)` (allowing mid-word substring matches) and `topic_path_for_episodic` routed entire multi-bullet entries via first-match `find_map`.
  - `crates/goat2-host-memory/src/memory/dream/l1_plan.rs`: `USER.md` bypassed `opts.require_l1_approval`.
  - `crates/goat2-host-memory/src/memory/dream/transaction.rs`: single-file topic pages set `family: Some(...)`, causing `.filter(|p| p.family.is_none())` to exclude all L2 topic pages from Tier 1/2 semantic consolidation.
  - `crates/goat2-memory/src/taxonomy.rs`: `playbook_subject` sliced 3 tokens before Korean `방법`/`절차` without stopword filtering; `TaxonomyIndex::best_match` matched entity names anywhere in raw text including CLI commands; `is_task` treated `"due"`/`"must"` + any ISO date as a task.
  - `crates/goat2-host-memory/src/memory/dream/model_tier.rs`: `.dream/model_policy.json` defaulted fail-closed with empty `authorized_providers` and had no `HostSettings` wiring (previously recorded as P2 follow-up in `docs/design/devlog/2026-12-09-memory-v2-quality-dreaming.md`).

## Decisions
1. **Cryptographic Pen founder verification (`crates/goat2-mesh/src/pen/home.rs`)**: Verify `meshId = b32_lower(SHA-256(found_body)[..16])` and `card.nodeId = b32_lower(SHA-256(signPub)[..16])` directly from `<pen_dir>/mesh.json` so all fleet peers deterministically identify the same Pen Hub. Fail closed (`RemoteHubPendingBinding`) while remote Hub TOFU binding is pending to prevent split-brain dreaming.
2. **Fail-closed Tier 1 egress consent preserved (`crates/goat2-contracts/src/settings.rs`, `crates/goat2-host-ports/src/control/settings.rs`)**: `memory_dream_authorized_providers` defaults to `[]` and is strictly person-only (never agent-writable). When explicitly configured, it syncs into `<memory_root>/.dream/model_policy.json`; empty startup settings preserve any pre-existing manual `.dream/model_policy.json`.
3. **Pure Rust + generated contracts scope**: Zero UI visual changes (`apps/web`, `apps/mobile` untouched); generated contract artifacts updated via `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/pen-hub-dream-leader-and-memory-quality` | Pen Hub Dreaming & Memory Quality lane | Pen Hub leader, Hub sync, extractor/taxonomy/dreaming quality, Tier 1 settings wiring | in progress (2026-12-12) |

## Verification Proofs
- `scripts/disk-preflight.sh` -> ok (`351 GB free`, `kache 2.4.0` healthy).
- `cargo fmt --all -- --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` -> `ok, 57 crates, 0 without a layer, 0 layer violations`.
- `pnpm check:ratchets` -> exit 0 (`goat2-host-src-lines: 14353 / 14355`, `host-core-src-lines: 119802 / 119810`, zero regressions).
- `cargo clippy -p goat2-contracts -p goat2-mesh -p goat2-memory -p goat2-host-memory -p goat2-host-mesh -p goat2-host-ports -p goat2-host-ws -p goat2-host-cli -p goat2-host-core -p goat2-host --all-targets -- -D warnings` -> exit 0 (0 warnings).
- `cargo test -p goat2-contracts --test generated` -> 6 passed, 0 failed; `cargo test -p goat2-contracts` -> all unit (134) and integration tests passed.
- `cargo test -p goat2-mesh pen::home::tests` -> 3 passed, 0 failed.
- `TMPDIR=/private/tmp cargo test -p goat2-memory` -> 76/76 lib tests + `memory_v3_taxonomy` (15/15), `page_family_store` (4/4), `search_hangul` (6/6), `search_quality_v25` (4/4), `store_core` (9/9), `sync_lww_gc` (10/10) passed (`memory_v3_external::validation_refuses_unsafe_roots` has pre-existing macOS `/etc` symlink quirk unrelated to this branch).
- `TMPDIR=/private/tmp cargo test -p goat2-host-memory` -> 272 passed, 0 failed.
- `TMPDIR=/private/tmp cargo test -p goat2-host-mesh --lib -- pen_links memory::dream` -> 79 passed, 0 failed.
- `TMPDIR=/private/tmp cargo test -p goat2-host-ports control::settings` -> 3 passed, 0 failed.
- `TMPDIR=/private/tmp cargo test -p goat2-host-core --lib host_services` (1/1) & `native_skill_author_tests` (3/3) -> passed.
- `TMPDIR=/private/tmp cargo test -p goat2-host --lib pen_service` (23/23) & `--test remote_settings` (14/14) -> passed.
- `pnpm -r typecheck` -> all 19 workspace packages passed; `pnpm --filter @goat2/client test` -> 207 files / 2,001 tests passed.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `NOT RUN:` full workspace cross-platform CI (`scripts/ci-full.sh`, dispatched on `goat2` tip), mobile simulator build (zero `apps/mobile` production changes).

## Open Gaps
1. **Settings UI toggle for `memoryDreamAuthorizedProviders` (P2)**: Backend setting, person-only guard, `.dream/model_policy.json` sync, and `MemoryDreamReport` tier/fallback reporting are wired; a Settings UI picker can follow in a dedicated UI PR.
2. **LLM-based Tier 1 routing judgment (P2)**: Single-file topic pages now participate in Tier 1 semantic refinement, while deterministic taxonomy classification handles routing offline; moving Tier 1 from page polishing to routing adjudication can follow once Tier 1 telemetry is observed.
