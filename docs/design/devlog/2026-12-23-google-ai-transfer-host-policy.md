# Google Workspace AI-transfer policy, enforced by the host

Status: CHECK. All eight slices are built, and every P0 and P1 finding listed in the audit log is fixed.
The work moved to branch `feat/google-ai-transfer-host-policy` on 2026-12-24, which closes the gaps
listed under "Continuation". Work class C4.
Base: `bd137fffd7ce9f511e8278e1b5246780856409d6` (`goat2`).

## Goal

Google Workspace data (`gmail`, `google-calendar`, `google-drive`, `google-docs`, `google-sheets`,
`google-slides`) reaches an AI provider only when the host allows it. Ordinary chats on every
provider, Gemini included, keep working. The host decides; clients only show the state.

## Decisions received

- Gemini API keys are blocked by default. A person can attest that one exact key is on paid billing
  (Option A, relayed by the coordinator thread on 2026-12-23). Transfer consent is still required.
- Antigravity `oauth-personal` stays blocked with its own reason, with or without telemetry disabled.
- Cursor, with any sign-in, and Grok account sign-ins are blocked until official terms or an opt-out
  guide exist (owner decision relayed by the coordinator thread on 2026-12-23). A Grok session that
  uses an xAI API key stays `commercial_or_api_confirm`.
- Both commands are available on the local UI and the owner phone.
- Deleting data on disconnect runs in another lane.

## Wire contract (additive)

`ConnectorsSnapshot.googleAiTransfer?`, `googleAiTransferPerBot?` (bot id to state) and
`googleAiTransferPerProvider?` (provider instance or reserved id to state, so a person can consent for
any receiver, background models, voice and media included). State fields:

| Field | Meaning |
|---|---|
| `policy` | `personal_plan_confirm`, `free_gemini_blocked`, `commercial_or_api_confirm`, `local_only` |
| `providerId?` | provider type, for example `antigravity` or `codex` |
| `providerInstanceId?` | exact provider instance id, or a reserved id for voice and media keys. Clients send it back unchanged to the paid-key command |
| `accountId?` | opaque digest of the account, never an email or a key |
| `planTier?` | normalised plan or sign-in kind |
| `fingerprint?` | keyed digest of provider instance, account, plan, credential and paid-key statement |
| `reason?` | stable code, listed below |
| `canAttestPaidGeminiKey?` | the host can read the exact key, so the paid checkbox applies |
| `paidGeminiKeyAttested?` | a matching attestation is stored |

Reasons: `gemini_api_key_unverified_billing`, `antigravity_personal_telemetry_unverified`,
`gemini_key_not_ruled_out`, `unverified_provider_training_policy`, `unknown_provider_or_plan`.

The four policy values are fixed with the clients, so a blocked Cursor or Grok account is sent as
`free_gemini_blocked` with the reason `unverified_provider_training_policy`. Clients must choose their
text from `reason`, or they would call Cursor a Gemini plan.

- `POST /api/connectors/google-ai-transfer/consent` with `connectorId`, `fingerprint`, `consented`.
- `POST /api/connectors/google-ai-transfer/paid-gemini-key` with `providerInstanceId`,
  `fingerprint`, `attested`.

Both answer 200 with the state after the change, plus `updated: true`. Both are mounted only on the local UI router and the owner-phone router, refuse a remote `machine`
parameter, and are listed in `goat2-client-core/src/contract_verify/http.rs`. They are not client
frames, agent tools, peer routes or host settings.

## Refusals (stable codes)

| Case | Status | Code |
|---|---|---|
| Fingerprint sent by the client is not the current one | 409 | `google_ai_transfer_fingerprint_stale` |
| Blocked sign-in | 403 | `google_ai_transfer_blocked`, with `reason` |
| No stored consent for this connector and fingerprint | 403 | `google_ai_transfer_consent_required` |
| A stored consent is for another account, plan or key of the provider in use (install and sign-in) | 409 | `google_ai_transfer_fingerprint_stale` |
| Policy, taint, key store or active run record unavailable | 503 | `google_ai_transfer_unavailable` |

