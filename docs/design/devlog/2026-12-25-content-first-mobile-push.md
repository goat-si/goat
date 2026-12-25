# Content-first mobile push that always reaches the phone

## Goal

A phone alert says what the agent said, and it reaches the phone while the computer is on and in use. Approvals show the
exact request or offer no Approve button. Covers Slices 1 to 4 of the push spec. Slice 0 (Apple and Firebase
credentials, embedding the iOS extension) waits for the owner and is not touched.

## Baseline & Audit Evidence

Baseline `039284051d` (`goat2`, 2026-12-25), the commit the spec was audited on. All findings below are from reading code
at that commit.

- Any input on the computer in the last 60 s drops finished, failed and bot-reply alerts
  (`crates/goat2-host-ports/src/push/doorbell.rs:797`). An ask waits up to 30 s (`:763`).
- Only one bot reply can wait per computer, so a second bot replaces the first (`doorbell.rs`, `Replies`).
- `preview.rs` removes every `_`, `~` and `*`, so an approval can show another path than the one approved. Both phones
  remove them again (`HostPhoneAlertCoordinator.swift`, `PhoneAlertPreview.kt`).
- Not in the spec: request summaries reach the doorbell already cut to 200 characters without a mark
  (`crates/goat2-contracts/src/text.rs:4`, `engine_events.rs:338`, `inner_control.rs:453`). The full prompt is on the approval
  item: in the same append for a request inside a run, on the request itself for one without a run.
- Not in the spec: iOS drops the fallback copy of an alert in two places. The frame reader also remembers event ids
  (`LiveGoatCoreClientFrames+Ingestion.swift`, `handlePhoneAlertFrame`), before `LiveGoatCoreClient+BotHydration.swift:10`.
- Not in the spec: an open thread sends no read while replies arrive, only when it opens and when it is left
  (`ThreadMode.tsx:213`). Until now that did not matter because the viewing check dropped the alert.
- The relay forgets a device it did not queue (rate limit, full queue, no provider) and answers "duplicate" for one it did, so an
  alert may be sent again under the same event id (`goat2-pen-relay/src/extensions/push/service/notify.rs:419-452`). A device gets
  one token every 3 s and a burst of 10.

## Decisions

The independent plan audit (2026-12-25) found 12 blockers in round 1 and 3 in round 2. The decisions below include the fixes for all of them.

Delivery (Slice 1)

1. `HostNotificationSettings.phoneDelivery` is `always` or `when_away`, and `phoneOnlyWhenAway` is its mirror for older apps. Both are
   optional until one merge function has the current value, so "absent" is never mistaken for a choice. Loading a file:
   `phoneDelivery`, else `always`. Updating: a pair that agrees is taken. A pair that disagrees follows the mirror, because only an
   older app writes one member alone. One member alone is taken. None keeps the current value. The host stores and sends
   a matching pair, and new apps send one.
2. In `always` the presence checks do not run. In `when_away` an alert that would have been dropped is held, checked again when
   the away time could have passed, and sent once the person is away. A full hold queue hands back the entry it evicts,
   which is sent at once without another presence check. Nothing is dropped there.
3. Admitting an alert and sending it to the relay are two workers. A slow relay does not delay the live connection.
4. Bot replies merge per conversation on the live connection and in sealed pushes. For phones without a key the relay still merges
   them itself. That stays, because no shipped app can receive a push yet.
5. An alert the relay did not take for every device is sent again under the same event id after 5, 15, 45, 120 and 300 s. That covers rate
   limits, a full relay queue, 429, 5xx, no connection and unreadable credentials. Clears are sent again
   on the same schedule. Delivery state is kept per structural key, no longer per thread, and the first send ends its state before
   the wait. A waiting retry is dropped when it was read or answered, or when a newer alert has the same key. A new alert replaces
   only a waiting clear of its own key. One relay worker sends everything, so a clear never overtakes its alert.
6. Every alert carries its log position, and the doorbell keeps the newest one per thread, also without a relay. A read cancels or
   clears only alerts at or below the position it names, and the live clear waits when a newer alert is out.
7. An answered or withdrawn request clears only its own alert. Replies and results are cleared by an attended read alone.
   Phones without a key know only whole threads. They get the thread clear when the last request closes and no reply or result is
   outstanding there, otherwise at the next attended read.
