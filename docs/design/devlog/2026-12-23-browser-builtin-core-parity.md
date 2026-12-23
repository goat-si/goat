# Built-in Desktop browser and Core CDP browser parity (Fixes 1 to 4)

## Goal

An agent gets the same answers from the Desktop built-in browser and the headless Core CDP browser.

1. A Desktop Browser tab the person opened can be listed, and used after consent.
2. A wait is met only when its condition is really true.
3. An ordinary `target="_blank"` link opens a tab the agent can use.
4. A cell reports which browser served it, and one tab list covers every engine.

Class C4: consent, permissions and a public contract. Out of scope: secret fill on Core CDP and its
fence after a fill.

## Baseline & Audit Evidence

Baseline `3a9bd6149d` (2026-12-23). Everything below was read in code at that commit.

- Desktop `listTabs`, `selectTab` and `claimTab` read only the agent tab registry
  (`apps/desktop/src/preview/automation/AutomationActions.ts`), so a mentioned person tab answers `tab_closed`.
- The host accepts a `mentionId` only when it matches a hint built from the person's typed context record
  (`crates/goat2-host-screen/src/screen/tabs.rs`, `binding_hints.rs`). An agent cannot invent one.
- Dialog, network and permission rules ask `automation.isAgentTab` on every decision
  (`apps/desktop/src/preview/TabLife.ts`, `Manager.ts`), so they follow the registry record.
- A hidden person tab hibernates after 90 seconds and leaves the desktop tab store.
- The host tells only external engines that a turn ended (`engines/port.rs`).
- Core CDP has no `value` condition. Its fallback text check matches the page title and offscreen elements
  (`direct_cdp/ops_wait.rs`).
- Desktop answers `networkIdle` as soon as the page is loaded (`apps/desktop/src/screen/ScreenTabVerify.ts`).
- Core CDP parks a new page without an opener forever (`direct_cdp/events.rs`, `on_attached`).
- `claimTab({ engine: "builtin" })` answers `extension_not_connected`, and a plain `listTabs()` is refused while
  the thread holds an external tab (`engines/port.rs`).

## Decisions

Consent rules (owner, 2026-12-23): an `@mention` is consent to claim that tab. Any other person tab of the thread is
listed as `unclaimed` with its site and title only, until the agent calls `claimTab`.

### Wiring

| Fix | Contract | Host | Desktop or Core CDP | Agent surface |
|---|---|---|---|---|
| 1 list | none | `list_tabs` passes through | `AutomationTabSource.listLiveTabs` in `Manager.ts`, new `AutomationPersonTabs.ts` | `owner: "unclaimed"` |
| 1 mention | `claim_external_tab` with engine `builtin` and the new optional `mentionId` | hint check, also when the agent passes the mentioned `tabId`; `FallbackTabPort` turns the select into a claim | claims, wakes a hibernated tab first | `screen.tab({ mentionId })` |
| 1 claim | `claim_external_tab` with engine `builtin` | router to `FallbackTabPort` | desktop claims, headless selects | `screen.claimTab({ engine: "builtin", tabId })` |
| 1 release | new op `release_claimed_tabs { through }`, a full request id, so it names its attachment | `claim_run.rs` carries the run to the relay, which refuses a finished run and takes the finish mark under one lock | `AutomationPersonTabs.ts` takes the record out of the registry, then clears the page | none |
| 2 waits | `ScreenTabLoadState` values unchanged | any letter case accepted, errors list the values | shared page script, `value`, text, `networkIdle` | `waitFor`, `verify` |
| 3 links | none | none | `events.rs`, `browser.rs` | tab appears in `listTabs` |
| 4 backend | `EngineChoice.backend` (optional) | `FallbackTabPort` reports it, router merges lists | none | `engine` and `backend` on each entry |

### Security invariants

