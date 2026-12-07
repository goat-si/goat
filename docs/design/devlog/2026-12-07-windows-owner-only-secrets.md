# 2026-12-07 R-FP-5: owner-only secret files on Windows

Lane `goat2_r_fp_5_win_acls`, manifest batch 5 of `fuck-powershell` (P1 security, corpus `328df8a`):
`windows-posix-mode-does-not-secure-acl`.

## Problem

Stores that wrote secrets "0600 / 0700" did nothing on Windows: `set_mode` in goat2-host-secrets was a
no-op there, Grok's key and slot files and the owner log set modes only under `cfg(unix)`, and the
Cursor credential store returned early on `win32`. A file then inherits its folder's entries, so on a
data dir outside the profile (or a legacy one with wider entries) another local account could read
secret values, API keys and sign-in tokens.

## Decisions

- One helper, reused: the reviewed handle-based `owner_acl` (exact descriptor: owner = this user,
  protected DACL, one full-control entry; links refused; read back) moved from goat2-host-kit (layer 1)
  to goat2-engine-api (layer 0) so goat2-engine-acp can use it; host-kit re-exports it at its old path.
  Added `Pinned::same_file`.
- New `goat2_engine_api::private_fs`: `restrict_dir`, `restrict_file`, `create_private_dir_all`,
  `create_private_file` (created with the exact descriptor, write handle opened while pinned and
  checked), `open_private_append` (refuses a non-private existing file), `secure_existing_tree`
  (legacy migration on Windows; a link inside is an error), `is_private`. Unix keeps 0700 / 0600.
  Every failure is an error.
- goat2-host-secrets: `set_mode` kept for goat2-host-mesh's phone store, now mapping owner-only modes to
  the ACL on Windows and refusing others; the store, vault and secret requests use `private_fs`; the
  store migrates existing values on open.
- Data dir and owner log moved from `server.rs` to goat2-host-kit (`data_dir`, `owner_log`) with their
  tests: `server.rs`'s test module is `cfg(all(test, unix))`, so Windows tests there never ran. A new
  Windows data dir is created owner-only; an existing one another account may change (foreign_writer)
  is made owner-only, mirroring Unix dropping group/other write. The owner log is rewritten private when
  it is not, and appended only through `open_private_append`.
- Grok: key and slot files via `private_fs`, unique temp names, `read_key` and `ensure_slot_home`
  migrate legacy files first (a link inside fails closed).
- Cursor (TS, `apps/engine-helper/src/ownerOnlyAcl.ts`): icacls on the token SID by absolute System32
  path, only narrowing steps (`/inheritance:r /grant:r`, `/remove` of other accounts' entries,
  `/setowner`), read back with `/save` as SDDL (protected, one entry, this SID), lstat ino before and
  after. The temp is created `wx`, secured, checked to still be the open handle's file and written
  through that handle. `load()` secures legacy files first and refuses to use one it cannot secure.

## Review

Terra (gpt-6.1-terra xhigh), local only. R1 REQUEST_CHANGES: 4 P1 + 1 P2, all fixed (`6d1fc253f5c`).
R2 REQUEST_CHANGES: 3 P1 + 2 P2; the P1s were fixed forward without a third round (owner cap: two Terra
rounds), in `8dfb3d55f3f`: links in private trees fail closed; a data dir others may change is made
owner-only; the Cursor temp is written through its own handle; other accounts' explicit entries are
removed. P2s left as limitations below.

## Proof

- macOS: `cargo test -p goat2-engine-api -p goat2-host-kit -p goat2-host-secrets -p goat2-engine-acp`
  ok; `cargo test -p goat2-host --lib -- server::` 38 ok; `cargo check -p goat2-host --tests`, clippy
  on the touched crates clean; `cargo fmt --all --check`; engine-helper typecheck and
  `test/owner-only-acl.test.ts` (9 ok); `pnpm check:ratchets`, `check-layers.py --manifests`,
  `check-discipline.ts` ok.
- Real Windows (DESKTOP-7ITA50E, non-elevated, rustc 1.95.0) at `97a613db7a6`: RED at `79dd18f05f3`
  (tests only): host-secrets 4 ACL failures, Grok `saved_keys_are_private` and
  `slot_homes_and_records_are_private` fail. GREEN: engine-api 58, host-kit 104, host-secrets 127,
  engine-acp grok 44 pass; `cargo check -p goat2-host --tests` ok; no clippy warnings in touched files;
  a real icacls smoke (save under a folder letting Everyone read, legacy file with an explicit Everyone
  grant migrated on load, junction refused) passes.
- NOT RUN: `grok_sign_in::tests::timeout_kills_grandchild_process_group` (hangs on this Mac before and
  after the change; untouched code). `pnpm install` on the Windows host (its disk preflight refused); the
  TS tests ran there with `--experimental-strip-types` on Node 22.14.

## Limitations

- Migration is lazy: a legacy Grok or Cursor file is secured when it is next read or launched.
- The TS path cannot read the owner back (`icacls /save` omits it); `/setowner` must succeed, and the
  data dir rule keeps the path from being swapped.
- A non-NTFS volume (FAT, some network shares) has no ACLs: these stores then fail closed there.
