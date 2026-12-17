# Hub chat tabs on a secondary desktop

## Baseline and scope

At `a0d476596ef`, `apps/web/src/app/Workspace.tsx:196-208` excluded every remote
profile and looked up the remembered thread in local cards. The closed frame in
`crates/goat2-contracts/src/subscribe/closed_projects_threads.rs:205` rejected a
machine. Both new `fleet_auto_hub` tests failed decoding the frame, and the browser
could not find New chat. The model relay from `55c92e11e5` established the peer
settings and grant checks for the same route.

## Decisions

- Keep selection in the window and key it by machine and bot. Resolve only cards
  matching the selected profile and machine. A title change uses the existing
  remote thread command. Chat edits use the dedicated peer capability and the
  expected Pool generation, roster revision, cluster and owner.
- Require a live device binding, settings and thread control on the peer, and
  membership in the applied ready roster. Keep local requests compatible and
  reject phone access to the desktop relay.
- The second-window test initially timed out waiting for the remote cards.
  Request visible interest when the roster arrives so the session card can
  arrive before the thread view mounts. Forward only a change hint from the
  peer card stream. Each window refreshes its authorized roster on that hint.
- The tab strip has no archive count. Its Korean strings in
  `apps/web/src/i18n/translations/ko/app.json:7-11` include a reopen action.
  The shared archive translation is unrelated and remains intact.

## Verification

- `cargo test -p goat2-contracts --all-targets` passed 897 tests, including the
  round trip and invalid-target checks. Regeneration used
  `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`.
- `cargo test -p goat2-host --test fleet_auto_hub chat_tabs` passed both the
  older-Hub and two-desktop cases after adding visible interest. The latter
  checked a separate observer, subscription switching, rename, close, reopen,
  idempotent open, stale and missing owners, an unmapped bot and lost trust.
- The four focused Web unit files passed 49 tests. The chat scroll browser
  file passed four. The remote tab and model browser scenarios passed three,
  including assertions on the outgoing machine and owner.
- Web and generated-binding typechecks, lint, entry bundle, parity, formatting,
  layer checks and ratchets passed. The host facade measured 14,317 lines and
  host core 91,474. No ceiling changed.
- NOT RUN: packaged desktop across operating systems. The desktop shell shares
  this Web workspace. The two-host test uses isolated hosts on one system.
- Repeated the two-host test after requiring independent revision notifications
  on close and reopen. Both tests passed again. The paired model test and all
  15 WebSocket integration tests passed. All-target Clippy passed with warnings
  denied for the affected contract, bot, socket, peer, mesh, core and dispatch
  libraries.

## Review corrections

The first review at `aaa3486c6b` found two gaps.

- A Hub accepted a queued write after the sender became a worker. A two-host
  regression holds the member bot's lifecycle lock, waits for the command to
  acquire a reference to it, then changes the sender's role. The original
  command succeeded. Checking only at reply time hid the answer but still
  changed the saved profile. The detached command must retain the caller's
  authority through admission and check it immediately before mutation.
  The Hub verifies the grant and owner again before releasing a reply.
- An open tab outside the card cache selected the session instead. The new
  regression failed on the missing subscription. The pending chat now pins
  the thread through a scoped subscription. The client accepts the verified
  owner only for a matching machine key. The composer stays hidden until the
  correct card arrives. All 2,540 shared client tests, 50 focused Web units
  and four browser tests passed. The three browser scenarios passed serially
  after a parallel model-picker test exceeded its startup timeout.
- After propagating authority through the detached task, both cases in
  `cargo test -p goat2-host --test fleet_auto_hub chat_tabs` passed. The
  downgraded sender received no profile and the Hub member had no new tab.
  Web and shared client typechecks, lint, bundle and layer checks passed.
  The rerun measured 91,478 host core lines against the unchanged 91,495 limit.
