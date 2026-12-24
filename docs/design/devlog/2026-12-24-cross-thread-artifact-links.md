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
3. (lane) MCP `artifact.*` follows the rule `thread.read` uses (`authorize_history_access`): a thread always reaches the
   artifacts it made. Another thread's need `history`. `artifact.list` for a thread without it answers only its own. The
   change lives in `goat2-host-mcp-dispatch`, so `goat2-host-core` does not grow.
4. (lane) `artifact.create`, `artifact.update` and `artifact.promote` answer a ready `link` that names this machine
   when it has a node id, so a mention still opens after it travels to another machine.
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

## Verification Proofs
In progress.

## Open Gaps
In progress.
