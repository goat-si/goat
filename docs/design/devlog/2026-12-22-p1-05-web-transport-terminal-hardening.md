# P1-05: wake probe, control-frame buffer, terminal output fairness and terminal safety (2026-12-22)

Branch `feat/p1-05-web-transport-terminal`, based on `origin/goat2` at `0d6a765007` (#7044). Work class C3.

After a laptop wakes, the web app can sit on a dead socket for 33 s. A busy terminal can delay typing in another one,
a paste can run commands nobody confirmed, and selected text can be unreadable. This change probes the socket
actively (1 to 3 s), shares terminal output fairly between terminals, asks before a hazardous paste, keeps selected
text at WCAG AA contrast, and fixes three faults in the pinned terminal emulator.

## Plan (Phase P)

- Loop: satisfy a written spec. Trigger: Wave 2 lane P1-05. Stop: every acceptance row below has a fresh result or a
  `NOT RUN:` line, and the branch is handed over (no merge authority).
- Non-goals: another emulator, native mobile rendering, buffering keystrokes across a reconnect, raising any ratchet
  cap or wire budget.
- Ask the owner only for a new wire break, a raised cap, or a dependency.

### What the code says, where it differs from the spec

| ID | Spec | Code | Decision |
|---|---|---|---|
| D1 | Buffer `unsubscribe_terminal`, `watch_*`, `unwatch_*` | No such frames. The wire has `unsubscribe {subId}`, `subscribe_terminal`, `subscribe_workspace`, `subscribe_vcs_status`, `subscribe_vcs_branch`, `subscribe_pull_request`, `terminal_resize` | Buffer those. Key subscriptions by `subId`, resizes by machine and terminal |
| D2 | Flush the buffer on open | `HostClient` already resubscribes every live watch on open, with a new `subId` (`hostClient/connection.ts` `resubscribeAfterOpen`). A plain flush would leave a second stream nobody reads, also later when the client defers a remote panel until `host_status` | When a connection closes, buffered subscriptions and resizes for another machine are dropped, because the client sends its own again. Open callbacks run before the flush, and a sent `subscribe_terminal` (it carries the grid) removes a buffered resize of that terminal. A frame sent while connecting is kept and flushed in order |
| D3 | Buffered `unsubscribe` is sent later | Subscriptions end with their connection | It cancels a buffered subscribe and is not kept. `trySend` still answers true |
| D4 | Clear on close and refusal | `setEndpoint` can move the transport to another host | Also clear on an endpoint change |
| D5 | `seq` on terminal frames | `T1` decoders on phones refuse unknown flag bits and wrong lengths (`terminal/ws/binary.rs`) | The phones' JSON batcher also merges output only when every other field is equal (`batcher/coalesce.rs`). `seq` / `finalSeq` go only to a client that offered `terminal_seq/1`, in JSON and in `T1` (flag `0x04`, 8 bytes after the fixed header). Peer panel streams never carry them. The phones' batcher stays as it is: no native client offers the token, and a frame that did carry `seq` would only not be merged |
| D6 | One `seq` per output frame | Output is read from the attach history, so one frame can hold several events or part of one | `seq` is the newest attach event the frame has reached. It never decreases inside an attach, and every output `seq` is below `finalSeq`. The client drops output above `finalSeq` only in the epoch that ended, because a restarted shell continues on the same subscription |
| D7 | On gate overflow send `gap` and `reset` | Each stream is one serial reader of a history cursor, so it can simply wait. A forced reset would drop scrollback | The gate is a per-subscription FIFO with a byte and frame cap. At the cap the stream waits. `gap`/`reset` still come from history when it really dropped bytes |
| D8 | Window bounds 64 KiB to 1 MiB, frame at most half a window | Shipped receivers acknowledge after 4 frames or 128 KiB and refuse frames above 128 KiB. They never learn the current window | Frame limit is `clamp(window / 2, 32 KiB, 128 KiB)`. Over the window the sender may still send until 4 frames or 128 KiB are in flight, which is when a shipped receiver must acknowledge. Streams chunk at `clamp(window / 4, 16 KiB, 64 KiB)`, and a chunk queued before a shrink is split when it is written |
| D9 | Shrink on every acknowledgement | One congestion episode is acknowledged several times per round trip | At most one shrink per round trip |
| D10 | 64 MiB WASM ceiling | All terminals share one WASM instance, so seven full scrollbacks would exhaust it and a trap would end every terminal | One instance per terminal from one compiled module. The ceiling is set in the binary (`exe.max_memory`) |
| D11 | Kitty caps in WASM and a guard in `core.ts` | Kitty graphics is compiled out of the `wasm32-freestanding` build (`build_options.zig`) | The storage patch is for native builds. No shipped native library contains it yet: the Android build script applies the shared patches on its next run, and iOS uses a fork. The web test proves that a flood neither allocates nor traps. No TypeScript guard for code that cannot run |
| D12 | Kitty storage 32 MiB | The library default is already 10 MB | Keep the default and clamp the setter at 32 MiB |
| D13 | Pass resolved foregrounds into `hashRow` / `sameRow` | Selected rows already take the shared Canvas painter in WebGL. The only stale case is a theme foreground change | Compare the theme foreground in the WebGL reset check |
| D14 | `subscribe`-side RTT | The transport RTT ends at the home host. A terminal on another machine has one more leg | The synchronized-output timeout uses the larger of transport RTT and the surface's measured echo RTT |
| D15 | `CREDIT_BATCH` in `attach.rs` | It is the local link to the terminal core, read straight into history | Unchanged |

SchemaBinary (and so the credit window) is off unless `GOAT2_SCHEMA_BINARY=1`. The web client uses `T1`, which has no
acknowledgements: there the socket's own back-pressure and the outbox caps bound the queue.

### Changes, in build order

1. **Contracts** (`crates/goat2-contracts`): `ClientFrame::ClientPing {id, clientTsMs}`, `HostFrame::ClientPong {id,
   clientTsMs, hostTsMs}`, `CLIENT_PING_CAP = "client-ping/1"`, `terminal_output.seq?`, `terminal_exited.finalSeq?`.
   Regenerate `packages/contracts-rs`. The new frames also reach every exhaustive list: `goat2-client-core` (`ingest`,
   `rpc/remote_gates_tables.rs`, `contract_verify`), `goat2-client-ffi`, `goat2-host-ports/src/core`, `phone_policy.rs`,
   `dispatch.rs`, `scripts/surface-parity.json` and the iOS wire bridge.
2. **Host ping** (`goat2-host-ws`): `transport_negotiation.rs` grants the token when offered. `connection.rs` answers a
   ping straight on the socket, ahead of queued frames, before the phone policy and without extending the keep-awake
   lease.
3. **Adaptive window** (`goat2-mobile-transport/src/flow.rs`): `AdaptiveCreditWindow` inside `CreditWindow`, driven by a
   clock passed in. `codec.rs` passes it and uses the current frame limit. `GOAT2_TERMINAL_ADAPTIVE_WINDOW=0` keeps
   256 KiB.
4. **Outbox** (`goat2-host-ports/src/terminal/ws/outbox.rs`, new): one FIFO per subscription. Every queued frame is charged when it is queued, and
   waiting senders are admitted in order. The head frame picks the
   lane: live (at most 8 KiB, 512 KiB / 256 frames) or bulk (2 MiB / 64 frames). Four live turns per bulk turn, round
   robin inside a lane. One subscription holds at most 256 KiB and 64 live frames, so it cannot fill the live lane.
   Replaces the 64-slot channel in `connection.rs` and `peer/panel_stream.rs`. Limit: output of a terminal on another
   machine crosses the home host on the main queue (`remote_panel/stream/panel_stream.rs`), which has no lanes.
5. **Sequence and end of stream** (`goat2-host-terminal` `attach.rs`, `service.rs`, `sessions.rs`, `resize.rs`;
   `terminal/ws/output.rs`): an event number in `AttachedState`, given to each output and to the end under its lock. Grid
   changes keep their own counter, which the resize tests and the stream's newest-grid check rely on.
6. **Client library** (`packages/goat2-client`): `controlFrameBuffer.ts`, `smoothedRtt.ts`, `terminalPasteHazard.ts`,
   `seq` in `terminalBinaryFrame.ts`, and output above `finalSeq` ignored in `hostClient/frames.ts`.
7. **Web transport** (`transport.ts`): ping on grant, on each host `ping` (a sample only), and on wake or a stalled event
   loop (with a deadline that yields once before it closes the socket). Without the grant the 33 s watchdog stays.
   `SwitchableTransport` forwards the smoothed RTT.
8. **Emulator** (`native/libghostty-vt/patches/`, `apps/web/scripts/build-libghostty-wasm.sh`): erase cleaves soft wrap;
   `scrollClear` moves the cursor's style and hyperlink to the new page; Kitty caps; WASM memory maximum.
9. **Surface**: DECSET 2026 timeout, selection contrast, paste classifier in `surfaceInput.ts` and for chat code
   blocks, `TerminalPasteConfirmModal.tsx` in 9 languages, and payload-free diagnostics.

### Acceptance and how each path is triggered

| Row | Trigger | Observable result |
|---|---|---|
| Wake probe | Fake socket stays open and silent after `wake("resume")`, and after a late heartbeat tick | `close(4008)` and a new socket within 1 to 3 s; 33 s without the grant |
| Buffer | Frames sent while closing | Sent once after open; none duplicated through a real `HostClient`; never `terminal_input` |
| DECSET 2026 | RTT null, 50, 150, 400, 5000 | 1000, 1000, 2200, 4200, 20000 ms |
| Window | Simulated 100 Mbit/s with 80 ms, and a congested link, with the shipped `AckTracker` as receiver | Grows to 1 MiB; shrinks to 64 KiB and never stalls |
| Outbox | Bulk flood on A, one echo on B | B is the next frame; order inside a subscription never changes; caps hold |
| End of stream | `echo hi; exit 0` | All output before `terminal_exited`, `seq < finalSeq` |
| Emulator | `EL`/`ED` on wrapped rows; `CSI 22 J` with an open OSC 8 link across a page boundary; Kitty and scrollback floods | Rows split; correct link, also for `CSI 2 J` at a marked prompt; bounded memory, no trap; growth past 64 MiB refused |
| Contrast | 16 ANSI colours and low-contrast pairs, both renderers | At least 4.5:1 |
| Paste | Each of the 5 hazards | Dialog, Cancel focused; clean paste has none |

Verifiers: `cargo test --locked -p goat2-contracts -p goat2-mobile-transport -p goat2-host-terminal -p goat2-host-ports
-p goat2-host-ws -p goat2-client-core -p goat2-client-ffi -j 3`, `pnpm check:parity`, `pnpm --filter @goat2/client test`, `pnpm --filter @goat2/web test` and `test:browser` on the touched
folders, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/check-layers.py --manifests`.

## Audit (Phase A)

Independent read-only audit, one round: GO-WITH-FIXES with 4 blockers and 9 other findings. All four blockers are
folded into the rows above (D2, D5, D6 and the file list of item 1). The other findings are folded too, except that
output of remote terminals keeps the home host's main queue (stated as a limit in item 4).

No separate architect consultation was held: the lane brief asked for the plan audit and the diff review. The workflow's
command-line tool is not installed on this machine, so the phases are recorded here only.

## Build notes (Phase B)

- The paste question belongs to its terminal (`useTerminalPasteConfirm.ts`). A newer paste, a new shell, or closing the
  terminal cancels it. The provider sign-in terminal asks too.
- A chat code block already loses its control characters before it is sent. The dialog therefore asks about the text
  that is really sent, which leaves only the size. A block of several lines for a program without bracketed paste is
  still refused, as before.
- When the paste can be cleaned, the filled button is "Paste without control characters". Cancel has the focus in
  every case.
- Selected text keeps its color only where that reaches 4.5:1, so most of the 16 ANSI colors become the theme's text
  color while they are selected.
- The dialog, its texts and the preview are their own chunk (`TerminalPasteConfirm.tsx`), fetched with the first question.
  With them the first frame with a terminal drawer was 1,316 B over its 2,960,000 B gzip budget. Now it is 755 B under,
  and the budget is unchanged. If the chunk does not load, a toast offers a retry and dismissing it cancels the paste.
- Two React Native parity entries are `na:`. The phone app has its own link watchdog and never offers `client-ping/1`.
- `react-effect-hooks` went one over its ceiling during the work. The effect was removed and the ceiling is unchanged.

## Diff review (Phase C)

Two independent read-only rounds, the most this repository allows. Round 1: GO-WITH-FIXES with 2 blockers. Round 2, on
the fixes: GO-WITH-FIXES with 1 new blocker. That last fix has a regression test and was not reviewed again.

| Finding | Severity | Result |
|---|---|---|
| FFI router test still expected 85 host frames | P1 | Fixed, 86 |
| iOS `mapFfiKind` had no `clientPong` case | P1 | Fixed with its enum case, domain and test counts |
| A paste answer could reach the next shell on the same surface | P2 | Fixed, a new shell cancels the question |
| The provider sign-in terminal never asked | P2 | Fixed |
| The Android library script failed on a patched checkout | P2 | Fixed, touched files go back to the pin first. Applying twice gives the same source |
| JSON longer than an S2 frame left without credit | P2 | Fixed, it is cut until it fits and the rest goes back to the front of the queue |
| Selection contrast reads only hex and `rgb()` | P3 | Open. No current theme path sets another notation |
| iOS `fallbackLocalOnlyMethods` had no `client_ping` | P3 | Fixed |
| Round 2: opening the question rebuilt the sign-in terminal and lost the paste | P1 | Fixed. The new browser test failed before the fix and passes after it |
| Round 2: when output outruns the retained history, the open question is cancelled | P3 | Open. Nothing is sent and the person pastes again |

## Verification (Phase D)

| Check | Result |
|---|---|
| `cargo test` for host-terminal, host-ports, host-ws and mobile-transport, final Rust code | 1,627 passed, 0 failed, 4 ignored |
| `cargo test` for client-core and client-ffi | Passed before the final formatting pass |
| `cargo test -p goat2-contracts` | Passed |
| `cargo check --tests` for host-core and parity | Passed before the review fixes |
| `cargo clippy --all-targets -D warnings` for the six changed crates other than contracts, `cargo fmt --check` | Passed |
| `pnpm -r typecheck`, then the web typecheck on the final code | Passed |
| `@goat2/client` tests | 2,759 passed, then the paste classifier again after its last change |
| Web unit tests in the touched folders | 2,373 passed, 1 failed (below) |
| Browser tests for the paste dialog and the sign-in terminal | 7 passed |
| `check:ratchets`, `check:frontend`, `check:parity`, `check:i18n`, `check:regex-linear`, layers | Passed, no ceiling changed |
| Rebuilt WASM against the vendored file (`build-libghostty-wasm.sh --check`), patched Zig tests | Same bytes, passed |

Failures that are not from this change:

- `ProofTimelineCard.test.tsx` fails the same way at `0d6a765007`.
- `svc_l2cd_go_interop` passes alone. It fails when it is built together with the other crates, because its JSON keys then
  come out in another order with the same content.

NOT RUN: 4 WebGL tests in `engine.browser.test.ts`. The build machine has no WebGL2, so the selection colors in WebGL are
only covered by the shared Canvas painter and by reading.
NOT RUN: iOS build and tests, Android library build, simulator or emulator screenshots (no Mac, NDK or device here).
NOT RUN: a real laptop sleep and wake, and a real distant host. Both are simulated in tests.
NOT RUN: the full web suite and any run on macOS.
