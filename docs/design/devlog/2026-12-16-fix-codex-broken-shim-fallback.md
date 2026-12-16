# Codex starts can recover from a broken PATH shim

A Node launcher for Codex 0.178.0 failed during startup on multiple machines. The
reported error named a missing optional platform package, but the last stderr line
showed only the Node version. A healthy second installation could not be reached.

Branch `goat2_fix_codex_broken_shim_fallback` starts at `6dd28c99779c777e038fead0cda9426963de8ef5`.
The implementation commits are `ccbf4673a4`, `a0816c90bb` and `3a634db198`.
This is a C4 change because the login flow owns credential writers. No host, wire,
installation or default permission changes are required.

## Resolution and retry boundaries

Source map at `3a634db198`. Unless specified, paths are under `crates/goat2-engine-codex/src`.

- The host calls the factory in `crates/goat2-host-engines/src/providers/refresh.rs:806`.
  This checkout has no separate host-providers package. At the base,
  `process.rs:190` returned the first runnable program, with no knowledge of startup.
- `program_fallback.rs` keeps normal first resolution. A program with an explicit
  path has one attempt. Only a failure scans other absolute PATH directories.
  `crates/goat2-engine-api/src/path_env.rs` filters Unix folders and executability.
  Original spelling is preserved for invocation and canonical identities deduplicate aliases.
  `windows_program.rs:259` follows PATHEXT, never starts a shell and keeps the initial
  refusal of unknown scripts. A verified npm shim lacking its platform payload can
  fall through to a native installation.
- The provider and workspace probes in `probe.rs`, session in `engine/start.rs:85`
  and sign-in, methods, refresh and logout in `auth.rs:766` retry a spawn failure or
  closed transport before the initialize answer. An RPC refusal, timeout or later
  command failure does not replay work. Each failed group is shut down. Login keeps
  cancellation, its original deadline and the credential change fence across attempts.
  `engine/prewarm.rs` pins the selected executable for reservation and spawn.
- `text_generation.rs:298` discovers MCP servers on the same candidate used by exec.
  The prompt is never replayed after exec launches. Ambiguous failed discovery can
  use the existing bounded version check before sending input. A fallback with no
  usable MCP inventory is refused because its servers cannot be disabled reliably.
- `program_fallback/cache.rs` stores up to 64 positive preferences keyed by a salted
  hash of launch settings. File changes and failed startup invalidate them. Repairs
  that leave the shim unchanged are retried within 60 seconds of selection on the
  next launch. Fork, hook RPCs, realtime and version lookups also go through
  `Launch::resolved_program` and can use a matching preference. They have no separate
  cold retry loop. Healthy first starts do not run an extra child.
- The warning uses counts and candidate numbers, excluding paths, arguments and child
  output. `state_volume.rs:676` preserves existing volume diagnostics and redaction.
  Only known Codex platform package messages may replace a Node footer. Aggregate
  errors preserve that cause even if another shim fails differently.

## Audit and verification

At GOAT 1 `origin/dev` `bd37d35b33`, `packages/shared/src/shell.ts:778` resolves a
single command. `apps/server/src/provider/codexNativeLaunch.ts:204` can bypass
verified Unix wrappers. This change keeps the existing GOAT 2 first program and
implements retry in Rust. GOAT 1 `apps/server/src/textGeneration/CodexTextGeneration.ts:408`
keeps MCP servers after failed discovery. Reusing that behavior across installations
could enable tools unexpectedly. No GOAT 1 code was copied.

- The original Terra build reported the new probe test failed with Error instead
  of Ready on the base. The original lead observed the stderr test returning
  `Node.js v26.12.1` instead of the missing package message.
- Observed on the partial implementation with `cargo test -p goat2-engine-codex
  --test engine --test probe --no-fail-fast -- broken_path_shim all_broken_path`:
  two failures. A shim answering version still blocked session startup and a second
  broken candidate hid the first one's missing dependency.
- Terra plan audit covered Windows script refusal and MCP isolation. Independent
  code review on `ccbf4673a4` found two P1s in stderr promotion and cache scope.
  The same reviewer confirmed closure on `a0816c90bb` with zero P0/P1 remaining.
  The follow-up `3a634db198` keeps the verified launcher cause for generation too.
- Observed on `a0816c90bb`, `cargo test -p goat2-engine-codex --lib --test probe
  --test engine --test auth --test text_generation --no-fail-fast -- path shim
  brief_stderr_cause fallback falls_back generation_failure` passed 36 tests with
  zero failures, including repaired and removed installations, context separation,
  explicit binaries, first-spawn count, authentication and no prompt replay.
- Windows preflight on `b12beba70c` ranked `get-command-where-disagree`,
  `spawn-npm-enoent-einval`, `node-path-host-delimiter` and `env-path-vs-PATH-casing`.
  Platform-independent Windows lookup tests run on macOS.
- The early ratchet run passed with host-core 91,485 of 91,495, unchanged.
  Final exact-head verification is recorded in the PR and origin report.
- NOT RUN: native Windows and Linux execution on this macOS host.
- NOT RUN: ignored live-account tests. All regression launches use isolated fixtures.