| # | Invariant | Enforced by |
|---|---|---|
| S1 | An unclaimed entry carries tab id, origin, title and owner, nothing else | a separate summary type |
| S2 | A title that repeats the page address is dropped, because Chromium uses the address when a page has no title | list builder |
| S3 | Only the claim op creates a claim, and its `mentionId` is set only by the host after the hint check. `select_tab` never claims, so an older host with a newer desktop behaves as before | desktop claim path |
| S4 | A tab of another thread is refused from its id alone, without saying whether it exists | runtime id check |
| S5 | A tab whose partition is not known to be persistent is neither listed nor claimed | partition check |
| S6 | `claimTab` is refused while the person is using the tab. A mention binds, and every action still waits for the person | controller check, existing live gate |
| S7 | A page the agent browser policy forbids is neither listed nor claimed | `checkAgentUrlSync` |
| S8 | Conditions are checked again after every wait, in the same step that writes the record | claim path |
| S9 | A person tab is never closed by an agent close, run end, policy change, sleep or lost connection | an agent close answers `user_owned_tab`, everything else releases. The person's own close from a live view is marked `byPerson` by the host |
| S10 | Release takes the record out of the registry first, so network, dialog, permission and download rules are the person's at once. Leases and held input end with it. Emulation and routes are cleared after that, and a new claim waits for it. Old references stay stale | release path, generation floor |
| S11 | The fence after a secret fill survives a release | fence state kept |
| S12 | Popups the person opened before the claim stay private | popup ids recorded at claim |
| S14 | Only the person's own message counts as consent. A mention an agent wrote still names an agent tab and never claims one | `turn_prep.rs` `hints_of`, `tabs.rs` |
| S15 | A page call that waited checks that the agent still holds the tab right before it acts | `held` on navigation, `holder` on the page helpers, lease end |
| S13 | A sensitive field never answers a `value` condition | page script and masking checks |

Consent covers the tab, so the person may have moved to another page since the mention. `claimTab` accepts
`expectedOrigin` and `expectedUrl` and answers `stale_tab_mention` when the page differs.

### Plan audit, round 1

Independent review by `anthropic/claude-opus-5-6` (high): no P0, 12 P1. The reply was cut off before its verdict line, so
it counts as go with fixes. What changed:

| Finding | Resolution |
|---|---|
| A claim can land after the run ended | The claim carries its request id and deadline, checked in the step that writes the record. The host marks the thread before it sends |
| A late release can end the next run's claim | Release names the last request sequence issued when the run finished. The desktop ends claims up to it and refuses late ones |
| An older host never releases | `select_tab` never claims (S3). A new host repeats the select when an older desktop answers `unsupported_op` |
| Popups outlive consent | Release ends every popup record under the tab. Hidden popups opened during the claim are the agent's and close. Visible ones stay. The person's own new-tab links open normally |
| An effect in flight acts after release | Release refuses new steps, waits for running ones, and navigation checks the record again right before the page call |
| A pending dialog blocks the page | Open dialogs are shown to the person again on release |
| Localhost pages break on claim | The allowed loopback origin is taken from the live address when the record is written |
| Frozen or throttled tabs | Claim wakes the page. Release restores the hidden state |
| Emulation survives release | A releasing record, unusable by the agent, stays until the clear lands. Then the person's zoom is applied again |
| Generations restart with the desktop | Claimed tabs start at a clock-based generation above any earlier one |
| Earlier and private downloads leak | The download window starts at the claim. Popups from before the claim are left out |
| A timed-out create leaves a ghost tab | A failed create marks the context, and its late blank page is discarded |

Accepted from the P2 list: tab hints only from a person's own message, clashing mention ids refused with the tab id as
the way out, controller checked before address, favicon only for a live claim, private popups keep the person's rules, a
person's remote close marked as such, context disposal counts waiting pages, `text_offscreen` after a short settle, and
`networkIdle` not met on a claimed tab until its next document. Not changed: a usage-limit retry repeats the person's own
message, so its mention still counts.

### Plan audit, round 2

Verdict: go with fixes, no P0. All fixes are accepted.