HTTP routes put the code in `code`. The MCP gateway puts it in `error`, as its other refusals do.

## Connecting an app

`UpsertMcpServer` is the one place every install passes, from the catalog, an approved request or a
custom server. `begin_login` is the one place every sign-in passes: local window, phone, relay and
peer. Both refuse a server recognised as Google Workspace by preset, name or URL, unless one of these
is true:

- a person agreed for every connector it stands for, with the current fingerprint of an AI set up here
- an AI in use (the main bot's or another bot's) is `local_only`

The refusal names what the person can settle first: a changed account, then missing consent, then a
blocked AI. A refused sign-in answers `code` with the policy's code and `error` with
`invalid_request`, because older clients read a closed list there. A refused install restores the
record that was there before. A server saved switched off is not checked until `PatchMcpServer`
switches it on, which asks the same question. A sign-in that ends after consent was withdrawn is
refused before a token is fetched.

Signing out of every account, removing the server, uninstalling and the confirmed disconnect each
delete the consent for that server's connectors and stop runs that may no longer continue. Signing out
of one of several accounts keeps it.

## Classification

Pure logic in `goat2-host-connectors`, for a whole provider instance. First match wins.

1. A Gemini API key is in use: blocked. A matching paid attestation makes it
   `commercial_or_api_confirm`. An Antigravity `agent-platform` sign-in that uses an API key counts here.
2. Antigravity `oauth-personal`: blocked.
3. Cursor, and Grok unless its sign-in kind is `api_key`: blocked. Grok reports account sign-ins as
   `cached_token`, and a missing or unknown kind is blocked too.
4. OpenCode or Pi: any unattested Gemini key in the instance blocks it, because a subagent or helper
   model can pick another provider. The probes must keep each provider's type and base URL. If they
   cannot be listed, the instance is blocked with `gemini_key_not_ruled_out`. The paid checkbox is
   offered when the exact key is known: the engine reports that all its Google models come from its
   built-in `google` provider at Google's own address with no key in a config file, and every key in
   its `auth.json` and environment is a plain value. The statement covers all of those keys together.
   A key or an extension among Pi's launch arguments hides which key is used, so it is never offered
   then, and nobody can consent.
5. A runtime the host itself has verified as local: `local_only`. A loopback address proves nothing,
   since a local proxy can forward anywhere. Nothing sets this today, so local endpoints ask for
   confirmation until a verified local runtime exists.
6. An explicit per-driver list of API, Team, Business and Enterprise sign-ins:
   `commercial_or_api_confirm`. `derive_auth_source` is not used, because it guesses.
7. Everything else: `personal_plan_confirm`.

Key detection includes `GOOGLE_GENERATIVE_AI_API_KEY`. A missing, cached or timed-out probe counts as
unknown. Every voice and media key has a reserved id, for example `live-voice:gemini` or
`live-voice:openai`, and needs its own consent.

## Stored records

- Consent and paid attestation live in their own file with private permissions, outside host
  settings. The digest uses the host's private key store. Without a durable key store, keys stay blocked.
- Taint is a new thread log event holding the set of connectors, folded into the thread state, with
  an initial value inside `ThreadCreated`. A missing value means unknown and triggers a scan. An
  explicit empty set means clean. Clear, rewind and branch switches never remove it. It is not on the
  thread card, so clients do not receive it.

No raw key, email or token is stored, logged or returned.

## One check before content moves

Content moves to another thread or model in this order:

1. Check the receiver's provider against the receiver's taint plus the incoming taint.
2. If refused, write nothing and deliver nothing, so a refused read never taints an ordinary chat.
3. If allowed, write the receiver's taint durably, then deliver. If that write fails, deliver nothing.

At turn start the host stores the final model selection and sign-in fingerprint for that run and
process. The gateway and tool results check this record, never the thread card.

The audited plan had a policy lock. The build has none, because holding one across a model or upstream
call can deadlock. Every path reads the stored policy again instead:

