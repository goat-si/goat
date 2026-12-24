# Secret Vault: encrypted host vault (SV-1)

## Goal

Secrets a person saves in GOAT, and the key that seals MCP sign-ins, are stored only encrypted, under a master key in
the system keyring or a headless backend the person chose. Without a usable key nothing is saved or read, and nothing
falls back to a plaintext file. This is PR 1 of the Secret Vault stack.

## Baseline & Audit Evidence

- Started from goat2 17c6ac7a24, later merged with goat2 4c2f216532, 79e44965b7, bb37e4840f and 3ddc288afb.
- Observed at the baseline: managed secrets were plaintext `<dir>/<name>.bin` files, and so was the MCP OAuth seal key.
- Plan audit by gpt-6.1-terra: go with fixes, 6 blockers. 4 were folded into the plan and 2 were answered with tests.

## Decisions

- **Format.** AES-256-GCM with one HKDF-SHA256 key per record, a fresh random nonce on every write, and length-prefixed
  additional data (schema, vault, record, kind, origin or host). Fixed files made with Node's crypto must keep opening.
- **Where the key lives.** `GOAT2_VAULT_BACKEND` picks `keyring`, `passphrase-kdf`, `env-key`, `external-provider-only` or
  `ephemeral-memory-only`. Unset means the system keyring on macOS and Windows, and on Linux only with a session bus. A
  headless Linux host has to set it, or it cannot store secrets (coordinator decision).
- **macOS.** The data protection keychain comes first. Only on error -34018 (no entitlement) is the login keychain used, and
  the status and logs say which one holds the key (coordinator decision).
- **Every master key has its own random id,** so a late keyring write or a cached key cannot stand in for another key.
- **Downgrades.** A plaintext file found beside a finished vault is never read. If an older release made its own OAuth key, the
  vault's key stays in use, what the older release sealed is renamed to `<file>.other-key`, and its key is deleted. Sign-ins made
  on the older release are lost and cannot be revoked upstream. Taking its key in was rejected, because anyone could have put
  that file there.
- **Delivered files** live in `secret-files/<thread>/` for at most an hour, also by the wall clock after sleep.
- **Tests** get the in-memory backend from `goat2-host-testkit`. There is no `.cargo/config.toml`, so `cargo run` keeps the
  real behaviour (coordinator decision).
- **CI.** `scripts/secret-access.tsv` pins the 45 places in production code that read secrets. `pnpm check:ratchets` fails
  when they change.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| feat/secret-vault-1-crypto-keychain | SV-1 | this entry | see the PR |

## Security reviews (Claude Opus 5.6, read only)

| Round | Commit | Result |
|---|---|---|
| Code review | 0802341dc9 | 1 P1 (an older release locks MCP OAuth), 5 P2, 4 P3 |
| Fresh review, round 1 | b71d30008d | 2 P1 (two more orders of the same lockout), 1 P2, 6 P3 |
| Fresh review, round 2 | 70a0b79554 | pass, no open P0 or P1, 3 new P3 |

Two of the last three P3s were fixed after round 2, so nobody has reviewed that small change: the index is made again when it is
set aside, and the folder is synced before the older key is deleted.

## Verification Proofs

Observed on macOS, on the code of the commit that adds this entry:

- cargo test -p goat2-host-secrets -> 269 passed, 1 ignored (the scratch keychain test below)
- cargo test -p goat2-contracts -p goat2-host-media-gen -p goat2-host-speech -p goat2-host-diagnostics -> all passed
- cargo test -p goat2-host-mcp --lib -> 354 passed, 7 failed. All 7 are in mcp/stdio_pool_tests.rs, which this branch does not
  change. Their fake server uses a sed pattern (\|) that macOS sed does not support, so it never sees a request id. The crate has no
  integration tests.
- cargo clippy --all-targets -- -D warnings on goat2-contracts, goat2-host-secrets, goat2-host-mcp, goat2-host-media-gen,
  goat2-host-speech, goat2-host-testkit, goat2-host-diagnostics and goat2-host-screen -> clean
- pnpm check:ratchets, node scripts/check-secret-access.ts (45 rows), scripts/check-layers.py --manifests -> passed
- The login keychain code, against a throwaway keychain, on an earlier commit (before keys had their own ids) -> passed

Observed in CI on 16b4e8bb75: Rust tests of the touched crates and workspace Clippy pass on Linux, where the 7 stdio pool
tests pass too, and workspace Clippy passes for the Windows target.

NOT RUN: tests on Windows, a live Linux Secret Service or Windows Credential Manager, the macOS data protection
keychain in a signed app, a real downgrade and upgrade with two released builds.

## Open Gaps

1. The sandbox credential lists do not name `secret-files` yet, so a sandbox that may read the data or home folder can read
   delivered files for up to an hour. The change is on SV-2's branch, and SV-1 must not be released without it.
2. A retired master key whose deletion failed stays in the keyring, with nothing naming it.
3. Values that `managed-secrets.json` does not list are never deleted by a key rotation (fixed in SV-8).
   `rotate_master_key` refuses with `unlisted_values` before it changes a file or a key. If the list is lost while a rotation
   is already pending, that rotation stays pending with both keys until the list is back, so every open needs the keyring.
   A create cut off before its metadata was written leaves such a value too, and it looks the same on disk. Nothing calls
   `rotate_master_key` yet. Whoever adds a caller also has to offer a way to resolve these values.
4. A damaged sealed copy beside its journaled plaintext ends the migration with that secret refused. Nothing is deleted.
5. A secret an older release writes after the migration stays in plaintext until the person sets or revokes it.
   `VaultStatus.plaintext_left` counts these files.
6. Putting back a complete older copy of the folder is not detected.