| Finding | Resolution |
|---|---|
| A claim can be numbered after the run finished | Claims carry the run. The relay refuses a finished run under the lock that numbers requests, and takes the finish mark under the same lock |
| Request numbers restart on every connection | Release names its attachment and the desktop ignores any other. A lost connection ends every claim made over it |
| Release can wait on itself | Order: mark the record releasing, which returns the person's rules at once, then show dialogs, then wait a bounded time for running steps other than the caller's, then clear emulation with retries |
| Page effects after the bounded wait | Every page effect checks the record again right before its page call |
| Popup generations | Popups under a claimed tab use the clock-based generation too |
| Mention of an agent tab | The claim op returns the existing reference unchanged |
| Backend not recorded for a claim | Claims are tracked like opens |
| Retry as `select_tab` | Only on the exact `unsupported_op` answer and within the same deadline |

### Code review, round 1

Independent review of `3051216d30` by `anthropic/claude-opus-5-6` (high): go with fixes, no P0, five P1 and seven P2, most
reproduced against the real modules. All are fixed, each P1 with a test that fails without its fix.

| Finding | Fix |
|---|---|
| P1 A held button or key stayed down on the person's page | The release ends leases as a lost hold, which lets go of them, before it reports the tab closed |
| P1 An upload cut short left the file chooser intercepted | Cleanup calls of a page helper are never refused |
| P1 A call that waited on documents could still run script | The tab is checked right before script, fetch and fills, and a helper that starts without a record is refused |
| P1 Routes and emulation stayed on a popup the person keeps | Visible popups are cleared the same way as the tab |
| P1 The live card was missing after a second claim | The web client drops its closed mark when the host reports the tab in use again |
| P2 An unconfirmed release was forgotten | The thread stays marked, so its next run releases again |
| P2 A late release of an old connection replaced the newer mark | One mark per connection |
| P2 A policy change left a forbidden popup with the agent | It goes back to the person and stays private |
| P2 A title could repeat an address on an international domain | Both spellings of the host are compared |
| P2 A long text partly in view matched words out of view | Such a text is measured word by word |
| P2 A mentioned tab not shown since the window started could not wake | A tab in the panel counts as hosted |
| P2 A fence on a released popup was never dropped | It ends with the popup |

Known difference: an older host with a newer desktop also shows `unclaimed` entries. Its agents cannot claim them.

### Code review, round 2

No P0. One P1 and two P2, all fixed in 467519d5ba.

- P1: a long log scrolled to its end was reported as out of view, and one check could take over a second. The page script
  now finds the text first and measures only its occurrences. For more than 64 occurrences in one text node it halves the
  list, because a text runs down the page.
- P2: a text without spaces was measured as one word. The same change covers it.
- P2: emulation could start on a tab released while the debugger session was looked up. It checks the hold again.
- Found while adding the shared case: verify answered no for the visible end of a very long text, because an observation
  cuts it short. Both browsers now ask the page as well.

### Final code review

A fresh reviewer read the whole diff at 0e6990b338 and ran the Desktop side. Verdict GO, no P0, no P1, four P2. The Rust
side was read, not run. The P2 findings are listed under Open Gaps and are fixed after this change lands.

The same reviewer checked the merge of the base at a6f83724d8 (abc916aec0) and gave GO again. The Rust run on that head
then found what every review had missed: list entries now carry `engine` and `backend`, and `screen.tab(entry)` refused
unknown fields, so listing tabs and binding one failed. Fixed in 2205c27fae with a test over the entries of every engine,
and reviewed: GO, no P0, no P1, one P2.

The shared wait test failed in 3 of 11 runs on `networkIdle` with a request open. Timestamps showed the answer was right.
The test server's sleep held up an async worker, so the tab opened only after the request had ended. 25 of 25 runs pass
since the sleep hands the worker's other tasks on.

### Other choices

- `waitFor` text counts only inside the viewport, as `verify` already does on Desktop. A miss that is only out of view
  reports `text_offscreen`, so the agent knows to scroll.
- `networkIdle` without a network record is refused. It never falls back to `loaded`.
- Core CDP cannot tell its own new page from a link's at attach time, because the attach event arrives before the
  reply to `Target.createTarget`. Pages without an opener wait until no create is in flight for that context, then
  every page GOAT did not create is adopted.
