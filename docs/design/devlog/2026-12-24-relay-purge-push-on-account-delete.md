# Relays erase push registrations when an account is deleted

## Goal

When a person deletes their account, the relay forgets the push tokens of that account's phones at once, in memory and on
disk, and sends them nothing more (App Store 5.1.1(v), Google Play account deletion).

## Baseline & Audit Evidence

- Baseline `2634dfb309` (2026-12-24). Observed: `account_deleted` closed sockets and revoked entitlements, and left every
  registration in place, in `pen/internal/relayserver` and in `crates/goat2-pen-relay`. The new tests failed on both first.
- goat-cloud (read at its main branch) sends `{sub, reason: "account_deleted", revokedAt, expiresAt}` once to each relay's
  `POST /revocations/push` and does not retry. `admin_revoke` uses the same `sub` form.
- A registration's `accountId` is always the account of a verified entitlement, so the stored records already name the account. The
  store format is unchanged.

## Decisions

- Only the reason `account_deleted` erases. Any other revocation of an account keeps its registrations.
- The erase drops the registrations from memory, journals a `del` for each and rewrites the snapshot, so neither file holds a
  token afterwards. It also rewrites when memory holds nothing but the files may (an earlier unregister, a failed erase, or a
  refused register that could not be cut from a broken journal).
- A store that cannot be rewritten answers 503, and the background sweep retries until it can. A full revocation store still answers 507 and
  still erases.
- A register checks that no account was erased since its entitlement was verified, and verifies again if one was.
- `account_deleted` ends every entitlement of the account whatever its issue time, so a relay clock that runs behind lets none through.
- Queued alerts are sent only while the registration they were queued for exists. This now also applies after an unregister.
- Start-up removes snapshot temp files left by a crash.

## Active Branches/SHAs

| Branch | Scope | Base |
|---|---|---|
| `fix/relay-purge-push-tokens-on-account-delete` | Go and Rust relays | `2634dfb309` |

## Verification Proofs

Results are on the pull request, which names the commit they ran on.

NOT RUN: a deletion against a deployed relay, live APNs or FCM.

## Open Gaps

1. goat-cloud sends the deletion once. A relay that is down, unreachable or shutting down (503) at that moment, or that crashes before it
   has rewritten its files, can keep or bring back the registrations until the event is sent again. goat-cloud should retry until each relay answers 200, or relays should read its revocation feed at start-up.
2. Relays keep revocations in memory only. After a restart, an entitlement issued before the deletion works until it expires (at most 60
   minutes) and could register a phone again, unless the event is sent again.
3. An event past its `expiresAt` is refused (400), so sending an old one again needs a new `expiresAt`.
4. An alert already being sent when the deletion arrives is not recalled.
5. The Go relay ignores a failed directory flush after replacing the snapshot. The Rust relay reports it.
