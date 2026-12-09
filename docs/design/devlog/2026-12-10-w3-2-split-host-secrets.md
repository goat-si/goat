# PART_HOT W3-2: split goat2-host-secrets passkeys.rs and requests.rs

## Goal
Bring every production file in `crates/goat2-host-secrets/src` under 1,000 lines as private
submodules, with no behavior, public path, log target or test-name change.

## Baseline & Audit Evidence
Baseline `origin/goat2` f521c5a6968. Production files over 1,000 lines: `passkeys.rs` 3,007 and
`requests.rs` 1,658; next largest `one_password.rs` 941 and `blocked_hosts.rs` 935. `tests.rs`
(3,351) is test code and exempt from the ratchet. `passkeys.rs` makes no `tracing` calls;
`requests.rs` makes several, all with the default (module path) target.

## Decisions
- `passkeys.rs` stays the module root: constants, bridge environment capture, request, response
  and wire types, `PasskeyError`, the `PasskeyBackend` and `MacPasskeyBridge` traits.
  `passkeys/unix_bridge.rs` (declared `#[cfg(unix)]`): `UnixSocketMacPasskeyBridge` and its
  peer, I/O error, markup strip and detail sanitizing helpers. `passkeys/validate.rs`: request and
  response validators with the relying-party, origin and bounds helpers. `passkeys/backends.rs`:
  `PasskeyBackendMac`, `UnsupportedPasskeyBackend`, `default_passkey_backend`.
  `passkeys/tests.rs`: the former inline `mod tests`, same `passkeys::tests::<name>` paths.
- `requests.rs` keeps the types, read admission, the first part of `impl SecretRequests`
  (`new` to `answer`), the free helpers and `admission_tests`. `requests/answer.rs` holds
  `answer_inner`; `requests/fill.rs` holds `saved_ref` through `sweep` (consume, use, fill, file
  delivery, sweep), each as its own `impl SecretRequests` block.
- Children `use super::*`; the passkeys root re-exports `pub use self::{backends, validate}::*` and
  `#[cfg(unix)] pub use self::unix_bridge::*`, so every public path and the `lib.rs` re-exports
  are unchanged. Private items used across the new files became `pub(super)` (including the
  bridge's `auth_token` field for a test, `write_ref` and `answer_inner`). Two `super::` paths
  became `super::super::`.
- Every moved `tracing` call carries `target: "goat2_host_secrets::requests"`, the old default, so
  `GOAT2_LOG` filtering is identical. Event metadata still reports the new source file and module
  path; no GOAT code filters on those.
- No change to validation, redaction, `Debug` output or secret handling. `scripts/ratchets.json`
  untouched.
- The 13 moved `#[allow(clippy::result_large_err)]` lines carry a
  `discipline-allow: suppression-reason` comment (the added-lines check sees moved lines as new).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-host-secrets | W3-2 lane | this split | see PR (2026-12-10), open |

## Verification Proofs
Observed on Linux: `cargo test -p goat2-host-secrets` 152 passed, and `-- --list` gives the same
test names as the baseline. Also clean: `cargo clippy -p goat2-host-secrets --tests -- -D warnings`,
rustdoc with broken intra-doc links denied, `cargo fmt --all --check`,
`cargo check --workspace --all-targets --locked`, `pnpm check:ratchets`,
`python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`. A
normalized line comparison of old against new files shows only module and import lines,
`pub(super)`, the two `super::super::` paths, the tracing target lines and rustfmt rewraps.
Independent review (Codex gpt-6.1-terra, xhigh): no P0/P1, no actionable P2/P3.
NOT RUN: Windows and macOS builds (no cross target on the build host; the `cfg(unix)` and
macOS-only paths were checked by reading), full CI (`scripts/ci-full.sh`).

## Open Gaps
None known.