- A turn is checked early, after model routing, and once more inside the send gate at the provider write.
- The gateway checks before the call leaves, before the retry after a 401, and before each part of the
  answer goes back. A streamed answer ends at the first event after consent ends.
- Withdrawing consent or a paid-key attestation is saved first. Then every running turn whose thread
  holds data that its account may no longer get is stopped.

A thread with no taint never needs a fingerprint, a key store or a finished probe. An unknown identity
refuses Workspace transfers only.

## Ordinary and older threads

1. New threads start with an explicit empty set and are never scanned.
2. An older thread is scanned once, when something first needs the answer, and the answer is saved. The
   scan looks for the six connectors in stored server and tool names, and follows the threads the
   content came from. Everything else counts as clean.
3. Names match by whole parts, so `golang-docs` is not Google Docs. A tool title in free text is not a
   name.
4. If the log cannot be read, only that turn is refused, with a message to retry.

The audited plan also had a marker for "a Google Workspace server has existed here". It was meant to
stop unidentified servers from tainting old threads. The scan never taints on an unidentified server,
so the marker would change nothing for them and was not built.

## Enforcement

| Path | Rule |
|---|---|
| Tool call | check before the approval tiers in `gateway.rs` run, and write taint once they allow the call. Auto review checks its own model, because it receives the arguments. Recheck before the 401 retry and before returning the answer |
| Other gateway requests | refuse `GET` with 405, because the side stream can replay answers and clients work without it. Check every message or batch with an item outside setup, `ping`, `tools/list` and `prompts/list`. Allow `DELETE` |
| Peer MCP proxy | refuse the six connectors, matched by id, preset and upstream URL, because the request does not say which model gets the answer |
| Approved draft send | record taint only. The answer goes to the person |
| Unmanaged servers | leave out HTTP and stdio servers recognised as Google Workspace unless the gateway handles them. Taint the thread when an engine reports a tool of such a server it loaded itself. Tools GOAT mounted (`<name>_goat`) are left to the gateway, so a refused call does not taint an ordinary chat |
| Older threads | follow the rules above, and follow fork, side chat, parent and merge sources |
| Model switch | refuse at the switch, deferred bot switch included |
| Turn start | early check, final check in `turn_start_refusal` after model routing, then a send gate at the provider write with its own refusal reason, installed even when there is no memory policy |
| Steer and goal resume | record incoming taint, check the running turn's record, then send |
| Running session | a confirmed credential or account change restarts it. Workspace transfers need a matching fingerprint |
| Forks | initial taint inside `ThreadCreated`, source taint merged again just before creation, saved-launch retry included |
| Side chats | merge the parent's taint after reading the parent text, on every turn and steer |
| Between threads | children, sends, results, reports, merge back, thread mentions, bot brief, `thread.read`, `thread.search`, `thread.wait`, boards and memory recall use `admit_content`. A refused child result reaches the parent as a short "withheld" notice |
| Other machines | refuse to send tainted content, bot conversation copies and thread moves included. An answering host leaves tainted threads out of what another machine's agent reads or searches. A Hub move carries the mark. Clean launches and sends go on |
| Background models | title, git and PR text, prompt suggestions, extraction, dreaming, proactive messages, auto review, schedule filter, Artifacts AI and cache keep-warm take a taint argument. Refused targets leave the candidate list. With none left the job is skipped, and auto review asks a person |
| Cloud sessions | refuse `cloud.start` from a chat that may hold Workspace data, before a person is asked and again before the command |
| Voice and media | check the stored key before session context, added context, speech or media requests |
| Scheduled routines | every firing starts a normal turn, so the turn and tool checks above apply, team routines included |
| MCP event triggers | an event from a Workspace connector puts its payload in the prompt, so it taints the run before the input is queued |
| Proactive checks | they read threads, GitHub, Slack and Discord and call no MCP connector; a test keeps it so. `harvest_threads`, `snapshot_recent_open_threads` and the unanswered-question reader share one filter that skips tainted and unscanned threads before reading their title or question, so they give no item, no `project_memory_updates` entry and no text to the message writer. The read position still moves past them |