8. `mark_read` and `mark_read_many` take `attended` (absent means true), announced by host status `readAttended` and, between
   machines, by `ui_thread_control.read_attended/1`. `attended: false` moves the read mark and nothing else. The next attended read
   clears the phone even at the same position. The internal function takes the value as a required argument, and a silent routine
   passes false. An unattended read for a machine without the capability is answered as done and not
   forwarded, since that machine would take it as attended.
9. Web: reads made by an effect are unattended. Opening counts as attended while the browser reports a live user gesture. One hook, used by
   threads and bot chats, local or on another machine, sends an attended read on the first trusted input after something
   arrived, or after the conversation opened, in the focused window. It sends at most one every 3 s, with a last one at the end of the window, and sends again
   after a failure. It does not go through the queue for remote read marks, which skips positions it has confirmed.
   Unattended remote reads never share a batch with attended ones.
10. iOS remembers an event only once it is shown, in both places. On both phones an alert is left to the push only when this phone registered
   its own token for that alert's computer.

Content (Slice 2)

11. `push/content.rs` replaces `preview.rs` with the rules of spec 5.3. Redaction runs on the first 8 KiB, before any cut.
12. A request keeps its text, line breaks included. The spec would collapse them. That would join a command and its working
   directory into one line. `bodyCut` is set when the phone's text differs from the request in anything but white space at its
   ends: shortened here or upstream, redacted, or freed of invisible, direction-changing or other control characters.
13. `bodyCut` starts as true for every approval. It becomes false only when the source says its text is the whole action:
   `ApprovalRequest.exact`, a new optional member that only two producers set, or an agent's own `request.ask` that was not
   shortened. Codex sets it for a non-empty command of kind `command` or none, without network context, network amendment, added
   permissions or any member GOAT does not know. Claude sets it for the Bash tool when the prompt is the command, the sandbox
   stays on and no blocked path or unknown input member is there. An agent's ask needs a summary under the limit, no detail and no
   options. A redaction marker in the text also keeps `bodyCut` true. The reason is shown on a line of its own and counts toward the limit. A `context`, a warning on an option, or options
   without a plain Accept keep it true. A table test has one case per producer.
14. The host sends the event type in `detail` and the phone words it. Failure reasons use the existing account classifier plus exit and
   transport patterns. An unknown reason sends its first readable sentence.
15. With previews hidden on the host it sends no title, subtitle or text, only the kind and `detail`.
16. Routines ring on failure, also when the run never started, and on success only under "important updates". A retry of a start failure follows
   within minutes, so it is silent when the firing before it never started either and nothing succeeded since. A run that started and
   was then stopped or cut off by a restart told nobody, so it does not silence the next failure. A stopped or cancelled run does not ring. The doorbell records the runs that rang, so a run rings once however many firings share it and whoever joined it.
   Archived and snoozed threads stay silent. A failure without any thread has nowhere to lead and stays in the routine's history.
   A stall rings once per notice of the watchdog. Results of child threads stay silent and their requests ring, with their id and text.
17. `SealedPushPayload` stays `v: 1` with the two new members. No shipped app can receive a sealed push yet.

Phones (Slices 3 and 4)

18. One table decides title, subtitle, text, level, group and actions on both phones. The host and both phones read it from
   `crates/goat2-contracts/tests/fixtures/phone_alert_content_v1.json`.
