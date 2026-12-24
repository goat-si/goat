# Opening artifacts and documents from a side chat

## Goal
Clicking an artifact card, a document link, media, an attachment or a turn's diff in a side chat opens a tab beside the
side chat in the right panel that is on screen, and selects it. The side chat tab stays open.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `2634dfb3092` (2026-12-24).

- Reported (owner, 2026-12-24): artifact cards and links such as `codex-resume-argv.ts · L20` and
  `native-sessions.md · L97–100` did nothing in a side chat.
- Observed: only the panel's own thread has a mounted right panel. These openers wrote to the side thread's key instead:
  artifact chips, saved-artifact chips, the Save as artifact toast, generated media cards, web links outside message
  text, question text, agent rows and a secret request's site link.
- Observed: a side chat opened as a full thread did the reverse. `V1ThreadTimeline` fell back to `card.sideChatOf`, so
  every document link opened in the main thread's panel, which was not on screen. All 11 link forms tried were silent.
- Observed: a link that names a file loosely waited for the workspace search before anything opened. With no answer from
  the host the click stayed silent. The host's own scan limit is 15 s (`crates/goat2-host-assets/src/files/search.rs`).
- Observed: a turn's diff opened the Changes tab, but looked up the side chat's run in the main thread.
- Observed: no thread passed `onFileOpen` to the timeline, so file attachments could not be opened anywhere.
- Observed: in a side chat tab, absolute and `file://` links with a line or a line range already opened and selected a tab,
  for a local and a remote thread. Which of the silent cases the owner met is not known.

## Decisions
- (lane) `PanelThreadContext` (`apps/web/src/rightPanel/panelThreadContext.ts`) says whose panel is on screen. The panel,
  the thread column and the timeline provide it, and openers read it. What an opener looks up (saved artifacts, the
  artifact's machine, attachments, runs) still uses its own thread.
- (lane) Changes, Agents and attachment tabs keep the thread they came from (`threadId` on the surface), as media tabs did.
  Opening Changes or Agents for the main thread points the tab back.
- (lane) A loosely named link opens on its written path after 400 ms. The search's match then replaces that tab, unless the
  person has moved to another tab.
- (review) A diff's file names open in the panel on screen, as an absolute path when the diff's thread works in another
  folder. The first version opened them under the side thread, the same silent click.
- (review) Changes offers no Restore for a side chat, as its timeline does not. The diff shortcut on a side chat's Changes
  turns to the main thread's first. A tab opened while a search runs is not taken over by its answer.
- (review) Agent rows inside a transcript, and links in a native agent's full view, open in the panel on screen.
- (lane) A media file link in a side chat opens as a tab. In a main thread it still opens the lightbox.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/side-chat-open-artifacts-and-files-in-new-tab` | side chat lane | web | see the pull request |

## Verification Proofs
- `apps/web/e2e/side-chat-opens.spec.ts` (scene `side-chat-opens`): 3 failed on the baseline's production code, 3 passed
  with the change.
- `apps/web/src/changes/V1ChangesSurface.browser.test.tsx`: a file name in a side chat's diff, in the real panel. Fails
  without the `DiffPanel` change.
- `apps/web/src/sideChat/sideChatFileLink.test.tsx`: covers each opener's destination and source thread.

NOT RUN: a packaged desktop app, and a real host reading a file outside the workspace.

## Open Gaps
- A popped-out thread window has no right panel, so links there have nowhere to open. This was so before for every thread.
- Changes and Agents do not say when they show a side chat's work.
- The Download button beside a file attachment has no handler (`onFileDownload`), in any thread.