## Known limits

- A full-access agent running as the same user can edit the host's files. The repository already
  accepts that boundary.
- Taint does not follow files an agent writes to disk.
- A project MCP server loaded by an engine itself can send Workspace data before the host sees the
  tool item. Later turns and switches are then checked.
- Data already sent cannot be recalled.
- An older thread that used a removed server with a custom name and unfamiliar tool names is not found.
  Accepted: confirmed by the coordinator thread on 2026-12-23. The PR body must state it.
- The first tool result that names many older threads reads each of their logs once.
- A goal resumed after an account change is refused until a new message restarts the session.
- After a disconnect the mark stays on every chat that held the app's data, also when that data was
  removed. Such a chat needs a new consent, or a local model, before it continues.
- An HTTP server that relays to Google is recognised when its name, preset, host, path or query names
  the app. A relay whose name and address both say nothing about Google cannot be told apart, nor one
  that puts the app before `google` in its path.
- A relay that is recognised but is neither a GOAT connector nor signed in through GOAT stays out of
  sessions, also after consent.
- A chat that starts before the first check of its provider has ended gets no Google data in that turn.
  The next message starts the session again.
- A Pi extension in Pi's own folder that registers its own `google` provider with another key is not noticed. Neither is
  a project's own OpenCode config, since the check runs outside any project.
- An API key that no account, environment variable or known file names has no fingerprint, so nobody
  can consent for it. Pi and OpenCode sign-ins without an account id are treated the same way.
- `decision.answer` marks the asking chat before the answer is checked for validity.
- `bot.create`, `bot.update` and `connector.set_instructions` can carry text a person approved into other
  chats. They are not screened.
- On an OpenAI Live Voice call the page itself sends titles, excerpts and recent messages, at the start, on
  updates and as answers to the model. They can come from chats of other linked machines. This host does not
  know their marks, so it cannot refuse for them. Closing this needs a change in `apps/web/src/voice`.
- With another machine linked, a Codex voice call on the older protocol gets no text about chats unless
  every app is allowed for Codex, also on hosts that never used Google.
- A chat whose log cannot be read counts as holding data, so it blocks OpenAI voice calls too.
- The host ends an OpenAI call by telling the page. It cannot cut the page's own connection.
- A message proposed in a voice call and approved by the person does not mark the chat it goes to.
- A cloud session's own account is not covered by consent. An agent in a chat with Google data cannot
  start one (`cloud.start` is refused). What a person types into a cloud session is not checked.
- OpenCode 2 stays blocked until its real provider response is captured.

## Small additions

- `--disable-telemetry`: `agy acp` 1.6.3 lists it in its help (observed). The managed
  `agy_acp_server` is not installed here, so its support is not verified. The flag is passed only to a
  runtime known to support it.
- A Google Workspace server that answers 429 or `RESOURCE_EXHAUSTED` gives `google_quota_exceeded` and
  a plain message with no upstream body. It says "today" only when the error names a daily limit.

## Build order

One PR, one commit per slice, each with tests that fail before the change.

1. Contracts, probe fields, classifier, server matching, stores and the policy lock.
2. Taint event, host marker, scan and `admit_content`.
3. Run record, send gate, session stops, then the two commands.
4. Forks, side chats, turns and steering.
5. Auto review, gateway, quota error, unmanaged servers and peer proxy.
6. Content between threads and machines, proactive checks included.
7. Background models, voice and media.
8. Antigravity telemetry flag.

The PR is not ready until all eight are in, because a partial set would look enforced and still leak.

## With the confirmed disconnect

The Google disconnect work landed on `goat2` first. `WsHost::google_ai_transfer_enforced()` now answers true
when the host has the connector records it checks against. Together with the purge and a client that shows
the disconnect preview, this makes `googleDisconnectPurgeSupported` true, and such a client may offer new
Google connections. At the gateway the transfer check runs before the disconnect record is written, so a
refused call never makes a chat part of a later deletion.

## Out of scope

