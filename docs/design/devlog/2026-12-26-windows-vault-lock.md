# Windows: the secret vault could not take its own lock

## Goal
On Windows a person can save, read, rotate and revoke secrets in the vault, and the goat2-host-secrets suite passes there.

## Baseline & Audit Evidence
Baseline `b43a5e8874511ab1d486884dd15c45295c78954b` (`goat2`), native Windows 11, 2026-12-26.

- Reported by the Windows 11 QA thread: 44 tests of goat2-host-secrets fail with `Unavailable`, also with a test key.
- Observed: `cargo test --locked -p goat2-host-secrets --no-fail-fast` -> library 247 passed, 44 failed; integration 1
  passed. Failing modules: `migration` 26, `mcp_oauth_store` 8, `vault` 6, `saved_items` 4.
- Observed, with the same standard library calls in a small program: `File::try_lock` on a handle opened with
  `append(true)` fails with Windows error 5 (ERROR_ACCESS_DENIED). With `read(true)`, `write(true)` or both read and
  append it takes the lock, and a second handle gets `WouldBlock`.
- Read in code: `crates/goat2-host-secrets/src/vault/records.rs:421` `lock_file` locked the handle of
  `private_fs::open_private_append`, which has append access only. LockFileEx needs read or write access to the data.
  Every error other than a held lock was logged as "locked by another process" and returned as `Unavailable`.

This is a bug in the product, not in the tests. Every backend that keeps the vault on disk (system keyring, passphrase,
environment key) takes this lock, so on Windows none of them could store or read a value. The ephemeral backend takes
no file lock. Unix locks do not depend on the handle's access, so macOS and Linux were not affected.

## Decisions
- On Windows `open_private_append` still makes the file or refuses one that is not this user's alone. The file is then
  pinned (no rename or delete), opened again for reading without following a link, and refused unless the pin still has
  the exact owner-only descriptor and both handles are the same file. Unix code is unchanged.
- The fix stays in goat2-host-secrets. `open_private_append` is for logs, and its other callers do not need read access.
- A lock the system refuses is still `Unavailable`, and is now logged with its system error code.
- Existing `vault.lock` files need no repair: the old code made them private before the lock failed.
- One test accepted any error as "held by another process", which on Windows was the access error. It now asks for
  `WouldBlock`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/3277e2f0` | Windows secrets lane | `crates/goat2-host-secrets` and this entry | see the pull request |

## Verification Proofs
On the baseline plus this change, native Windows 11:

- New lock test before the fix: failed with `Unavailable` (library 248 passed, 45 failed with the two new tests).
- `cargo test --locked -p goat2-host-secrets --no-fail-fast` -> library 293 passed, 0 failed; integration 1 passed.
- The `migration::` and `vault::` tests, 25 runs in a row -> 0 failed runs (42 tests each).
- `cargo clippy --locked -p goat2-host-secrets --all-targets -- -D warnings` -> exit 0.
- `cargo fmt -p goat2-host-secrets -- --check` -> exit 0.
- `scripts/check-discipline.ts` -> 0 findings.
- `scripts/check-ratchets.ts` (Node 22 with `--experimental-strip-types`) -> exit 0.
- `scripts/check-layers.py` -> 78 crates, 0 layer violations.

NOT RUN: macOS and Linux tests of this change (the Unix path is the same call as before), the live Windows Credential
Manager (tests must not touch a person's own store), the packaged app on Windows.

## Open Gaps
- The Credential Manager code (`keyring_windows.rs`) has no test against a real store. Next step: a manual check in the
  Windows Dev app that saves, reads and revokes one secret.
