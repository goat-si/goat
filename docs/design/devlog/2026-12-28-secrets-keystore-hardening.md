# Secrets and keystore hardening (P0-14a)

## Goal

Close the gaps that were live inside `crates/goat2-host-secrets`: an older copy of the vault folder opened without notice, a
crash could leave a master key in the keychain that nothing names, a request answered again got the same ref, and some
checks and writes had no limit or no lock. Follows [Secret Vault](2026-12-23-secret-vault-encryption.md), open gaps 2 and 6.

## Baseline & Audit Evidence

- Baseline goat2 5fdcd8358238. Observed: `cargo test --locked -p goat2-host-secrets` -> 348 passed.
- Observed on that baseline, with tests written first: an older folder brought a revoked value back, an interrupted rotation left
  its key after the next write, a request answered again reused its ref, a fill of the first answer overwrote the second one, and
  connector-secret writes did not wait for the store's lock.
- The crate has no named-pipe, approval-import or grant code. The origin of this lane decided not to add any (2026-12-28).
- Plan audit by Claude Opus 5.6: no P0, six P1. All six changed the design before the code was written.

## Decisions

- **Generation.** Every committed change writes `vault-generation.sealed` and then advances a counter outside the folder: a keychain
  entry beside the master key, or a file in `secret-files/` for the passphrase and environment-key backends. A folder behind its
  counter is refused. The folder is synced first; on Windows the renamed file is.
- **Failing closed.** A damaged or unreadable counter and a locked keychain refuse the vault. A missing counter is 0 only once the
  master key was read again from the same place. A process that has seen the vault keeps reading when the keychain locks later.
  Every change asks the keychain first, so a locked one refuses it before anything changed.
- **Revoking** never waits for the key store to agree. It is counted when it can be.
- **The counter belongs to the folder's path,** so a copied or moved data folder goes on as before.
- **Staged keys.** A new master key is listed in a `~staging` entry first and leaves the list before anything is sealed under it. What
  is still listed after the next committed change is deleted, from both macOS keychains.
- **Refs** are random 128-bit ids. The stored value names its request. Refs from an older GOAT work until they expire.
- **OAuth.** `save_refreshed` replaces only the session a refresh started from. Connector-secret and pending-revocation writes take the
  store's lock between processes.
- **Peer check.** The passkey bridge's checks share four places and a limit of 10 seconds. A stalled check keeps its place.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| fix/p0-14a-secrets-keystore-hardening | P0-14a | this entry | see the PR |

## Verification Proofs

Results for the final commit are in the PR body.

NOT RUN: any test on Windows or macOS, a live keychain, Credential Manager or Secret Service, a real downgrade and upgrade.

## Open Gaps

1. `McpOAuthTokenStore::save_refreshed` has no caller yet. `goat2-host-mcp` still saves refreshed records with `save`
   (`oauth/refresh.rs`, `oauth/flow.rs`), under its own record lock.
2. `ManagedSecretsVault::verify_passphrase` has no caller yet. Nothing asks a person for the vault's passphrase.
3. Putting back a backup of only the `secrets` folder makes the vault unavailable. The way out is the newer folder, or saving the
   secrets again in a new vault. There is no command to accept an older copy on purpose.
4. Not noticed: one older record put back alone, an older copy opened at another path, an older copy of a headless host's whole data
   folder, changes by an older GOAT, a revoke while the key store does not answer, and a plaintext copy from before the vault was sealed.
5. Windows named-pipe peer checks in `goat2-host-screen` and `goat2-phone` still run without this limit.
6. Before anything calls `rotate_master_key`: while a rotation is unfinished, reads need an unlocked keychain, and an older GOAT that
   finishes one leaves the generation file under a deleted key.
7. Before anything calls `verify_passphrase` for a remote person: limit how many checks run at once. Each takes 64 MiB.
