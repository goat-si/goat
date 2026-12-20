# Linux PSI Host Pressure, Speech STT Catalog Refresh, and Owner/Repo Forge Account Routing

## Goal
Deliver two disjoint P1 upgrades on `origin/goat2` (`a468adbc3d59c2c8c3e689b3cc3305157636627c`) with zero regressions, zero ratchet ceiling raises, and `+0L` in `crates/goat2-host/`:

1. **Linux `inactive_file` + cgroup v2 PSI host pressure correction (`goat2-fleet`, `goat2-host-kit`):**
   - Add a pure, cross-platform testable Linux procfs and cgroup v2 pressure reader (`LinuxPressureReader`, `FsLinuxPressureReader`, `FixtureLinuxPressureReader`) in `crates/goat2-fleet/src/linux_pressure.rs`.
   - Parse `/proc/meminfo` with saturating arithmetic and reclaimable-cache fallback (`MemFree + Inactive(file) + SReclaimable`, or `Buffers + Cached` when `Inactive(file)` is absent) when `MemAvailable:` is missing.
   - Parse Linux CPU PSI (`CpuPsi`: `some`-only `/proc/pressure/cpu` plus `some` + optional `full` cgroup v2 `cpu.pressure`) and two-field cgroup v2 `cpu.max` (`"<quota> <period>"`).
   - Walk cgroup v2 hierarchies safely using POSIX `/`-delimited string paths (eliminating Windows `Path::is_absolute()`/`\` separator hazards) to apply tightest container memory caps with reclaimable `inactive_file` deducted (`max - (current - inactive_file)`) and merge worst `memory.pressure` + `cpu.pressure` across leaf and constrained ancestors, falling back cleanly to host-only `/proc/meminfo` and system PSI when cgroup v2 files are absent.
   - Wire `cpu_psi` through `goat2_fleet::probe::Reading`, `goat2_host_kit::pressure::Sample`, `Settings` (`elevated_cpu_psi_some_percent: 25.0`, `critical_cpu_psi_some_percent: 60.0`), `classify`, and `State::step` (preserving soft immediate-critical `Signal::Cpu` semantics under `hard_admission_enabled`).

2. **Speech STT catalog refresh + owner/repo multi-account forge selection (`goat2-host-speech`, `goat2-host-forge`):**
   - **Speech catalog (`crates/goat2-host-speech/`):** Keep all 59 existing entries and `DEFAULT_MODEL_ID` at index 0 untouched. Append 15 upstream-verified (`@handy-computer/models@0.5.0`) local GGUF entries with real Hugging Face revisions, sizes, and SHA-256 digests: 12 engine `0.4.1`-compatible lightweight multilingual Moonshine Tiny/Base models (`ja`, `ko`, `zh`, `ar`, `uk`, `vi`), plus 3 opt-in newer-engine (`minEngineVersion: "0.6.0"`, `optIn: true`) models (`cohere-transcribe-2.0-nano-gguf`, `cohere-transcribe-2.0-gguf`, `nemotron-labs-unified-asr-0.6b-gguf`). Add a separate opt-in `apiModels` metadata array (`openai/gpt-4o-mini-transcribe`, `openai/gpt-4o-transcribe`, `google/gemini-2.5-flash`) isolated from local GGUF downloads.
   - Enforce numeric semver compatibility (`engine_meets_min`) in `Catalog::visible_models`, `SpeechService::start_download`, and `POST /api/speech/models/select` (`409 engine_upgrade_required`). Parse `?includeOptIn=true` on `GET /api/speech/catalog` via infallible `RawQuery` strictly after bearer authentication to preserve 401 and CORS behavior.
   - **Owner/repo forge account routing (`crates/goat2-host-forge/`):** Add pure, fail-closed `crates/goat2-host-forge/src/forge/account_routing.rs` resolving `<host>/<owner>/<repo>` > `<host>/<owner>` > `<host>` (reconciled against legacy host choices). Keep `CliCredentialConfig` untouched (`+0L` in `crates/goat2-host/`) and wire opt-in routing via `CliCredentials::set_repo_account_routes_getter` / `set_repo_account_routes` and `ForgeHost::set_github_repo_account_routes_getter`.
   - Bypass ambient `GH_TOKEN`/`GITHUB_TOKEN` whenever an explicit owner or repo route matches, verify the login via `gh api user` (`eq_ignore_ascii_case`), fail closed with zero token logging on invalid/ambiguous/missing accounts, extract `(host, Option<owner/repo>)` in `GhCliPrDriver::capture_gh` for `--repo`/`-R`, `gh api repos/<owner>/<repo>`, `gh repo create`, and `remote.origin.url`, forward `repository` on both `host == Some` and `host == None` paths in `ForgeHost::resolve_credential_source_typed`, and pre-verify routed account consistency in `publish.rs`.

## Audit & Discipline Notes
- **Work class:** C4 (forge credential/account routing boundary, host pressure telemetry, speech catalog integrity).
- **Phase A (Independent Neon A-Gate):** Round 1 returned `REQUEST_CHANGES` (2 P0, 3 P1); all 5 findings were resolved in the plan and Round 2 returned `APPROVE`.
- **Phase C (Independent Neon C-Gate):** Audited on exact branch diff and verification outputs before final delivery.
- **Ratchet & facade check:** Zero ratchet ceiling raises (`rust-file-lines-over-1000: 133 / 134`, `rust-production-unwrap-expect: 1902 / 1943`), zero edits in `crates/goat2-host/`.

## Verification
- `cargo test --locked -p goat2-fleet linux_pressure` — 6 passed, 0 failed.
- `cargo test --locked -p goat2-fleet memory` — 17 passed, 0 failed.
- `cargo test --locked -p goat2-host-kit pressure` — 45 passed, 0 failed.
- `cargo test --locked -p goat2-host-kit pressure_linux_tests` — 3 passed, 0 failed.
- `cargo test --locked -p goat2-host-speech catalog` — 4 passed, 0 failed.
- `cargo test --locked -p goat2-host-speech model_management_http` — 1 passed, 0 failed.
- `cargo test --locked -p goat2-host-forge account_routing` — 3 passed, 0 failed.
- `cargo test --locked -p goat2-host-forge cli_credentials` — 22 passed, 0 failed.
- `cargo test --locked -p goat2-host-forge host_config_tests` — 12 passed, 0 failed.
- `cargo fmt --check` — exit 0.
- `cargo clippy --locked -p goat2-fleet -p goat2-host-kit -p goat2-host-speech -p goat2-host-forge --all-targets -- -D warnings` — exit 0.
- `pnpm check:ratchets` — exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` — 0 findings, exit 0.
- NOT RUN: full workspace test sweep (excluded by focused local test policy); live Hugging Face downloads or live GitHub API calls (verified via manifest SHA-256 validation and fake `gh` harnesses).
