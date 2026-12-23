# Answering another machine's requests from any device (host part)

## Goal
A phone paired only to a hub answers Resend and Drop of a thread on another machine straight from the Inbox, also with
the phone builds people already run. A question, an approval and a decision name their exact request, so a client that
opens the thread answers that one. Nobody approves anything from a summary alone.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `79e44965b7` (2026-12-23). The two audits this work follows were made on `9aa82b7676`.

- Observed: `NeedsYou` held only `kind` and `summary` (`crates/goat2-contracts/src/card.rs:276`), so a hub could not
  name the request.
- Observed: two copies of the hub's item builder (`crates/goat2-host-ports/src/bot/decisions.rs:221`,
  `crates/goat2-host-ws/src/ws/feeds_inbox.rs:220`) sent every request without `dock` or `pending` and with an invented id.
  They differed: only the second skipped fenced threads.
- Observed: the path phone -> hub -> owner accepted `resolve_request` with `machine` already, with no test that used a
  phone connection.
- Observed: a first message that is only a photo named its thread `[Attachments: IMG.png]`
  (`crates/goat2-host-kit/src/media_turn.rs:104`). The automatic title fires only while the card still has that exact
  text (`crates/goat2-host-kit/src/title_prompt.rs:456`), so a readable seed alone would have stopped it.

## Decisions
- (owner, 2026-12-23) A full-access escalation (`escalation_`) is answered only in the desktop app of the machine that
  asks. Its id is never put on a card. The hub's builder drops one as well, should an owner send it.
- (owner, 2026-12-23) A relayed Resend is sent as complete: `dock`, `pending` and `truncated: false`. The failure reason
  is not in the item. Clients show it after they load the thread.
- (owner, 2026-12-23) Questions, approvals and decisions carry `dock` with `truncated: true` and no `pending`. Sign-in,
  secret and handoff keep the item they had, because a filled `dock` would let installed Android builds enable them.
- (lane, review round 1; approved by the origin) A question, an approval and a decision keep the hub's placeholder id, although the audit's table
  gives them the owner's. An iPhone paired to both machines keeps one record per item id
  (`apps/mobile-ios/Sources/Core/RPC/LiveGoatCoreClientFrames+Ingestion.swift:537`), so a summary under the owner's id
  took the options of the owner's complete item away: a chosen option went out as free text, or was refused. `dock`
  names the exact request, so nothing is lost for matching.
- (lane) A usage limit and a kind this build does not know keep the old item too.
- (lane) An empty id, or one that would make the item id longer than `DECISION_ID_MAX_CHARS`, counts as no id.
- (lane) The shared builder reads the hub's inbox index, as the live feed did, and skips fenced threads for both callers.
- (lane) `card.rs` was over 1,000 lines. Its request, run wait, title regeneration and card file types moved to
  `crates/goat2-contracts/src/card/`, unchanged and exported under the same names. The tests of
  `crates/goat2-host-core/src/bot/decisions.rs` moved to `decisions_tests.rs` for the same reason.
- (lane) A media-only thread is named after its first file, plus `+N` for more. A file without a readable name (a UUID, as
  phone photo pickers write) reads Photo, Video, Audio or File. The automatic title still replaces it.

