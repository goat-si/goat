# Mobile: first cards request after the hello, one `/` ranking, project moves and Codex links

## Goal

1. iPhone and Android ask a computer for its threads after its hello, so a large host sends the short first answer of #7365.
2. The `/` menu of both apps has one order, from `goat2-client-core`.
3. Both apps open `codex://threads/<uuid>` links and can move a thread to a project (#7315). Both work before and after #7366 lands.

## Baseline

`goat2` at `1636d966ec`. Read only: #7365 `23e299ecc4`, #7363 `e73bc85675`, #7366 `07e247f5de`, and lane 2A's findings on the phone code (board note 478).

## Audit evidence

- A host sends `phone_hello` before it reads any request (`crates/goat2-host-ws/src/ws/phone.rs`).
- The shared core already picks the first request from the announced capabilities (`domains/thread_groups/wire.rs`). Both apps call it.
- iOS: `emitInitialHostSubscriptions` (`LiveGoatCoreClient+Transport.swift`) forgets the old hello and sends the plain request at once.
  `upgradeFirstCardsRequestIfNeeded` then replaces it, after the host has started on the large answer.
- Android: `onHostConnected` does the same. `LiveCardsFirstRequest.cursor()` returns the saved cursor while the new socket has no hello.
- Android: `handleInboundFrame` takes card frames of a subscription that was replaced. iOS checks this (`checkStaleCardsSubID`).
- iOS scores `/` commands in `ComposerSlashCommandCatalog.swift` with its own numbers. A test pins 0.369 where the shared rule gives 0.1125.
  The new thread screen ranks them in `ComposerTriggerRanking.swift`, Android in `ComposerTriggerMenuLogic.kt`, Rust in `slash_router.rs`.
- #7366 names the peer capability `ui_thread_control.set_project/1`. It does not tell phones. An older host answers an unknown frame with
  `bad_frame` and the request id.
- #7366 lets phones send `set_thread_project`. It keeps `list_codex_threads` and `import_codex_threads` for the desktop (`LocalUiOnly`).

## Design

### 1. First cards request
- Without a hello on this socket, the cards request is held. All other subscriptions go out at once.
- The hello releases it, with the page and cursor that fit the capabilities. Each socket releases once.
- **Android, connection setup:** the hold starts before the new socket can be used and lasts for the whole setup, also when the hello comes
  during it. A held request that goes out and a hub change take turns, so the last request names the current hub. A refresh leaves a held
  request alone.
- After 10 s without a hello the plain request goes out, and a later hello upgrades it with the existing code. The host gives its hello the same
  10 s (`MESH_HELLO_WAIT_SECS`) and closes the connection when it cannot send it. The two clocks do not start together, so a very slow
  connection can still get the large answer first. The saved list stays on screen meanwhile.
- A closed or replaced socket drops its held request. A refresh or a hub handoff on a held socket does not send one either.
  The release works out `includeRemote` at that moment.
- **Android bot roster:** a held request counts as pending, not as failed. Its 45 s limit starts when the request is sent.
- **Android, replaced subscriptions:** the ids of cards subscriptions this socket has ended are remembered. Every frame with such an id is dropped
  before any store reads it: cards, bots, resets, group counts and errors. Pages, lists and sheets have other ids. The memory is cleared with
  the socket, and an id that is used again leaves it.
- **Android cursors:** after an answer with only active threads, the cursor is cleared in the card store, the subscription and the saved copy of the Rust
  library, also when Kotlin held none, because Rust reads the frame first. The main cards request never uses the cursor of a replayed
  subscription, only the one of the card store.

### 2. `/` ranking
- New `rank_slash_menu` in `goat2-client-core`. Input: the query, commands (name, description) and skills (name, display name, aliases, description).
  Output: the places of the commands and of the skills, in order. It is the rule `slash_router.rs` has for threads, moved out of it:
  - Commands: by name, and by description at 0.45 from two characters on. Equal scores keep the order they came in.
  - Skills: by display name, with name, aliases and the name without `goat:` as aliases, and by description at 0.45. Equal scores go by name.
  - `skill` and `skill:` list or search only skills in the skill part. A start of the word "skill" also adds the other skills at the end.
- The bot chat rule in `slash_router.rs` stays as it is, and so do the bot chat menus of the apps.
- What people see change: on iOS a word in a description counts less, and commands follow the shared numbers. On Android skills are found by the same names as on
  iOS, and equal scores go by name.
- Which commands a screen offers stays in the apps. Both iOS screens and all three Android callers use the rule. Builds without the library have a stand-in that
  calls the app's existing field scoring, which #7363 keeps under the same name on iOS. On Android it goes through one small function in `ComposerTriggerMenuLogic.kt`.
- Vectors in `crates/goat2-client-core/tests/fixtures/slash-ranking.json` run in Rust, Swift and Kotlin: ties, aliases, descriptions, one character, `sk`, `skill:`,
  Korean initials and marks on letters. Letters that #7363 folds differently (`ø`, Vietnamese, Japanese marks) are left out on purpose.
- The iOS test that pins 0.369 changes to the shared 0.1125.

### 3. Codex links and project moves
- **Announcement:** `phone_mesh_hello_for_mode` adds `ui_thread_control.set_project/1` when the host's own `MESH_CAPABILITIES` has it. So
  nothing is announced before #7366, and it is announced after it, in either merge order. A temporary web session gets its own empty hello and never sees it.
- **Rust gate:** `classify_client_frame_machine_support` knows `set_thread_project` as a frame with an optional machine even when the tables do not have it. The tables
  must match the contract exactly (`tests_remote_gates.rs`), so #7366 adds the row there. Other unknown frames stay refused. The import frames get no such arm.
- **Fallback tables:** the three frames join `MobileWireRoutingBridge.swift` and `MobileWireFfi.kt`. The two import frames are refused with
  `local_ui_only`, as the host does. There is no import screen on the phone.
- **Action:** "Move to project…" in the thread row menu, next to "Move under thread…". It shows only when the connected host announced the
  capability and this phone may operate there, and not for bots, subagents, side chats and archived threads. The sheet lists "No project" and the live projects of the
  thread's machine, with search. A running thread or one in a worktree gets the reason in place of the list. Running is read from the card itself: an active run, open
  questions, or the status queued, running or needs you. The card does not show subagents that outlive their turn, so there the host refuses. Texts follow #7366 in English and Korean.
- **Refusals:** the host's message is shown and the sheet stays open. `remote_outdated` says that the computer needs a newer GOAT.
- **Link rule:** one function per app takes exactly `codex://threads/<uuid>` and gives `codex-<uuid>` in lower case. Anything else of the scheme stays blocked.
  - Library parser of today: it blocks the scheme. The bridge asks the function before it drops a blocked link.
  - Library parser of #7366: it already gives the thread `codex-<uuid>`, which takes the existing way.
  - Parsers in Swift and Kotlin, for labelled and bare links, and the paste of a link, ask the same function. No other scheme is let through.
- **Finding the thread:** the resolver first looks for the thread `codex-<uuid>` as for any thread link. When no list has it, it takes the one loaded thread whose Codex
  session is that uuid, first on the computer of the message. Two matches open nothing and show the existing message.
  The card parsers of both apps drop `engineRef.id` today. They keep it, only for the driver `codex`, in the thread summary.
- Shared vectors in `tests/fixtures/codex-thread-links.json` run in Swift and Kotlin.

## Tests

- iOS and Android: nothing is asked for cards before the hello, one request after it, a hello at 9 s, the fallback at 10 s, a late hello after the fallback, a socket that
  closes while the request is held, a reconnect to an older host that keeps its cursor, a refresh and a handoff while held.
- Android: the roster is not failed while held and is ready after the answer. Late card, bot and reset frames of a replaced request change nothing, pages and sheets still arrive.
  After an answer with only active threads, a reconnect to an older host sends no cursor.
- Host: the hello has the capability exactly when the host's list has it.
- Rust: `set_thread_project` is routed to a linked machine, an unknown frame and the import frames are not.
- Action: hidden without the capability and for a read-only phone, blocked states, the frame for a thread here and on a linked machine, `null` for no project.
- Links: labelled, bare and pasted, rendered and tapped, for both parser answers, by imported id, by session, with two matches, and other `codex://` addresses.
- Merge check: `git merge-tree` with each of the three PRs, the vectors on a trial merge with #7363, and a moved thread against a host built with #7366.

## Limits kept

No change to `scripts/ratchets.json`. New Swift and Kotlin files stay under 350 lines. No `swift test` for `GoatMobileiOSTests`.

## A-check

**Round 1** (Terra, xhigh, code reading only): FAIL, 0 P0, 5 P1, 4 P2. All were checked in the source and are folded in above, with two changes to the proposed fixes:
- The gate tables cannot take the new frame before #7366, because a test compares them with the contract. The classifier gets one arm instead.
- A temporary web session never gets the capability (`phone.rs` gives it an empty hello), so only the read-only phone needed a change.

**Round 2** (same reviewer, last round): FAIL, 0 P0, 3 P1, 1 P2. Decisions:
- P1, accepted: iOS also asks the frame validator of the library, which does not know the frame before #7366. `set_thread_project` joins the
  thread scoped frames of `MobileWireRoutingBridge.swift`, which are decided before that validator. Android does not ask it for this frame.
- P1, accepted: both link resolvers end with a guess for a thread no list has, so a search after them would never run. The search by Codex session runs
  inside the resolver, before that guess.
- P1, partly accepted: the Rust library reads a frame before Kotlin can drop it. The cursor is cleared after each such answer. Late cards of an ended
  subscription can still reach the saved list of the library. They never reach the screen, and the end of the next complete answer removes them from the saved list
  too (`forgetSaved`). A filter in the library would change the frame path of both apps, so it is left out.
- P2, accepted: the 10 s are described as what they are, a limit that makes the large answer unlikely.

## Code review

Independent, Opus 5.6 at high, code reading only.
- `e62133491a`: PASS, 0 P0, 0 P1, 0 P2, 3 P3. All three fixed.
- `54af42c9b4`: PASS, 0 P0, 0 P1, 1 P2, 3 P3. All four fixed. The P2 was a hub change during the setup of a connection on Android.
- `230a1cca95` (merge of `goat2` at `9232afecb7` and those fixes): PASS, 0 P0, 0 P1, 0 P2, 3 P3. One is fixed in `5f55946775`, which no reviewer has read.

Two P3 stay open. Both are races on Android that `goat2` has too: a hub change in the middle of a pull to refresh, or of the refresh after a late
hello, can leave the older `includeRemote` in place until the next refresh or reconnect. The fix is to work out `includeRemote` inside
`replaceOpenRequest` and to use it for those two refreshes.

## Verification proofs

- Rust, on `230a1cca95`: `cargo test` for `goat2-client-core`, `goat2-client-markdown`, `goat2-client-ffi` and `goat2-host-ws`, 2,452 passed, 0 failed.
- iOS, on `230a1cca95` (no iOS file changed since): the 15 test classes this branch touches, 125 tests, 0 failed.
- iOS, the 26 Build19, Build23Storage and Build28 classes on `54af42c9b4`: 242 tests, 3 fail. The same three fail on the merge base `696a6fb18c` with
  the same number of failed assertions: two in `Build19HapticsOverridesDriversTests`, one in `Build28ChipStripTests`.
- Android: the whole unit test suite on `5f55946775`, 5,728 tests, 1 failed, 25 skipped. `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` also
  fails on the merge base `696a6fb18c`: JDK 21 writes a narrow space before AM.
- Android, new tests of the connection setup: each fails with the old rule put back.
- Android, the app builds against the real library (`assembleDevCutoverDebug`, arm64).
- `check:ratchets` with no ceiling raised, `check:regex-linear`, `check:parity` and `cargo fmt --check` pass.
- Pictures of the move sheet in Light and Dark, English and Korean, rendered headless on both platforms. They showed a check mark outside the
  margin on iOS, which is fixed.

NOT RUN:
- NOT RUN: a phone paired to a live host. The app was installed on the emulator and the scratch host was up, then a person paused the device before
  the pairing was confirmed. So the first request after a real hello, and its size, were not measured.
- NOT RUN: a move against a host built with #7366, and a first answer from a host built with #7365.
- NOT RUN: the whole iOS suite on the final commit.
- NOT RUN: trial merges with #7365 and #7366 after the last merge of `goat2`. Before it, both conflicted with `goat2` itself in generated contract files.
- NOT RUN: hosted CI jobs with a `ci:*` label.
