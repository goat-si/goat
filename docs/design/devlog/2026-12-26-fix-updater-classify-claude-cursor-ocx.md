# Runtime Updater Classification & Discovery Fixes (Claude Native Bundle, Cursor vs. Grok, Standalone OpenCodex)

Branch `fix/updater-classify-claude-cursor-ocx` off `origin/goat2@926720eed4`.
Class C3: cross-platform runtime installation classification and discovery across POSIX and Windows (`crates/goat2-host-service/src/service/runtime_install*.rs`, `crates/goat2-host-service/src/service/fleet_updater/live_backend_fence.rs`, and updater unit/install tests). Zero edits to `fleet_updater/live_backend.rs`, `fleet_updater/versions.rs`, `fleet_updater/live_backend_ops.rs`, or `runtime_update_failure.rs`.

## Live-Observed Bugs & Fixes

1. **Claude Code native macOS `.app` bundle (`runtime_install_classify.rs`):**
   - Anthropic's native macOS Claude Code installer links `~/.local/bin/claude` -> `~/.local/share/claude/versions/<ver>` -> `.../versions/bundles/<ver>@<hash>/claude.app/Contents/MacOS/claude`.
   - `foreign_manager` previously ran its generic `app_bundle(real)` refusal before the native Claude branch, falsely refusing with `"bundled inside claude.app; update that app"`.
   - Added `is_claude_native_app_bundle(runtime, real)` (requiring `runtime == "claude"`, the prefix before the first `.app/Contents/` under `/.local/share/claude/` or `/claude/versions/` with no `/node_modules/`, and `claude.app` as the bundle) and passed `runtime` through both `foreign_manager` and `managed_elsewhere`.
   - Real GUI app bundles (`/Applications/Claude.app/...`, nested bundles, non-Claude bundles) and other managers (Nix, Homebrew, Volta, Vite+, mise, asdf) keep their existing handling. Verified Windows `versions\bundles\...\claude.exe` paths classify as native `update`.

2. **Cursor Agent vs. Grok CLI (`agent` / `cursor-agent`) collision (`runtime_install.rs`, `runtime_install_classify.rs`, `runtime_install_probe.rs`, `runtime_install_windows.rs`, `runtime_install_windows_classify.rs`):**
   - Unified `is_grok_cli(cand)` across POSIX and Windows (checking `/.grok/` on both `real` and `command`, `/node_modules/@xai-official/grok/`, case-insensitive `Caskroom/grok*`, `grok*` / `agent-host*` basenames, and Grok `--version` banners).
   - `installs()` skips `is_grok_cli` candidates for `cursor` (matching `#4749` for Cursor IDE launchers) and falls back through `Source::Provider -> Source::Path -> Source::Next`, while `with_other_copies()` skips Grok / Cursor IDE entries from `facts.also`. `classify("cursor", cand)` retains `InstallKind::OtherProgram(...)` as defense-in-depth.
   - Both POSIX (`runtime_install_probe.rs`) and Windows (`runtime_install_windows.rs`) probes keep scanning later PATH entries across `agent` and `cursor-agent` aliases when Grok owns the first hit(s), without tracking alternate aliases as shadowed copies and without adding an unlinked `~/.local/share/cursor-agent/versions/` fallback (which would fail post-update verification against an immutable version path and clobber Grok's PATH links).
   - Grok-only machines now emit no spurious Cursor row; machines with a real Cursor Agent later on PATH discover and update it normally.

3. **Standalone OpenCodex (`/usr/local/bin/ocx`, `~/.local/bin/ocx`, Windows `ocx.exe`) classification (`runtime_install.rs`, `runtime_install_probe.rs`, `runtime_install_parse.rs`, `runtime_install_classify.rs`, `runtime_install_windows.rs`, `runtime_install_windows_classify.rs`, `fleet_updater/live_backend_fence.rs`):**
   - Added `Candidate.writable: Option<bool>`, populated on POSIX via `WRITABLE\t<cmd>\t<0|1>` (requiring `[ -w "$real_dir" ] && [ -w "$real" ] && [ -w "$cmd_dir" ]` so symlinks inside unwritable `/usr/local/bin` are caught) and on Windows via `dir_writable` on both `real_dir` and `cmd_dir`.
   - `classify_opencodex` classifies standalone `ocx` / `ocx-*` binaries under user locations (`~/.local/bin`, `/.opencodex/`, `/.local/share/opencodex/`) and system locations (`/usr/local/bin`, `/usr/local/lib/opencodex/`, `/usr/local/share/opencodex/`, `/opt/opencodex/`) as `InstallKind::OpenCodexPackage { installer: "native", npm_prefix: None }` when writable (using OpenCodex's pinned `ocx update --plan` + `--yes --json --version <v> --expect-plan <token>` flow), and returns an accurate ownership/permission refusal when unwritable or unverified under a system folder. Source checkouts (`/bin/ocx.mjs`) and unknown directories remain refused.
   - Updated `live_backend_fence.rs` (`is_bun` and `programs_of`) so `InstallKind::OpenCodexPackage { installer: "native", npm_prefix: None }` is not misclassified as `bun` and does not pass `"native"` to `unfenced_start`.

## Audits & Verification

- **Phase A Plan Audit (`antigravity` / `gemini-4-neon`, high):** Identified 1 P0 (`live_backend_fence.rs` native `OpenCodexPackage` handling) and 5 P1 items (no bare `versions/` fallback, symlink `cmd_dir` writability, Windows `cand.writable`, no unanchored `/opencodex/bin/ocx`, `managed_elsewhere` `runtime` propagation, case-insensitive `Caskroom`/`Grok`); all resolved before implementation.
- **Red-first proof:** 8 new regression tests ran and failed on base `origin/goat2@926720eed4` reproducing each live symptom before fixes were applied.
- **Phase C C-Gate Review (`antigravity` / `gemini-4-neon`, high):**
  - Round 1: 0 P0, 1 P1 (Windows cursor probe putting sibling `cursor-agent.cmd` into `facts.also` as shadowed copy) + 3 P2 nits; all fixed.
  - Round 2: 0 P0, 1 P1 (stray `\n\\` line continuation typo at `runtime_install_probe.rs:309`); fixed.
  - Round 3: APPROVE (0 P0, 0 P1).
- **Checks:**
  - `cargo fmt --all -- --check`: pass
  - `cargo clippy --locked -p goat2-host-service --all-targets -- -D warnings`: pass (0 warnings)
  - `cargo test --locked -p goat2-host-service`: 831 passed, 0 failed, 1 ignored (pre-existing)
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings
  - `ls target/debug/deps/*.dSYM`: 0
  - `NOT RUN:` live execution on physical Windows/Linux hosts (Windows and POSIX classification/probe paths verified via cross-platform unit and fixture tests on macOS).
