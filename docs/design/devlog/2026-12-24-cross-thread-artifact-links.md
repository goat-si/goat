# Cross-thread artifact links (`goat-artifact://v1/<artifactId>`)

## Goal
An agent or bot that mentions an artifact writes `[title](goat-artifact://v1/<artifactId>)`. The person sees a chip with
the artifact's title and kind, and one click or tap opens it, whichever thread made it: in the right panel of a thread
or a bot chat, in a new tab where no panel is on screen, and in the native artifact viewer on iOS and Android.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `0c1534da02c` (2026-12-24). Everything below is read from code at that commit unless labelled.

- Reported (owner, 2026-12-24): an artifact made in one thread and named in another thread or a bot chat cannot be opened
  from there.
- No client knows an artifact link. The web sanitizer drops the unknown scheme, and the shared mobile classifier
  (`crates/goat2-client-markdown/src/links.rs` `classify_link`) answers `Blocked`.

| Read path | Check today | Tied to the creating thread? |
|---|---|---|
| UI socket `artifact_get`, `artifact_read_text`, `artifact_render_open` | owner socket | no |
| Phone and hosted web, this host (`ws/phone_policy.rs`) | `orchestration:read` | no |
| Phone and hosted web, another machine | owner pairing and `orchestration:read` | no |
| Peer `ui_artifact_read` (`goat2-host-peer/src/access.rs`) | `ControlThreads` | no |
| Render HTTP route | short-lived token bound to one UI connection | no |
| MCP `artifact.*` (`goat2-host-mcp-dispatch/src/mcp/artifacts.rs`) | a GOAT thread credential, nothing else | no |

- So the host already lets the owner read across threads. What was missing is the link and the click.
- Found by the audit: MCP `artifact.*` has no capability check. A thread whose `history` capability is off (an outside
  channel conversation, a restricted bot, a remote task) is refused by `thread.read`, yet can list, read, change and
  delete every artifact on the host. Published links would hand such a thread the ids as well.

## Decisions
1. (lane) Grammar: `goat-artifact://v1/art_<32 lowercase hex>` with optional `version=<positive integer>` and
   `host=<machine node id>`, each at most once. A fragment, another parameter or a malformed id is not a link. The link
   grants nothing: every open goes through the read paths above.
2. (lane) No new host read path. Tests pin the owner's cross-thread read and the refusals.
3. (lane, after the audit) MCP `artifact.*` follows the rule `thread.read` uses. A thread always reaches the artifacts it
   made and those made by a worker or launch it owns. Any other artifact needs `history`. The one
   right a run can lose, a person driving a remote launch, is held through the commit of a write that rests on it. This is
   wider than `thread.read`, which refuses such a thread its own worker, and equal to what it may steer or cancel. A
   thread without `history` gets the same refusal for an artifact it may not reach
   and for an id that does not exist, and its `artifact.list` answers only its own, or on request those of a thread it owns. The change lives in
   `goat2-host-mcp-dispatch`, so `goat2-host-core` does not grow.
4. (lane, after both reviews) Every artifact call but `artifact.delete` answers a ready `link`. It names this machine for the
   owner's threads and for work another machine of the owner started here, its workers included, whose report is read there. A
   channel or restricted bot thread, and a launch nobody vouched for, get the link without the machine's id.
5. (lane) Mobile keeps the FFI types: the classifier answers `Context { href }` for a valid artifact link, the target the
   apps already use for places in the app.
6. (lane) Web and desktop: a chip draws the live record's title and kind, else the link's label with no kind. A
   click uses the opener #7272 landed (`rightPanel/openPanelTab.ts`): the panel this window shows, else the thread with the
   artifact open, in a new browser tab on the web and in the main window on desktop. An earlier version of this lane had
   its own panel registry and artifact window. Both were removed when #7272 landed. `botPanelFileOpens.ts` is not edited.
7. (lane) A link that names a machine opens there only. A link without one tries the message's machine, then this one.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/d54838c1` | Irene lane 4 | host, web, desktop, iOS, Android | see the pull request |

8. (lane, after the audit) Drawing a chip never contacts another machine. A link that names one shows what the app already
   holds, and only a click reads from it.
9. (lane, after the audit) A title is reduced to plain words before it goes into a link, by the same vectors in Rust and
   TypeScript (`packages/shared/src/artifactLinks.vectors.json`). The parity checker covers only `packages/goat2-client`
   and the bot face, so each side's own tests read the vectors and no pair is registered.
10. (lane) Each phone app parses the link itself and opens its own artifact viewer. A malformed one opens nothing and is
    never handed to the system.

## Independent plan and security audit
Opus 5.6 high, 2026-12-24, on `0c1534da02c`: FAIL, 0 P0, 2 P1 (a remote task's link lost its machine, `Context` alone was
a dead or system-routed link on iOS), 7 P2, 5 P3. Both P1 are fixed and tested. The P2 are covered by decisions 3, 4, 6, 8
and 9 and the opener of #7272. Accepted limits: a restricted bot with a fresh thread per scheduled run cannot reach the
artifact of its earlier run, and a fork or worker without `history` cannot reach its parent's.

## Independent final review
Opus 5.6 high, 2026-12-24, on `f7a49ab53e8`: PASS, 0 P0, 0 P1, 4 P2, 7 P3. All P2 are fixed with tests: one refusal for a
missing and an unreachable id whatever the store says, a thread label holding the Android chip mark, the machine in a
nested worker's link. The fourth (dead menu actions on an artifact's own page) went away with that page. Accepted P3 limits: an iPhone opens an artifact only
from a computer it is paired with directly, and a phone chip can show an artifact's earlier title until it lists it again.

A follow-up by the same reviewer on `89eec88ff2` (the fixes above and the merge of #7272): PASS, 0 P0, 0 P1, 1 P2, 3 P3. All
four are fixed. The P2: on hosted web a click outside the panel opened a tab without a sign-in. It opens the Artifacts page.

## Verification Proofs
See the pull request for the commands and results on its head.

## Follow-up: two integration tests that acted as unknown threads (2026-12-25)
On `c97eca55b22`, `ui_artifact_version_pins_publish_and_enforce_cap` and `remote_artifact_commands_and_feed_run_on_owner`
failed with `capability_denied` from MCP `artifact.update`. Both called it as a thread id that the host had never created.
Such a caller has no `history` (`walk_capabilities` answers no capabilities for a missing card), so decision 3 refuses it.
The refusal is right: a real agent call always comes from a live thread, and the UI's `artifact_update`, local or from
another machine, does not use this check. Both tests now act as a thread the owner started, and
`a_caller_whose_thread_this_host_does_not_know_reaches_no_other_artifact` pins the refusal. No production code changed.

## Open Gaps
- The phone screenshots are headless renders of the feed's Markdown, labelled so. `NOT RUN:` a paired Simulator or emulator.