`apps/web`, `apps/mobile-*`, `sign_in_scopes()`, OAuth flow and discovery, memory harvester exclusions,
`gateway_tiers.rs` log scrubbing.

## Continuation (2026-12-24)

Merged with `goat2` at `6e566d5b856a2eff1b0b6cdc97b5883adae3a36e`. New here:

- The install and sign-in gate, and consent deleted on disconnect.
- Paid-key statements for Pi and OpenCode, and fingerprints that follow an API key.
- Withdrawing a paid-key statement deletes the consents given under it.
- Both commands answer with the updated state.
- `cloud.start` refused for a chat with Google data. The tool landed on `goat2` after the last review.
- Tests for the marks a deleted chat and its artifacts leave, and for calls during an unfinished
  disconnect.
- Merged again with `goat2` at `6cf5b5f705` and `7d4c0c8129`. For the line budget these moved out of `goat2-host-core` unchanged:
  `stop_on_signals` to `goat2-host-service`, `cua_event_lines` to `goat2-host-screen`, `portable_fork_input` and
  `unoffered_model` to `goat2-host-ports`.
- Merged again with `goat2` up to `35f7f0c3a7` on 2026-12-25. Upstream had moved some of the same helpers, so
  its copies are used. A connector made from the new REST template runs in the same gateway, so one that
  points at Google is checked by its address, at install and on each call.
- Memory takes nothing from a chat with Google data, not even what the person said. A reply quotes the
  answer, and an answer after a restart repeats the agent's question, so both would carry Google content.
- Looking through an old thread no longer changes its `updatedAt`. It moved old chats to the top of
  every list, and a list from another machine skipped a thread between two pages.
- Live Voice: a page can quote any chat it shows. Text it writes for Codex is dropped, and an OpenAI
  call is refused or ended, when some chat here holds data that vendor may not get. The first such
  check looks through every older chat once.
- One marked chat in a batch `thread.status` costs only its own row.
- Consent is also deleted on disconnect when the sign-in store did not open.

## Audit log

- Continuation, closure check of the final diff (2026-12-25, same reviewer, at `40ae78d985`): FAIL, no P0.
  Both earlier P1 are closed. Two P1 in Live Voice, which no review had covered: text a page writes for
  Codex, and OpenAI calls that the page holds itself, could quote chats the host did not check. Both are
  fixed, and the new tests failed without the check. Second check at `2bb0c1a61f`: PASS, no P0 or P1.
  Fixed after it, from its P2 notes: a chat restored from a Hub during a call is looked at too.
- Continuation, final diff (2026-12-25, another new reviewer, read only, at `843e3d0f3a`): FAIL, no P0 and
  two P1, both from a change made after the last pass that let memory keep the person's words from a chat
  with Google data. That change is taken back, and a test replies with a quoted answer.
- Continuation, second closure check (2026-12-24, same reviewer, at `18c86a3640`): PASS, no P0 or P1.
  Fixed after it, from its P2 notes: the fragment and query names of an address count again, and quoted
  logins are dropped. Left as they are: a documentation server at an address such as `/google-api/docs`
  counts as Google Docs, and a program given a `www.googleapis.com/auth` scope counts as all six apps.
- Continuation, closure check of round 2 (2026-12-24, same reviewer, at `9ea50c97a2`): FAIL, three P1 in
  the matcher. The email rule skipped packages installed over `git@`, a program's URL was still read as a
  plain name, and `mcp` or a version between `google` and the app hid the relay. Arguments and addresses
  now go through one splitter, and a table test covers these forms.
- Continuation, round 2 (2026-12-24, another new reviewer, read only, at `5d3f8a6b28`): FAIL, no P0 and
  two P1, both in the server matcher. A relay with `google` and the app in separate path segments was
  missed, and a program started with a person's Gmail address counted as Gmail and left every session.
  Both are fixed, and the new tests failed on the old code first. Also fixed: a late sign-in no longer
  signs out another account, and key headers of a single Pi model count.
