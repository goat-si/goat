# Artifacts UX: side panel, timeline chips, steady machine list (lane ART-UX)

## Goal
Owner asks of 2026-12-08 on Nightly 0.1.0-nightly.20261208.1 (relayed by the coordinator):

1. Artifacts open in a right side panel from everywhere they are listed (Artifacts page, sidebar "Artifacts (N)" rows,
   timeline chips).
2. Hosted web viewing and public publishing: a later slice of this lane (see Open Gaps).
3. A turn that created or updated an artifact (artifact.create / update / promote, also "Save as artifact") shows a chip
   under that turn, drawn like the launched-thread card; several writes to one artifact in a turn are one chip with the
   newest version.
4. The chip opens that artifact at that version in the side panel; another machine's artifact opens through the existing
   Pen 2 forwarding; an unreachable machine shows "offline" in the tab, never a blank panel.
5. The Artifacts page's machine list stops flickering: fixed order, no re-render on every answer, a footer count like
   the bot sidebar's Connect Hub.

Also: artifact.create without projectId saved no project even when the calling thread had one.

## Baseline & Audit Evidence
Baseline `6198134b1d` (goat2, 2026-12-08), on top of P1-D (#4452, `f98ed2aaa4`).

- Inferred from code: the tool output stays out of the log (`outputOmitted`), so a chip needs the artifact id on the
  row: `crates/goat2-contracts/src/tool_output.rs` `compact_dynamic_tool_output` kept thread/task ids only.
- Inferred from code: the page listed only machines the fleet showed online (`ArtifactsMode.tsx` at the baseline), and
  `useArtifacts.ts` released and re-held every machine's feed whenever that set changed, so each fleet change reset all
  lists to "loading"; `host/artifacts.ts` `publishScopes` rebuilt every machine's list on every frame.
- Observed by the owner: `art_a0ef9a02...` made by a thread in project goat2 had projectId null
  (`crates/goat2-host-core/src/mcp/artifacts.rs` passed the call's projectId straight through).

## Decisions
- Item 1, owner via coordinator (2026-12-08, option B): the Artifacts page gets its own right side panel (the thread
  panel itself, `V1ThreadRightPanel` under the page key `goat2-artifacts-page`); sidebar rows and chips open in the
  current thread's panel, else the page's panel. Never navigate to the source thread.
- Chips read a new compact `artifact` reference on the tool row (`CompactArtifactRef`: id, version, kind, title; no
  text). Rows logged before it: an update names its artifact by its arguments, a create or promote reads its kept output
  (get_turn_item), as thread cards do.
- "Save as artifact" writes no tool row, so this browser remembers the saved artifact per thread and visual
  (`artifacts/savedArtifacts.ts`, localStorage, 200 entries) and draws the chip under the visual or page.
- The machine list holds every machine the fleet knows (any state) in one order: this machine, then by name. A machine
  with nothing to show stays out of the list; the footer reuses the Connect Hub card (`HubCard`) with answered/total.
- Project default on the host: artifact.create and artifact.promote (MCP and UI commands with a thread) take the calling
  thread's project unless the call names one.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_artifacts_ux_chips | ART-UX | items 1, 3, 4, 5, project default | see PR |

## Verification Proofs
- Red first: `cargo test -p goat2-host --test artifacts_mcp create_and_promote_default` failed on the baseline source
  (projectId null), passes with the fix.
- Red first: `src/host/artifacts.test.ts` "one machine's answer ... publishes a new list for that machine only" failed
  with the baseline `host/artifacts.ts`, passes now.
- Red first: the e2e flicker case failed with the baseline ArtifactsMode / useArtifacts / host feed (machines dropped
  from the list after fleet changes), passes now.
- `apps/web/e2e/artifacts.spec.ts`: 8 cases pass (existing 4 updated for the page panel and the saved-visual chip; new:
  chip -> panel at that version, chip on another machine's thread -> panel through the host -> offline state, page
  panel, steady machine list with the 7/8 footer).
- `src/v1/seam/components/chat/turnArtifactTargets.test.ts` (projection -> rows), `crates/goat2-contracts/tests/tool_output.rs`
  (compact reference), `pnpm --filter ./apps/web typecheck`.

## Open Gaps
1. Item 2a (hosted web artifact frames through the Pen tunnel) and 2b (publishing design doc and seam comments): next
   slice of this lane, separate PR.
2. A turn's chip row appears after its closing answer, as thread cards do; a running turn shows none yet.
3. Chips under a bot chat open the bot thread's panel, which the bot home does not show (it shows the inspector).

## Item 2 (2026-12-08, second slice, branch goat2_artifacts_hosted)

Coordinator relayed the owner's direction: 2a build private viewing on the hosted web; 2b record public publishing
as a design only.

- Observed in code: the hosted web reaches a machine as a same-account verified client on the phone router
  (`crates/goat2-host-ws/src/ws/phone.rs` `client_admitted`), where every artifact frame was local UI only, and an
  iframe cannot load a URL through the JS tunnel (`apps/web/src/hosted/hostedPenTransport.ts`).
- Decision: reads on the connected host (`subscribe_artifacts`, `artifact_list`, `artifact_get`, `artifact_read_text`,
  `artifact_render_open` without `machine`) need `orchestration:read`; with `machine` and every write they stay local UI
  only (1-hop rule). The phone router serves the render and storage routes. The hosted web frames its own
  `/artifact-shell.html` (render route policy, `frame-ancestors 'self'`), reads the render through the Pen session and
  posts it once into that page.
- 2b: `docs/design/artifacts-publish.md` plus seam comments (`ArtifactCapabilities.share`, the viewer's header actions);
  no code path publishes.
- Red first: `cargo test -p goat2-host --lib hosted_web_views_this_hosts_artifacts_through_its_pen_session` fails with
  the reads left local-UI-only; `artifactShell.browser.test.ts` "only from its parent" fails without the page's source
  check.
- NOT RUN: a live hosted-web check against a signed-in real machine (no hosted sign-in from this lane machine);
  `build:hosted` (its header verification runs as a unit test).