| Kind, when the card names a request | Inbox item from the hub |
|---|---|
| Resend | the owner's id, `dock`, `pending`, `truncated: false` |
| Question, approval, decision | the hub's placeholder id, `dock`, no `pending`, `truncated: true` |
| Sign-in, secret, handoff, usage limit, unknown | as before |
| Any kind, no id (older owner) or an escalation | as before |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_host_b27_cross_device_answers` | Host-B27 lane | Contract, store, hub Inbox, tests, media title | see the branch (2026-12-23) |

## Verification Proofs
On `ee8f6eadb9` unless another commit is named. All builds with `-j 1` on a shared 15.7 GB Linux machine.

- Red first, on the baseline source: the 4 tests of `needs_you_request_id.rs` (thread store), 4 of the 6 hub item tests and both
  media title tests failed for the missing behaviour. The other 2 hub item tests cover behaviour that stays.
- `cargo test -p goat2-host --test remote_thread_view` -> 72 passed, the 6 new phone tests among them. These 6 were first run
  with the change in place, so they are coverage and were not seen red.
- `cargo test -p goat2-contracts --test generated --test needs_you_request_id --test frozen_v1 --test roundtrip
  --test golden_fixtures` -> passed on the source of `49a161c8ee` (contracts unchanged since). Schemas were regenerated with
  `GOAT2_CONTRACTS_BLESS=1`, and the change only adds the field.
- `cargo test -p goat2-thread-store -p goat2-mesh` -> one failure,
  `remote::tests::events_go_out_in_change_order_across_a_detach_and_reattach` (`crates/goat2-mesh/src/remote_tests.rs:574`). The
  test races with itself: its second thread can detach before the first takes the lock. It passed 2 of 20 runs alone.
  Inferred from the code to be older than this branch, which changes no production code in that crate. NOT RUN on the baseline.
- `cargo test --lib`: goat2-host-ports 599, goat2-host-kit 430 passed. Filtered to the touched areas: goat2-host-ws 109,
  goat2-host-core 113, goat2-host-mcp-dispatch 21, goat2-host-scheduler 41 passed.
- `cargo test -p goat2-host --test core_behaviour --test inbox_feed --test inbox_frames --test seam_contracts --test thread_title`
  -> one failure, `an_unsafe_instance_id_is_refused_before_any_folder_exists`: it needs that no file named x is beside its temp
  folder, and this machine had one from the day before. With a clean `TMPDIR` it passed 3 of 3 runs.
- `cargo clippy --all-targets -- -D warnings` on the 11 touched crates, `cargo fmt --all --check`, `scripts/check-layers.py` and
  `scripts/check-discipline.ts`: clean. Every changed production Rust file is under 1,000 lines.
- `pnpm check:ratchets` stops at `ts-orphan-exports-and-stubs` (221 / 211). The baseline gives the same 221. All numeric ratchets,
  measured separately, are within their limits.
- Independent review (`anthropic/claude-opus-5-6`, high), two rounds. Round 1 on `49a161c8ee`: FAIL with one P1, the shared item id.
  Round 2 on `ee8f6eadb9`: PASS, 0 P0 and 0 P1. Permissions, escalations, peer roles and informed approval passed.
- NOT RUN: the full workspace suite, macOS or Windows, the web and mobile test suites, a simulator or a real phone against two
  live machines.

## Open Gaps
- P2, Web, fix before or together with a release of this change: a relayed decision can now be answered in the Inbox once its
  thread is loaded, and its card is keyed by the item id (`apps/web/src/inbox/InboxDecisionDetail.tsx:331`). When a newer
  decision of the same thread takes the item over, the selected option and the typed text stay, with Submit enabled. A
  question's draft is lost in the same case. This is step W2 of the audit: key the card by the request, and keep the shown
  request while it is open, also in the check of `InboxBridge.tsx:190`.
- P2: an owner that updates before its hub leaves the hub with saved cards without the id. The updated hub resumes from its
  saved cursor (`crates/goat2-host-mesh/src/remote_links.rs:136`), so a request already waiting keeps its placeholder until
  its thread changes or the owner restarts. Updating the hub first avoids it.
- P2, iOS: `dock` also puts the request id into the same iOS record table (line 538). On an iPhone paired to both
  machines, a typed reply from a notification is then sent without the question's id, as plain text, and a reply that names
  an option of a decision goes out as free text. The iOS part should let the owner's own item win.
- P3, Android: the child requests of an open thread are read without deduplication
  (`features/threads/detail/ThreadChildApprovals.kt:207`), so a phone paired to both machines shows a second row for the same
  request. It cannot be answered from.
- Installed phones answer a relayed Resend only when both the owner and the hub run this version.
- A card names one request, the newest. An older open request of the same thread appears after the newer one closes.
- iOS and Android still have to load the thread before they enable a relayed question, approval or decision. Web does, and
  still lacks approvals.