- Continuation, round 1 (2026-12-24, new independent reviewer, read only, at `51a90665ea`): FAIL, no P0
  and three P1. A Pi key among the launch arguments was ignored, `PatchMcpServer` switched a Google
  server on unchecked, and an HTTP relay named by its address only was not recognised. All are fixed,
  and each new test failed on the old code first. Also fixed from its P2 notes: a sign-in that ends
  after consent was withdrawn, a Gemini key stored since the last check, a Claude key nothing names,
  key headers in Pi's `models.json`, key files read on async threads, and a key replaced while the
  engine starts.
- Final diff, round 2 (2026-12-24, new independent reviewer, read only, at `fa59f9ab52`): FAIL, no P0 and
  five P1. It closed all ten findings of round 1. New: a wait that went on in the background, a worker's
  question to its parent, the `goat://threads/<id>/replies` resource and an edit of another chat's
  artifact were not screened, and a refused resource read on Claude marked an ordinary chat. All are
  fixed. Every new test was run against the old code first and failed there.
- Also fixed from its P2 notes: a parent is told that a child ended when its words were left out and the
  waiter was gone or the host restarted, a move with a lost start answer stays unconfirmed, and an
  engine's own server named `goat-gmail` is recognised.

- Final diff, round 1 (2026-12-24, independent reviewer, read only, at `018f0e661d`): FAIL, no P0 and
  ten P1. Hub moves and thread offload lost the mark, peer search and local answers or queue edits were
  not screened, quoting the "withheld" notice passed the check, engine-reported tools never tainted a
  thread, program servers were missed by URL, short names matched ordinary servers, Live Voice refused
  every start, and withdrawn consent did not stop a run. All are fixed with regression tests, except
  that the marker asked for with the name matcher was left out for the reason above.
- Found while checking those fixes: a Gmail call the gateway refused was still reported by the engine and
  would have tainted an ordinary Gemini chat. Fixed, with a test.

- Round 2 (2026-12-23, same reviewer, read only): FAIL. P0: unknown counted as tainted would block normal
  Gemini chats. P1: lock deadlock and long holds, stops before the denial, refused reads tainting the
  receiver, slow probes restarting sessions, no way to consent for most receivers, voice and media keys
  without consent, older peers losing clean work. All eight are in revision 3, with the new build order.
- Round 1 (2026-12-23, independent reviewer, read only): FAIL. P0: loopback treated as local, model
  prefix trusted for OpenCode and Pi, no record of the running model, side chats rereading the parent,
  peer proxy blind to the receiving model, missing paths between threads. All six and the nine P1
  findings are taken into this revision.

## Evidence

- Rule 3, the last three table rows and `providerInstanceId` were added after audit round 2 started at
  `a3c3587a11`. They need their own check before the build.
- Slice 1, first part (contracts, classifier, server matching, stores), run on 2026-12-23:
  `cargo test -p goat2-host-connectors` 52 passed, 16 of them new. `cargo test -p goat2-contracts` with
  `--test generated --test roundtrip --test golden_fixtures --test frozen_v1` 62 passed.
  `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` clean for both crates.
- Slice 1, probe field and provider facts, run on 2026-12-23: `goat2-engine-opencode` 496 passed,
  `goat2-engine-sdk` 202 passed (its `--lib` tests need `cargo build -p goat2-engine-sdk --bins` first),
  `gemini_api` in `goat2-engine-api` 3 passed, `transfer_facts` in `goat2-host-engines` 7 passed.
- Open in slice 1:
  - ACP registry agents do not list their model providers, so they stay blocked with
    `gemini_key_not_ruled_out`.
  - Checked and closed: the disk cache restores model lists only, never sign-in facts.
- There is no baseline run. It was stopped because editing started before it had finished building.
- NOT RUN: the other `goat2-contracts` tests, `pnpm check:ratchets`, `pnpm check:parity`,
  `scripts/check-discipline.ts`, TypeScript type checks.
- `kache` and the OpenSSL development package are missing on this machine. `goat2-mobile-transport`
  reaches `openssl-sys` on some targets.
- The `goat-discipline` skill is not installed here. The repository rules and the lane brief apply.