- A merged list keeps the thread's own external tabs only. Other tabs of the person's Chrome still need
  `listTabs({ engine: "chrome" })`.
- An older desktop answers `unsupported_op` to the claim and release ops, and nothing changes there.

- `claimTab` without an engine follows the tab id. Only Chrome's ids are `chrome:...` or a number.
- A cell outside a run (the direct command line) cannot claim a person tab, because no run end would give it back.
- One listing names at most 50 unclaimed tabs.

## Threat model

| Threat | Answer |
|---|---|
| The agent claims a tab by inventing a mention | The host fills `mentionId` from the turn's own hints and drops one the agent passes to `claimTab` |
| Another agent or an MCP client writes a mention into a message | Its hint carries no consent |
| The agent learns about the person's tabs by probing | Unclaimed tabs answer only to their id. The person's hold is checked before the address, and an address never selects one |
| A page title carries the address and its tokens | Titles that repeat the address are dropped, and the rest pass the thread's masking |
| A claim outlives its run | Run and claim are ordered under the relay lock, releases name the attachment, and a lost connection ends every claim made over it |
| The agent acts after the tab went back | The record is gone before anything else happens, and waiting calls check it again |
| A popup the person had open leaks | Recorded at the claim, along with whatever that popup opens later |

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/browser-builtin-core-parity` | this entry | see the pull request |

## Verification Proofs

Baseline `3a9bd6149d`, before any change:

- `cargo test -p goat2-host-screen --lib -- direct_cdp:: screen::engines:: screen::tabs:: screen::headless_browser::` with
  Chrome: 557 passed, 1 failed, 1 ignored. `a_function_wait_is_read_only_bounded_and_masked` also fails alone, three of three.
- `node --test` on the desktop preview, automation and screen tests: 967 passed, 0 failed, 2 cancelled, 1 skipped.

After merging the base at b1ce71ef16:

- Desktop suite: 2,302 tests, 2,281 passed, 8 failed, 4 cancelled. Four failures (three PDF limits, one route release)
  pass when their files run alone. The rest, in BrowserSession, compileCache, stopComputerUse and updaterAsarFs, fail
  the same way on the base.
- Desktop and web typecheck, check:parity, check:frontend, check-layers and check-discipline: no findings.

After merging the base at a6f83724d8, on 2205c27fae:

- `cargo test`: goat2-host-screen 1,032 passed, 1 failed (the baseline failure above), goat2-host-core 713, goat2-screen-cell
  208, goat2-host-skills 102, goat2-host-mcp-catalog 42 and goat2-thread-store 495 passed.
- Desktop preview, automation and screen tests on abc916aec0: 1,009 tests, 1,006 passed, 0 failed, 2 cancelled as on the
  baseline.
- Web typecheck on abc916aec0: one error, in `apps/web/src/bot-home/botCrossThread.test.ts`, which the base has too.
- NOT RUN: a packaged app with a live host.

## Open Gaps

- A hibernated person tab is not in the unclaimed list. A mention or its tab id still reaches it.
- Service workers of a claimed page keep the agent's network rules for their existing linger period after a release.
- The generation floor uses the wall clock. A clock set back between two desktop starts can make a new claim look stale to
  a host that kept running.
- Text in view, when one text node holds more than 64 matches and does not run straight down the page (columns, or one long
  line scrolled sideways): visible text can be reported as out of view.
- Text scrolled out of an inner panel still counts as in view while its position is inside the window. This was so before.
- On a very large Desktop page (about 20,000 elements), verify gives the page script 250 ms. When that runs out, the
  shortened observation decides, and it can answer no for visible text.
- A common word in very many separate elements makes one text check slow (2.3 s for 20,000 matches on a loaded machine).
- A pixel of an old screenshot, checked on Desktop with the state `hidden` or `detached` after the page moved, counts as an
  absent element. Core CDP refuses it. This came with the base.
- An unclaimed Chrome entry passed to `screen.tab` answers `tab_closed`. It should name `claimTab` instead.
- Hosted web can drop a person's close when a complete tab list arrives before it is sent. No host sends that list yet.
