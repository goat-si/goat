# ACP Skills/Probe Env, Media & Aside Deduplication

## Goal
Deduplicate skills/probe environment helpers, media plain-name/MIME checks, hand-rolled base64 decoding, and Unix-only private file writes across `goat2-engine-acp` and `goat2-aside-acp`, while fixing case-sensitive Windows env lookup in `grok_plan.rs`, tightening `fx_skills.rs` managed-root link checks to refuse all Windows reparse points via `private_fs::is_link_or_reparse_point`, and adding Windows owner-only DACL protection for lent images in `goat2-aside-acp/src/prompt.rs`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `4667088624` (2026-12-29).
- Work class: **C4** (security boundaries: Windows reparse-point check, Windows owner-only DACL private file write; crate dependency `base64.workspace = true` in `crates/goat2-aside-acp/Cargo.toml`).
- Research Gate (observed from code and `base64` 0.22.1 source before edits):
  - `base64::engine::DecodePaddingMode::Indifferent` permits partial padding (e.g. `"AA="`), which would regress `goat2-aside-acp`'s strict optional-padding contract. Dispatching on `data.ends_with('=')` between `general_purpose::STANDARD` and `general_purpose::STANDARD_NO_PAD` preserves optional canonical padding while rejecting partial padding and non-zero unused trailing bits (RFC 4648 canonical decoding, slightly stricter than the deleted hand-rolled decoder which ignored non-zero trailing bits).
  - `crate::probe::support::resolve_provider_probe_timeout` reads only from its `&BTreeMap<String, String>` parameter, so `grok_skills.rs` feeds it `launch_env_var(&context.launch_env, "GOAT_GROK_PROBE_TIMEOUT_MS")` to preserve host-env fallback and Windows case-insensitive lookup.
  - `goat2_engine_api::tool_media::image_mime_for_name` checks `stem.is_empty()` on a file name; `grok_media.rs` extracts the basename (`rsplit(['/', '\\']).next()`) before delegating so paths like `/tmp/out/.png` are rejected consistently with `tool_media`.
  - Adding `base64.workspace = true` to `crates/goat2-aside-acp/Cargo.toml` requires the single-line `"base64 0.22.1"` entry under `goat2-aside-acp` in `Cargo.lock` so `--locked` builds and CI pass.

## Decisions
1. **Shared `launch_env_var` (`crates/goat2-engine-acp/src/agents/skill_access.rs`)**: Added `pub(crate) fn launch_env_var(launch_env: &[(String, String)], name: &str) -> Option<String>` backed by `crate::process::same_env_name(..., cfg!(windows))` (last entry wins, host `std::env::var` fallback). Kept `launch_home(&BTreeMap<String, String>)` unchanged to avoid touching out-of-scope callers (`probe.rs`, `fx.rs`).
2. **Grok skills/plan env (`grok_skills.rs`, `grok_plan.rs`)**: Deleted `probe_timeout` and `lookup` in `grok_skills.rs`, reused `PROVIDER_PROBE_ENVIRONMENT` + `resolve_provider_probe_timeout`, kept `std::env::var_os` fallback in `child_var` for non-UTF-8 host `PATH`, and replaced `grok_plan.rs`'s case-sensitive `read` closure with `launch_env_var` (fixes Windows case-sensitive lookup for `HOME`/`USERPROFILE`/`GROK_HOME`).
3. **fx managed skills reparse-point check (`fx_skills.rs`)**: Deleted `fx_skills::is_link` and replaced both call sites with `goat2_engine_api::private_fs::is_link_or_reparse_point` (deduplication plus fail-closed refusal of all Windows reparse points, beyond Rust std's name-surrogate `is_symlink()` check). Left `parse_skill_metadata` and Zig frontmatter parsing untouched.
4. **Media name/MIME dedup (`antigravity_media.rs`, `grok_media.rs`)**: Replaced duplicated plain-name and raster extension checks with `goat2_engine_api::tool_media::{is_plain_name, image_mime_for_name}`, preserving video extensions (`mp4`, `m4v`, `webm`, `mov`) in `grok_media.rs` via `.or_else(...)`.
5. **Aside base64 & private file writes (`crates/goat2-aside-acp/`)**: Added `base64.workspace = true` (and corresponding 1-line `Cargo.lock` entry), deleted hand-rolled `decode_base64` in `media.rs` using `STANDARD` / `STANDARD_NO_PAD` with optional-padding and partial-padding regression tests, and deleted Unix-only `write_private` in `prompt.rs` in favor of `goat2_engine_api::private_fs::create_private_file` + `write_all` (adds Windows owner-only DACL).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or code SHA (date) |
|---|---|---|---|
| `feat/acp-dedup-skills-media-tools` | ACP dedup lane (skills/media/aside) | 9 scoped files + `Cargo.lock` (1L) + devlog | code `a27189b122` (2026-12-29) |

## Verification Proofs
- `scripts/disk-preflight.sh` -> exit 0 (observed 2026-12-29).
- `cargo fmt --all -- --check` -> exit 0 on `a27189b122` (observed 2026-12-29).
- `cargo test --locked -p goat2-engine-acp -p goat2-aside-acp` -> exit 0 on `a27189b122`, all test binaries passed with 0 failures (observed 2026-12-29).
- `cargo clippy --locked --all-targets -p goat2-engine-acp -p goat2-aside-acp -- -D warnings` -> exit 0 on `a27189b122`, 0 warnings (observed 2026-12-29).
- `pnpm check:ratchets` -> exit 0 on `a27189b122`, all ratchets PASS (observed 2026-12-29).
- `python3 scripts/check-layers.py --manifests` -> exit 0 on `a27189b122` (`80 crates, 0 without a layer, 0 layer violations`; observed 2026-12-29).
- `.dSYM` check (`target/debug/deps/*.dSYM`) -> `0` bundles (observed 2026-12-29).
- Replacement check (`rg`) -> `0` remaining definitions/consumers of deleted `probe_timeout`, `lookup`, `fx_skills::is_link`, `decode_base64`, `write_private` (observed 2026-12-29).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`) on `a27189b122` (observed 2026-12-29).
- Independent C-Gate pre-PR review (Codex `anthropic/claude-opus-5-6`, `high`, round 1 on `4667088624..a27189b122`) -> **`APPROVE`** (0 P0, 0 P1, 0 P2, 4 P3 doc/wording notes addressed in this devlog update; reported 2026-12-29).
- NOT RUN: Native Windows test execution for `fx_skills` reparse-point check and `goat2-aside-acp::prompt::tests::lend_writes_owner_only_private_image_files` (host OS is macOS; note Windows CI compiles/lints `goat2-aside-acp` and runs `goat2-engine-api::private_fs` tests, while `goat2-aside-acp` itself is not currently in `WINDOWS_TEST_CRATES`).

## Open Gaps
- None blocking. Ready for Stage 1 PR against `goat2` (coordinator batch-merge via `ci:train`; do not direct-merge).
