# Windows E2E: goat2 CLI stack, Claude home ACL, web prototype scripts (#5542, #5548, #5549)

## Goal

Three defects the Windows E2E audit filed, fixed and proved natively on Windows:

1. #5542: every host-backed `goat2` command (`goat2 --json connect status`, `mcp list`, ...) answers on Windows
   instead of dying with a stack overflow before printing anything.
2. #5548: GOAT 2's Claude home (`<dataDir>/claude-home`, Claude's `CLAUDE_CONFIG_DIR`, where its sign-in files live)
   is this user's alone on Windows, like the secrets folder; a home made before the fix is repaired once.
3. #5549: `pnpm dev:web`, `pnpm --filter @goat2/web dev` and `build:prototype` run on Windows (cmd.exe and PowerShell)
   as they do on macOS and Linux.

## Baseline & Audit Evidence

Baseline `bd5406ab42` (origin/goat2, 2026-12-13, contains `a99696f0cce6`). Windows 11 x64, Rust 1.95 MSVC, debug
profile of the repository (no debug info), Node 24.19 and pnpm 12.14 (the repository pins Node 26.12.1, not installed on
this machine). Every host ran on a scratch data dir with the GOAT host variables scrubbed from its environment.

- Observed (#5542): `goat2.exe --json connect status` against a running scratch `goat2-host serve` exits `0xC00000FD`
  (STATUS_STACK_OVERFLOW) with 0 stdout bytes and `thread 'main' (..) has overflowed its stack` on stderr.
- Observed (#5542): copies of the same `goat2.exe` relinked with `editbin /STACK:N`, same host: `connect status` first
  passes at 1792 KiB; `settings get`, `provider list`, `machines status`, `usage`, `computer-use off` at 2048 KiB;
  `mcp list`, `bot list`, `ssh list`, `channel list` at 2560 KiB. The MSVC linker gives the main thread 1 MiB,
  Rust gives a spawned thread 2 MiB, Linux and macOS give the main thread 8 MiB (where these commands work today).
- Read (#5542): `crates/goat2-host/src/bin/goat2.rs:3-14` runs the whole CLI future with `block_on` on the main thread.
- Observed (#5548): on this machine the live data dir's `claude-home` has an unprotected DACL with inherited SYSTEM,
  Administrators and user entries (identities read only); a scratch host's `claude-home` holds one inherited entry,
  which `owner_acl` does not count as owner-only for a folder (`crates/goat2-engine-api/src/owner_acl.rs:79-89`).
- Read (#5548): `crates/goat2-host-engines/src/engine/claude.rs:26-37` makes the home with `DirBuilder.mode(0o700)` on
  Unix (only a folder it creates gets the mode) and plain `create_dir_all` elsewhere;
  `crates/goat2-engine-api/src/private_fs.rs` already has the owner-only primitives the secrets, Grok and Cursor stores use.
- Observed (#5549): `pnpm dev:web -- --host 127.0.0.1 --port 4173` and `pnpm --filter @goat2/web build:prototype` exit 1
  with `'VITE_GOAT2_MODE' is not recognized as an internal or external command` (pnpm runs scripts through cmd.exe).
- Read (#5549): `apps/web/package.json:7,19` and `apps/web/playwright.many-threads.config.ts:12` use
  `VITE_GOAT2_MODE=prototype vite ...`.

## Decisions

- #5542: the CLI runs on its own thread with an 8 MiB stack: `run_main` in `crates/goat2-host-cli/src/cli/entry.rs`,
  which `crates/goat2-host/src/bin/goat2.rs` calls (in `goat2-host-cli` because the `goat2-host` facade's line ratchet
  only shrinks). The measured need (2.5 MiB) is above Rust's default 2 MiB for a spawned thread, and 8 MiB is the
  stack Linux and macOS already give these commands. The thread runs the old `main` body in the same order (runtime,
  `block_on`, print, `exit`), so the runtime is never dropped and nothing waits for its shutdown, as before; a panic
  is resumed in `main` (exit 101 as before). The CLI future is boxed so it lives on the heap. Shrinking the debug
  frames was not taken: the deep frames are spread over the host-backed command paths and a 1 MiB budget would need
  many splits for no gain on Unix.
- #5548: `claude_engine` (`crates/goat2-host-engines/src/engine/claude.rs`) is what the host registers
  (`crates/goat2-host/src/server/start_support.rs`); `claude_factory` became a pure builder. `secure_claude_home`
  uses the `private_fs` primitives: the home owner-only (Unix 0700, Windows the exact protected DACL) and, on Windows,
  everything it already holds (any account may traverse to a file it can open). The home is tightened first, then
  walked without following links. It fails closed on a link at the home (every platform), a link anywhere below it
  (Windows) or an entry below it another account owns (Unix: only another account could have planted one while the
  home was wider, a link or a credentials file it can read; this user's own links, such as a Claude plugin clone's,
  stay). Then Claude is off: a `RefusedEngine` keeps Claude listed but answers every probe, sign-in, session and text
  generation with a fixed message without a path. `RefusedEngine` is the former `RetiredSwitch` of `engine/sdk.rs`,
  moved to `engine/refused.rs` unchanged in behaviour.
- #5548 one-time walk: a marker `.goat2-private` in the home is removed before anything changes and written last, and
  counts only while it and the home are this user's alone; a walk that failed or stopped, a home widened later or a
  marker someone else wrote all mean the next start walks again (A-gate r1/r2 P1s). The host's one-per-data-dir lock
  (`crates/goat2-host/src/server.rs:322`) is taken before engines are registered (`server.rs:374`).
- #5548 Unix change: an existing home with a wider mode now becomes 0700 (before only a home the host created did).
- #5548 second Claude accounts: an instance with its own host-owned home (`<dataDir>/provider-homes/<id>`,
  `crates/goat2-host-engines/src/providers/launch.rs` `target_of`) gets the same `secure_claude_home` after
  `prepare_home`; a failure refuses that account's launches, sign-in and probes (`target_of` already fails closed, with
  a message naming no path). Only Claude instances: other providers' instance homes keep `prepare_home` as it was
  (Windows sandbox groups and linked user files there need their own review). A person-chosen `shadowHomePath` is not
  GOAT's to rewrite and is left alone.
- #5548 cost: the walk runs synchronously in host start, once per home (until its marker is written); a large old
  Windows home (many Claude transcripts) makes that one start slower.
- #5549: `apps/web/scripts/vite-prototype.mjs` sets `VITE_GOAT2_MODE=prototype` unless the environment already sets
  it (an explicit value stays authoritative) and imports Vite's own CLI in its process, so arguments, output,
  signals and exit code are Vite's. Used by `dev`, `build:prototype` and the many-threads Playwright server. No
  `cross-env` dependency.
- Not in scope: `apps/mobile/package.json` scripts use the same POSIX `APP_VARIANT=...` form (mobile lane, simulator
  evidence rule); `crates/goat2-host-engines/src/engine/acp/mod.rs:128` `private_dir` (Antigravity profile) has the
  same create-without-ACL pattern on Windows. Both recorded under Open Gaps.

## Reviews

- A-gate (Codex gpt-6.1-terra xhigh, read-only, two rounds, the repository's cap): r1 FAIL (P1: root privacy used as the
  completion marker; warn instead of fail closed; Windows CI) -> marker, `RefusedEngine`, `lane=windows` dispatch
  (r2 confirmed no `ci:windows` label handler exists and the Windows jobs are dispatch-only); r2 FAIL (P1: an old
  marker survives a failed repair; Unix links below the home not refused) -> folded as described above.
- C-gate r1 on `457931a5f6`: Claude Opus 5.5 xhigh PASS (no P0/P1). Fixed forward: the devlog's Windows CI claim (P2);
  the Unix walk now runs after tightening and refuses entries another account owns instead of any link in a home that
  was wider (P3: a small window before the chmod, and Claude's own links refused in a merely wider home); a clearer
  refusal message (P3); the walk's cost recorded (P3). Left: `RefusedEngine` answers `fork` and `terminal_resume`
  with the trait's `Unsupported` (safe, but without the Claude home message), shared with the retired-switch engines.
- C-gate r1 on `7b62de366a`: Grok 4.7 xhigh PASS (no P0/P1). Fixed forward: a second Claude account's host-owned home
  was still not owner-only on Windows (P2, above); a marker put back between removal and rewrite now counts only when
  private (P3); the web test drops `DEBUG` from the child (P3). Left, as above: `RefusedEngine`'s trait defaults
  (`terminal_resume`, `probe_workspace`, `generate_text_isolated`, `start_strict_mcp_session`, `auth_logout`) answer
  `Unsupported` without the inner factory, so Claude is not started, but the message is generic.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/windows-e2e-5542-5548-5549` | Windows E2E lane (this bundle) | goat2 CLI entry, Claude home, web prototype scripts | rebased on `b1fc8760eb` (2026-12-13); PR opened from this branch |

## Verification Proofs

All on Windows 11 x64 (native MSVC debug builds, scratch data dirs, host variables scrubbed from every child).

RED, baseline sources (`bd5406ab42`):

- #5542: `cargo test -p goat2-host --test control_cli host_backed_commands_answer_json_instead_of_overflowing_the_stack`
  -> FAILED: `goat2 ["connect", "status"] overflowed its stack: code=-1073741571`, stderr `thread 'main' (..) has
  overflowed its stack`.
- #5548: a host-level test over `built_in_factories` (an existing `claude-home` with an Everyone read entry and a
  `.credentials.json`) -> FAILED `claude-home is not private`. It was then moved out of `crates/goat2-host/src` (the
  facade line ratchet allows no growth there); the same assertions live in the `claude_engine` tests of
  `crates/goat2-host-engines/src/engine/claude.rs`, and with the registration before the fix shimmed into
  `claude_engine` (not committed) all 5 new tests FAILED (new home, existing home, marker, link at the home, link
  inside the home), the 3 older ones passed. The second-account test (`a_second_claude_accounts_home_is_private_too`)
  with `providers/launch.rs` reverted -> FAILED `the account's home is not private`.
- #5549: `pnpm --filter @goat2/web exec vitest run --project unit src/test/vitePrototypeScripts.test.ts` -> 2 failed
  (inline assignments in `dev`, `build:prototype` and `playwright.many-threads.config.ts`; no wrapper).

GREEN, this branch:

- `cargo test -p goat2-host --test control_cli` -> 3 passed (the existing credentials test also runs `mcp list`, which
  overflowed before).
- `cargo test -p goat2-host-cli --lib` -> 69 passed. `cargo test -p goat2-host-engines --lib -- engine::claude
  engine::sdk` -> 12 passed (Windows; the two `cfg(unix)` Claude home tests run in the PR's Linux CI only).
- `cargo clippy -p goat2-host -p goat2-host-engines -p goat2-host-cli --all-targets --locked -- -D warnings` (Windows)
  -> exit 0; `cargo fmt -p goat2-host-cli -p goat2-host -p goat2-host-engines --check` -> exit 0; `pnpm -r typecheck`
  -> exit 0; `node scripts/check-ratchets.ts` -> exit 0 (`goat2-host-src-lines` 14337 / 14355, 16 below the base);
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings; `node scripts/check-surface-parity.ts` -> 0
  findings; `node scripts/check-frontend.ts --changed origin/goat2` -> ok, 0 new; `pnpm lint:oxlint` -> exit 0
  (warnings only, none in changed files).
- vitest `src/test/vitePrototypeScripts.test.ts` -> 2 passed.
- Native `goat2.exe` (fixed) against a scratch `goat2-host serve`: `connect status`, `settings get`, `provider list`,
  `machines status`, `usage`, `mcp list`, `bot list`, `secret list`, `schedule list`, `ssh list`, `channel list`,
  `config keys`, `auth client list`, `computer-use off` -> all exit 0, 0 overflows.
- CLI behaviour unchanged: 12 cases (`--version`, `--help`, parse errors in text and JSON, host-backed success,
  typed errors, a data dir without a host, `repl guide`) give byte-identical stdout, stderr and exit codes for the
  baseline binary (relinked to an 8 MiB main stack so it can run them) and the fixed one. `goat2 ssh add 127.0.0.1` in
  a PTY reaches the host-key prompt; `n` gives `host_key_not_trusted` and exit 1; Ctrl-C at the prompt ends the
  process with nothing left running.
- A fresh scratch host's `claude-home`: protected DACL, one non-inherited FullControl entry for this user (also the
  owner), the marker present (before: unprotected, inherited entries).
- `pnpm --filter @goat2/web dev --host 127.0.0.1 --port 47731 --strictPort` through `pnpm.cmd` (cmd.exe): GET / 200,
  Vite's transformed `src/host/HostProvider.tsx` carries `"VITE_GOAT2_MODE": "prototype"`; the process tree stopped.
  `pnpm --filter @goat2/web build:prototype` -> exit 0. (`pnpm dev:web -- --flags` passes `--` on to Vite, which then
  ignores the flags; the old POSIX script did the same.)

Pre-existing on Windows, same at the baseline:

- Final local run on the branch rebased on `b1fc8760eb` (owner CI policy 2026-12-13: full verification locally, Fast
  CI plus `ci:rust-test` only, for the two `cfg(unix)` tests this machine cannot build): `cargo fmt -p goat2-host-cli
  -p goat2-host -p goat2-host-engines --check` 0; clippy of the three crates `-D warnings` 0; `control_cli` 3 passed;
  `goat2-host-cli --lib` 69 passed; `goat2-host-engines --no-fail-fast` 150 passed and the 8 failures below; check-
  discipline 0 findings; surface parity 0; check-frontend `--changed` ok; oxlint 0; `pnpm check:i18n` 0 problems
  (9 languages); vitest `vitePrototypeScripts` 2 passed; `pnpm -r typecheck` 0.
- `pnpm --filter @goat2/web test` (whole unit suite, `39158532b9` base): 7958 passed, 9 failed in 7 files this diff does
  not touch; the same 7 files run alone fail identically at the base and on the branch (7 failed, 66 passed each; the
  other 2 failures were load timeouts that pass alone).
- `cargo test -p goat2-host --lib`: 60 passed, 3 `pen_supervisor` tests fail (`watch update before deadline`), the same
  3 at the base `39158532b9` (10 passed, 3 failed with the `pen_supervisor` filter on both).
- `node scripts/check-ratchets.ts`: `host-core-src-lines` 119811 / 119810 fails on `origin/goat2` `b1fc8760eb` itself
  (this diff has no `goat2-host-core` line); `goat2-host-src-lines` is 14355 / 14355 there and 14339 on the branch.
- `cargo test -p goat2-host-engines --no-fail-fast`: 8 failing tests at `bd5406ab42` and at this branch, the same set
  (POSIX path literals and Unix-only expectations in `engine::acp`, `providers::install_recipes`,
  `providers::settings`, `providers::usage_ledger`, `providers::routes`; Windows CI does not run this crate).
- `node apps/web/scripts/check-web-flat.mjs`: 4 Tailwind findings in files this diff does not touch.
- `cargo fmt --all --check` cannot run on Windows (os error 206, command line too long); `cargo fmt -p` for the three
  changed crates is used instead.

## Open Gaps

- P3, not in this bundle: `apps/mobile/package.json` scripts use the same POSIX `APP_VARIANT=... expo ...` form and fail
  the same way under cmd.exe (mobile lane; a change there needs the Release Hermes simulator proof).
- P3, not in this bundle: `crates/goat2-host-engines/src/engine/acp/mod.rs:128` `private_dir` (Antigravity profile and
  runtime temp) creates its folders with plain `create_dir_all` on Windows, the pattern #5548 fixed for Claude; the
  profile links the person's skills, so it needs its own link policy.
- Pre-existing Windows test failures in `goat2-host-engines` (8, listed above) and `check-web-flat` (4) are not fixed here.

- Windows CI does not run these tests: `fast-windows` (`cargo xwin check`) and the dispatch-only `Windows cross-lint`
  compile and lint the `cfg(windows)` code, and `Windows unit tests` runs `--lib` of four other crates only. Adding
  `goat2-host` and `goat2-host-engines` to `WINDOWS_TEST_CRATES` first needs the 8 pre-existing Windows failures fixed.

NOT RUN: macOS and Linux local runs of the changed tests (the PR's `ci:rust-test`, `ci:rust-full` and `ci:web` jobs
run them on Linux; Windows behaviour is proven by the local runs above only); the stack need of a release build (only
debug builds were measured); the `ssh add` prompt on macOS (no macOS machine in this lane).
