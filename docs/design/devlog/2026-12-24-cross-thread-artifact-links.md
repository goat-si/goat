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
   made and those made by a worker or launch it owns. Any other artifact needs `history`, and a write to one holds the
   capability fence until it commits. A thread without `history` gets the same refusal for an artifact it may not reach
   and for an id that does not exist, and its `artifact.list` answers only its own. The change lives in
   `goat2-host-mcp-dispatch`, so `goat2-host-core` does not grow.
4. (lane, after the audit) `artifact.create`, `artifact.update` and `artifact.promote` answer a ready `link`. It names this
   machine for the owner's threads and for work another machine of the owner started here, whose report is read there. A
   channel or restricted bot thread, and a launch nobody vouched for, get the link without the machine's id.
5. (lane) Mobile keeps the FFI types: the classifier answers `Context { href }` for a valid artifact link, the target the
   apps already use for places in the app.
6. (lane) Web and desktop: a chip draws the live record's title and kind, else the link's label with no kind. The panel is
   used only when a layout that draws it says it is mounted. Otherwise a new tab opens, a window of its own in the
   desktop app. `botPanelFileOpens.ts` is not edited: it already swaps the panel in for an artifact tab.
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
and 9 and the artifact popout. Accepted limits: a restricted bot with a fresh thread per scheduled run cannot reach the
artifact of its earlier run, and a fork or worker without `history` cannot reach its parent's.

## Verification Proofs
See the pull request for the commands and results on its head.

## Open Gaps
- The phone screenshots are headless renders of the feed's Markdown, labelled so. `NOT RUN:` a paired Simulator or emulator.