19. Approve and Deny need `detail: approval`, visible text and no `bodyCut`. Reply needs a bot reply or a question that is visible in full.
   The host calls a question whole only when it is an agent's own ask with nothing more to read or choose from. An engine looks an answer up by the id of the
   question, which an alert does not carry, so its questions open the app. On Android the kind of the request has to fit too, as the
   inbox lists it or the alert names it (#7369).
   Android's pop-up alert shows the buttons next to one line of text and cuts the rest. So on Android a request has buttons only
   when it has no line break and its measured width fits that line. Otherwise the alert opens the app. Codex adds the
   working directory on a second line, and offers "cancel" (which also stops the turn) in place of "decline". Both buttons have to be
   answers the engine takes, so its approvals open the app on both phones.
   An alert of an older host has no `detail`, so a request from it only opens the app.
20. Both routes use the same notification id, so a late push replaces the live copy. Android also stores the event ids it showed, since
   the tag now names the conversation and a swiped alert leaves no trace.
21. Previews are on by default. iOS keeps a stored choice, because it stores one only when the person chose. Android wrote
   `safe_generic` with every settings change. It moves to previews on once, when the app is opened and shows the notice with
   `내용 숨기기`, never from a background start. The iOS app writes the choice for the extension on every launch, and the extension
   still treats "unset" as hidden.

22. A phone without a key gets the relay's fixed English sentence. The relay marks such an alert `mutable-content`, and the iOS extension
   says it in the phone's language from the kind alone. It has no Reply, since it may name no conversation. It takes effect once the extension is embedded (Slice 0) and the relay is
   deployed. The older Go relay is unchanged.

## Work order and files

1. Contracts: `notifications.rs`, `settings.rs`, `sealed_push.rs`, `read_marks.rs`, `turn_item/body.rs`, the frames, fixtures,
   `scripts/sealed-push-vectors.ts`, generated TypeScript.
2. Host: `goat2-host-kit/src/push/{held_queue,phone_threads}.rs`, `goat2-host-ports/src/push/*` (new `content.rs` and `deliver.rs`),
   `goat2-host-ports/src/bot/attention.rs`, `goat2-host-peer` (capability, allowlist), `goat2-host-scheduler` (`watch.rs`, `dispatch.rs`,
   `quiet.rs`), the Codex and Claude approval producers. `goat2-host-core` only passes values on. `ring_needs_you` moves to
   `goat2-host-ports/src/push/ring.rs` and pays for the added lines.
3. Clients, in parallel: `packages/goat2-client` with `apps/web`, `goat2-client-core` with `apps/mobile-ios`, `apps/mobile-android`.
4. Tests that encode the old rule and change: `presence`, `n1_hold_cancel_lock_override_and_turn_complete`,
   `without_a_relay_the_host_still_keeps_alerts_off_the_phone_while_the_person_is_at_the_desktop`, the `Done` case in `ring_tests.rs`,
   and `resolved_*` cases of the dismiss tests.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/push-content-always` | PUSH-IMPL-RICH-ALWAYS | Slices 1 to 4 | dd8b52ce43 plus docs, in review (2026-12-25) |

## Verification Proofs

Failing first. Six probes were added to an untouched copy of 039284051d and all failed there for the reason they
name: the computer in use, a saved phoneOnlyWhenAway of true, an approval that loses ~ and _, two bots replying
in one window, an unattended read, and the first input at an unchanged position. The same cases pass on the branch in
doorbell_tests.rs, send_tests.rs, content_tests.rs, dismiss.rs and goat2-contracts/src/notifications.rs.

Golden file. phone_alert_content_v1.json is replayed by goat2-host-ports (Rust), PhoneAlertPresentationTests
(Swift) and PhoneAlertPresentationTest (Kotlin). The sealed vectors hold detail and bodyCut and are opened by all three.

Independent review (two reviewers, round 1 on 57f17d78b1, round 2 on 93bf5c7ce2):

| Finding | Fix |
|---|---|
| P1: the card filter could rewrite a command after it was called exact | It now ends exact, and the notice it leaves counts as a mark |
| P1: a routine that never started was taken for read | It has no log position and goes by time |
| P1: without a relay an answered request forgot an unread reply | Only an attended read forgets it |
| P1: Android's pop-up offered Approve beside a cut request | Buttons need a request that fits its one line |
| P1: an Android summary could outlive its last alert | One lock for all changes, which knows what was just posted or cancelled |
| P1 (round 2): marking an external job read failed on older machines | The new member is left out |
| P1 (final review of the fixes): a routine that stops starting could stay silent for good | Only a retry of a failure the phone told is silent |
| P1 (review of the merge with #7369): a reply typed to an engine's question could be lost while the alert closed | Such questions have no Reply on either phone |

The final review also led to three smaller fixes: a team routine that failed after a finished step rings, and on Android neither a
quick reply nor a late clear can remove a newer alert of the same conversation.

Later reviews. A third reviewer read the fixes above: round 1 on 8e5424927f (one P1, in the table), round 2 on 6b57ee187c, no open P0
or P1. A fourth read the hand-made merge with #7369: round 1 on 95c6106ad5 (one P1, in the table), round 2 on 6d04ce59ef, no open P0 or
P1. Its P2s are fixed in 77b6befb62 (Reply only without more to read, no answer under an unknown question id), which nobody
independent has read, nor the later merges.

Checks on one Mac. The suites ran on 77b6befb62. After the last merge of goat2 (1d2d7d3f35) into dd8b52ce43, Clippy, the Android unit tests, the web
typecheck, discipline, ratchets, i18n, parity and the tests of goat2-contracts, goat2-host-ports and goat2-host-scheduler ran again.
The web unit tests and the entry bundle ran again on 145eb81fb2 plus the new listener for attended reads.

| Check | Result |
|---|---|
| cargo fmt, Clippy with -D warnings (whole workspace) | pass, also after the last merge |
| cargo test, ten push-related crates | 1 failure, on goat2 too (below) |
| cargo test, the goat2-host test files this branch changes | 1 failure, passes in 5 more runs (below) |
| Android unit tests (previewDebug) | pass, 1 failure after the last merge (below) |
| iOS swift test, without Build26NewTaskListInboxTests | 7,123 XCTest (95 skipped) and 904 Swift Testing tests, 0 failures |
| Web unit tests | 12,523 pass, 11 fail and one file did not load in time (below) |
| packages/goat2-client | 4,270 pass |
| i18n, parity, ratchets, discipline, wire budget | pass |
| entry bundle | pass, terminal drawer 2,641,212 of 2,960,000 B |

Failures:

- Also on untouched goat2 b4432d48e7: force_stop_answers_when_the_engine_never_stops,
  host_stall_monitor_wakes_idle_member_on_unanswered_instruction_and_caps_at_three and
  remote_launch_with_github_repo_bootstraps_bare_repo_without_project_registration. On the older base e1b432fe3f also
  h28_dynamic_workflow_real_os_sandbox_toctou_and_1mib_cap, workflow_run_asks_a_person_for_each_path_outside_the_workspace and nine
  headless Android render tests.
- Failed once and passed when run again: a_fenced_thread_writes_no_withdrawal, localhost_dual_bind_fails_atomically_when_ipv6_is_busy,
  a_scan_finds_the_launchs_processes_and_nothing_else, and the sign-in and usage probes of goat2-engine-acp that start a fake child.
- theKnownHostFramesAreTheOnesOfTheRustClient (Android) fails since goat2 1d2d7d3f35. Its two lists hold the same 91 names in another
  order, and this branch changes neither file.
- AccountMeshJoinPanel.recovery.test.tsx fails 11 tests here and on untouched goat2 1d2d7d3f35, also alone.
- jobsStore.test.ts did not load in time in the full web run and passes in a smaller one.

The whole goat2-host suite ran once, on 1d06a4a5af, before the later merges.

Wire budget: phoneDelivery adds 25 bytes to each settings message. Three ceilings rose by 16 to 32 bytes with Wire-Budget-Raise lines.

- NOT RUN: the whole goat2-host suite after the later merges.
- NOT RUN: timeout_kills_grandchild_process_group for Grok sign-in. It hangs on this Mac when the machine is busy.
- NOT RUN: Build26NewTaskListInboxTests on iOS. It hangs on this Mac in synthetic clicks.
- NOT RUN: web browser tests (no Chromium here), a paired phone, simulator or emulator, and a real push.

Follow-up after #7382. A completion check against the spec found that decision 22 was missing. A fifth reviewer read it together with the
commits nobody had read (77b6befb62, e1d827cccb and the later merges): no P0, one P1 in decision 22 before it was pushed (its Reply could
lose an answer), and three P2s in landed code. All four are fixed in the same follow-up: a group read now clears the alert of a finished run, the first
input reads only what was there at that moment, and an input after an unattended read counts again at the same position.

## Open Gaps

- Slice 0: no shipped app can receive a real push until the owner supplies the Apple and Firebase credentials.
- No phone was paired for this. The build Mac has neither the Rust iOS targets nor the Android NDK, so the captures are
  headless renders from the head. The real lock screen, pop-up and sound need a look on both phones, on Android 16 too.
- Codex approvals have no Approve and Deny on either phone. Sending "cancel" for Deny would bring them back, and stops the turn.
- A start failure that told nobody (started by hand, or with a snoozed thread) silences the start failures after it until a run
  starts or succeeds. Closing that needs a stored mark for "told".
- An alert without a log position (a routine that never started) stays while its thread is open and already read, until the thread is
  reopened or something new arrives there.
- A run that ends without a message right after a group was shown can have its alert cleared by "mark all read".
- A read and a new reply within the same moment: the reply's live copy can be cleared unread (dismiss.rs, read).
- A push whose answer from the relay timed out may still arrive after its thread was read.
- Retries check who may be alerted again, but not quiet hours.
- A short run that a person joined and a routine shares can use up the routine's "important updates" alert.
- After a host restart an attended read at an unchanged position clears nothing.
- iOS: a hidden choice copied from the old app after the first start reaches the client at the next start. A preference
  document that cannot be read counts as "full".
- Both phones: when a new push token cannot be registered, live copies are still left to the old one.
- Web: a reply that lands within the browser's activation window after a click counts as attended.
