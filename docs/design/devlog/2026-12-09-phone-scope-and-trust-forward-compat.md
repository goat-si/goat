# Phone speech/script scope and forward-compatible trust levels

## Goal
Two phone host hardening items from `docs/backlog/P2.md`: a paired phone's HTTP speech routes and project script edits
follow the same scopes as host policy, and a host rolled back to an older build keeps phone pairings that a newer
build wrote with a trust level it does not know, without ever authorizing them.

## Baseline & Audit Evidence
Baseline `b3a2e624ee` (`origin/goat2`, 2026-12-09).

- Observed: the phone router gated `/ws/speech/{session_id}`, `/api/voice/prewarm` and `/api/voice/transcribe` only on
  pairing membership (`require_paired_phone`), so a pairing narrowed to `orchestration:read` could transcribe.
- Observed: `create_project` and `update_project` sat in the `orchestration:operate` group whether or not they set
  scripts.
- Read (GOAT 1, `dev`): voice input requires `orchestration:operate` (`apps/server/src/voiceTranscription.ts:446`,
  `docs/internals/voice-input.md` "Both require the environment's operate scope"); script settings need
  `settings:write` (`packages/contracts/src/auth.ts` `requiredScopesForServerSettingsPatch`).
- Observed: `StoredPhone.trust_level` was the closed `PhoneTrustLevel`; one unknown value made `phones.json` fail to
  parse, so the store moved the whole file aside and started with no phones.

## Decisions
- Speech scope is `orchestration:operate` (GOAT 1 parity), checked by a route layer on the three speech routes from the
  live grant; same-account clients get owner scopes as on `/ws`.
- Script edits need `orchestration:operate` + `settings:write`. `create_project` with any `scripts` value (`[]` included, which can revoke
  setup-script approvals) needs both, as GOAT 1 `requiredScopesForProjectMutation` does; without `scripts` it keeps operate.
  Review P3 1 (Grok 4.7) moved `[]` into the gated case.
- The open type lives in the store (`StoredTrustLevel`, `crates/goat2-host-mesh/src/phones.rs`), not on the wire: the
  host never sends an unknown level because such a row never gets a session. No contract or TS binding changed.
- Unknown rows stay in the Pen client list. Dropping them would let a vouched list (Pen v1.8) tell the phone it is
  unpaired, which a phone acts on; the host refuses the delivery itself (`lists` is false).
- Fields a newer host added to a row are kept (`newer_fields`), so "verbatim" covers the whole row.
- A non-string trust level is still a broken file (moved aside), as before.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile_phone_scope_and_trust_forward_compat` | mobile phone scope lane | both items | red tests `c5191f46a2`, fix `7cd6861f5a` (2026-12-09) |

## Verification Proofs
- Red first on `c5191f46a2`: `cargo test -p goat2-host-ws --lib -- scope_tests` failed both tests (read-only pairing got
  200 from prewarm; operate-only pairing allowed a script edit); `cargo test -p goat2-host-mesh --lib --
  unknown_trust_level` failed ("the file parsed": the file was moved aside).
- Green after `7cd6861f5a`: see the PR for the full command list and counts.

## Open Gaps
- Review P3 2 (Grok 4.7, fix forward): a trust level longer than 64 bytes, a non-string level or any other invalid
  row still moves the whole `phones.json` aside, with its owner rows. Nothing in it is authorized afterwards; a
  per-row quarantine would keep the siblings.
- The mobile client does not yet hide script editing or voice input for pairings without these scopes; the host refuses
  them. Today every pairing is an owner pairing, so no user sees the refusal.

