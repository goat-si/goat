# Google Workspace AI-transfer policy, enforced by the host

Status: PLAN, waiting for the independent security and plan audit. Work class C4.
Base: `bd137fffd7ce9f511e8278e1b5246780856409d6` (`goat2`).

## Goal

Google Workspace data (`gmail`, `google-calendar`, `google-drive`, `google-docs`, `google-sheets`,
`google-slides`) reaches an AI provider only when the host allows it. Ordinary chats on every
provider, Gemini included, keep working. The host decides; clients only show the state.

## Decisions received

- Gemini API keys are blocked by default. A person can attest that one exact key is on paid billing
  (Option A, relayed by the coordinator thread on 2026-12-23). The attestation changes the policy to
  `commercial_or_api_confirm`, so transfer consent is still required.
- Antigravity `oauth-personal` stays blocked with its own reason.
- Deleting past conversations on disconnect is out of scope.

## Wire contract (additive)

`ConnectorsSnapshot.googleAiTransfer?` and `googleAiTransferPerBot?` (bot id to state). State fields:

| Field | Meaning |
|---|---|
| `policy` | `personal_plan_confirm`, `free_gemini_blocked`, `commercial_or_api_confirm`, `local_only` |
| `providerId?` | provider instance id |
| `accountId?` | opaque digest of the account, never an email or a key |
| `planTier?` | normalised plan or sign-in kind |
| `fingerprint?` | digest of provider instance, account and plan |
| `reason?` | stable code, listed below |
| `canAttestPaidGeminiKey?` | the paid checkbox applies to this key |
| `paidGeminiKeyAttested?` | a matching attestation is stored |

Reasons: `gemini_api_key_unverified_billing`, `antigravity_personal_telemetry_unverified`,
`unknown_provider_or_plan`.

Commands, local UI and owner phone only, never callable by an agent:

- `POST /api/connectors/google-ai-transfer/consent` with `connectorId`, `fingerprint`, `consented`.
- `POST /api/connectors/google-ai-transfer/paid-gemini-key` with `providerInstanceId`,
  `fingerprint`, `attested`.

Both compare the fingerprint with the current one and refuse a stale one, so a person never confirms
an account they were not shown.

## Classification

Pure logic in `goat2-host-connectors`. Inputs: driver, sign-in kind, plan, endpoint, model provider,
and whether a Gemini key is in use. First match wins.

1. Gemini API key: blocked, unless a matching paid attestation makes it `commercial_or_api_confirm`.
2. Antigravity `oauth-personal`: blocked.
3. Verified loopback endpoint: `local_only`, no consent needed because nothing leaves the machine.
4. Verified API, Team, Business or Enterprise sign-in: `commercial_or_api_confirm`.
5. Everything else, unknown included: `personal_plan_confirm`.

An unknown sign-in that could be a Gemini key counts as rule 1.

## Stored records

- Consent: connector id, fingerprint, time. A changed instance, account or plan stops matching.
- Paid attestation: provider instance, account, keyed digest of the exact key, time. The digest uses
  the host's private key store. With no durable key store the key stays blocked.
- Thread taint: the set of Google Workspace connectors a thread has touched, written to the thread
  log before the upstream call. If that write fails, the call is refused.

No raw key, email or token is stored, logged or returned.

## Enforcement

| Path | Where | Rule |
|---|---|---|
| 1 Tool call | MCP gateway, before upstream dispatch; peer MCP proxy; approved draft send | check the model of the active run, then write taint, then send |
| 1b Unmanaged server | session MCP resolution | a server with a Google Workspace URL goes through the gateway or is left out |
| 2 Older threads | first check of a thread without a flag | scan stored tool calls for the connectors, save the result; an unreadable log counts as tainted |
| 3 Model switch | `switch_provider`, deferred bot switch, and again in `turn_model` before `run.started` | refuse a blocked target, or one without consent for every connector in the taint set |
| 4 Forks | `fork_thread`, `execute_pre_compact_fork`, side chats | copy the taint set at creation |
| 5 Background models | title, git and PR text, prompt suggestions, memory extraction and dreaming, proactive messages, auto review | drop targets the policy refuses from the candidate list; with none left, skip the job |
| 5b Live Voice | session start and thread context for a voice session (`goat2-host-speech`, `live_actions`) | classify the stored voice key by the same rules; give no tainted thread content to a refused voice provider |
| 6 Children and sends | child admission, `thread.send`, child results and reports, remote launch | copy taint to the receiver before delivery; refuse a blocked receiver; refuse a peer that cannot carry the taint |

The gateway lets `initialize`, `ping`, notifications and `tools/list` through. Every other method can
return Workspace data and is checked.

`turn_model` is the last check before a provider sees thread content, so it also covers queued input,
restarts and policy changes made after a switch.

## Refusals (stable codes)

| Case | Status | Code |
|---|---|---|
| Fingerprint sent by the client is not the current one | 409 | `google_ai_transfer_fingerprint_stale` |
| Blocked sign-in (Gemini key without attestation, Antigravity personal) | 403 | `google_ai_transfer_blocked`, with `reason` |
| No stored consent for this connector and fingerprint | 403 | `google_ai_transfer_consent_required` |
| Policy, taint or key store could not be read or written | 503 | `google_ai_transfer_unavailable` |

HTTP routes put the code in `code`. The MCP gateway puts it in `error`, as its other refusals do.

## Additions from the coordinator (2026-12-23)

- Both commands are also mounted on the owner-phone router, behind the same owner and scope check as
  the other connector routes, and listed in `goat2-client-core/src/contract_verify/http.rs`.
- Pass `--disable-telemetry` to the managed `agy_acp_server` when that version supports it, with a
  test. This does not unblock `oauth-personal`.
- A Google Workspace server that answers HTTP 429 or `RESOURCE_EXHAUSTED` gives
  `google_quota_exceeded` with a plain message and no upstream body. Google uses the same answer for
  short rate limits and daily limits, so the message says "today" only when the upstream error names a
  daily limit.
- Deleting data on disconnect runs in another lane.

## Questions for the audit

1. OpenCode and Pi can hold several model providers in one instance. Is the model prefix enough, given
   that a native subagent may pick another model, or must any Gemini key in the instance block it?
2. `thread.read`, `thread.search`, boards and memory recall can also move content between threads.
   Which must carry taint in this change?
3. Is the legacy scan complete when a log was compacted and its tool items were removed?
4. Can a policy change during a running turn leave a window between the check and the send?

## Tests

Each table row and each classification rule gets a test that fails before its change. Also covered:
stale fingerprints, a changed key clearing the attestation, taint surviving a restart, and an ordinary
Gemini chat that still runs.

## Out of scope

`apps/web`, `apps/mobile-*`, `sign_in_scopes()`, OAuth flow and discovery, memory harvester exclusions,
`gateway_tiers.rs` log scrubbing.

## Evidence

- NOT RUN: every build, test, lint and ratchet check. No code has changed yet.
- `kache` and the OpenSSL development package are missing on this machine. `goat2-mobile-transport`
  reaches `openssl-sys` on some targets.
- The `goat-discipline` skill is not installed here. The repository rules and the lane brief apply.
