# Keyboard isolation for agent-held browser tabs

## Goal
What a person types in the app never lands in a browser tab an agent drives, and never ends the agent's lease by accident.
Only a deliberate act does: Take over, or a click into the page.

## Baseline & Audit Evidence
Baseline `goat2` 9ec4b97e2fc3 (2026-12-26). Observed in Electron 45.7.0 with a scratch host page and a `<webview>`:

- A CDP mouse press on the guest (an agent click) makes the `<webview>` the host document's active element. The next key and
  the next IME text of the window land in the guest's focused field.
- `before-input-event` on the guest fires for OS keys only. CDP keys and `sendInputEvent` with `skipIfUnhandled`, the only
  routes agent keys take (`GuestDirectKeyInput.ts`), never raise it. IME composition does not pass through it either.
- `inert` and `tabindex=-1` on the `<webview>` do not keep the focus from moving.
- The `<webview>` element's own `focus` event is missing after the first round trip; the host's `focusout` and window `blur` are not.
- Focus moved from one `<webview>` straight to another changes the document's active element but not where the keys go. The
  first one has to `blur()` before the second is focused.
- Read from code: `Input.ts` learned of a person's key only from the guest's report, after the page had it, and then marked the
  tab "human" for 3 s. An agent key echo later than its window did the same.

## Decisions
- One rule: the keyboard of the person at this machine reaches an agent-held tab only after they clicked into that page since
  the agent's last step, or took the tab over. `apps/desktop/src/preview/AgentKeyboardShield.ts` holds it.
- Two layers, because neither is enough. Main stops the keys (`before-input-event`), and the web client gives the focus back
  (`apps/web/src/browser/guestFocusShield.ts`), which is the only thing that stops IME text.
- `keyboardShielded` is stamped on each state as it is delivered to the renderer and never stored. A stored flag could reach
  the renderer out of order, because automation listens to the same store first.
- When the agent acts after the person used the page, focus goes to nothing instead of the composer, so text meant for the
  page (a password) does not continue in a chat.
- A press during the agent's own pointer input stays the agent's. Presses inside frames carry frame coordinates, so matching
  them by position would turn agent clicks into a false `user_in_control`.
- Focus goes back to whatever had it, the page of the person's own tab included, and never into another shielded tab.
- Scrolling an agent's page no longer ends its lease: it is neither a click nor text. Before, it paused the agent for 750 ms.
- The 750 ms and 3 s windows of an ordinary click and typing are unchanged, as are sticky Take over, the fresh observe and
  the secret, private and permission checks. Popups are unchanged: an agent's open hidden and unfocusable.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| fix/browser-p0-input-isolation | browser P0 slice 1 | all of the above | see the PR |

## Verification Proofs
See the PR for commands and results. An Electron 45.7.0 probe ran the real preview manager, guest preload and web module
through 15 checks (agent click with typing and IME in the composer, click into the page, Take over and hand-back, nothing
focused, hidden window, repeated clicks, typing in another tab of their own). Person input was sent through the host window's CDP target, not a physical keyboard.

## Open Gaps
- An IME syllable being composed when the agent clicks is committed early in the composer; nothing leaks, the text may split.
- IME text composed in the moment before focus goes back can still reach the page. The agent then gets `user_in_control`.
  Inside an embedded frame such a composition is not reported.
