// P3-T "open this session as TUI" hand-off (PRD part3/lanes.md P3-T row "\"open this session as TUI\" hand-off";
// part3/stack.md row C and roadmap.md "\"이 세션을 TUI로 열기\" 넘겨받기 (`codex resume`, `claude --resume`)";
// goat2 docs/DECISIONS.md "Execution": the terminal is a lens and a hand-off, never a second driver of one session).
// New in GOAT 2: v1 @916b5ccc1b2 has no entry that opens a thread's session in its CLI. The PRD names no placement; its
// ≡ thread menu (part3/sidebar.md) is still a planned P3-W surface, so the entry joins the terminal drawer's own action
// group (beside split / new / close and "Move terminal to right panel", same portal and markup as terminalMove.tsx),
// where the TUI then opens as a new drawer terminal. useThreadTuiHandoff is exported for the ≡ menu when it lands.
// The host decides (crates/goat2-host core/actor.rs open_tui): the entry is disabled with the host's own words for what
// the card already shows (a run, queued work or an open request; no native session; an engine other than Codex or
// Claude), and every other refusal (the session's TUI is already open, the core is offline, the folder is gone) is the
// drawer's error line. While the TUI holds the session the host refuses the thread's sends with its message, which the
// composer shows like any refused send; once the TUI exits the next send runs. Listed in docs/PROVENANCE.md.
import { createPortal } from "react-dom";
import { useState } from "react";
import type { HostClient } from "../../../../host/client.ts";
import { useClient, useHostSelector } from "../../../../host/HostProvider.tsx";
import type { ConnectionState } from "../../../../host/transport.ts";
import type { ThreadCard } from "../../../../host/wire.ts";
import { TerminalIcon } from "../../../components/solar";
import { focusTerminal } from "../../../lib/terminalFocus";
import { useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { threadTerminals, type ThreadTerminals } from "../../state/threadTerminals";
import { threadRefOf } from "./projectScriptRun";
import { drawerActionButton, useDrawerActionGroup } from "./terminalMove";

export const OPEN_TUI_LABEL = "Open session in terminal UI";
/** goat2-host's refusals (core/actor.rs open_tui), shown before asking when the card already tells. */
export const TUI_BUSY = "Wait for the current run and queued or background work to finish before opening the session in the terminal.";
export const TUI_NO_SESSION = "Send a message in this thread to create an engine session first.";
export const TUI_UNSUPPORTED = "This engine has no terminal UI to resume";
export const TUI_OFFLINE = "Not connected to GOAT host";
const TUI_FAILED = "Could not open the session in the terminal.";

type TuiCard = Pick<ThreadCard, "status" | "engineRef">;

/** Why the hand-off cannot start now, in the host's order (busy, then no session, then the engine), or null. */
export function tuiHandoffBlocker(card: TuiCard | null | undefined, connection: ConnectionState): string | null {
  if (connection !== "open") return TUI_OFFLINE;
  if (!card) return TUI_NO_SESSION;
  if (card.status === "running" || card.status === "queued" || card.status === "needs_you") return TUI_BUSY;
  if (!card.engineRef) return TUI_NO_SESSION;
  if (card.engineRef.driver !== "codex" && card.engineRef.driver !== "claudeAgent") return TUI_UNSUPPORTED;
  return null;
}

const opening = new WeakSet<ThreadTerminals>();

/**
 * terminal_open_tui through the thread's terminal registry; the TUI terminal opens as a new active drawer tab, the drawer
 * opens and the terminal takes the focus. One hand-off per thread at a time (a second click while one is pending sends
 * nothing). A click while the drawer lists or opens a terminal waits for it, then sends. Resolves the failure (also the
 * drawer's error line, also when the host never answered: not connected, the list failed), or null once placed.
 */
export async function openThreadTuiInDrawer(client: HostClient, threadId: string): Promise<string | null> {
  const registry = threadTerminals(client, threadId);
  if (opening.has(registry)) return null;
  opening.add(registry);
  // The drawer may be closed (a caller outside it): hold the registry until the drawer has taken the terminal.
  const release = registry.acquire();
  try {
    const threadRef = threadRefOf(threadId);
    const terminal = await registry.launchTui("drawer", ({ terminalId }) => {
      const store = useTerminalUiStateStore.getState();
      store.newTerminal(threadRef, terminalId);
      store.setTerminalOpen(threadRef, true);
      focusTerminal(threadRef, terminalId);
    });
    if (terminal) return null;
    const { errors, listError } = registry.getState();
    if (errors.drawer !== null) return errors.drawer;
    // The drawer already shows a list failure; any other failure without a host refusal goes on its error line here.
    if (client.getSnapshot().connection === "open" && listError !== null) return listError;
    const failure = client.getSnapshot().connection !== "open" ? TUI_OFFLINE : TUI_FAILED;
    registry.reportError("drawer", failure);
    return failure;
  } finally {
    opening.delete(registry);
    queueMicrotask(release);
  }
}

/** The hand-off for a thread: why it is disabled (null: enabled) and the action. */
export function useThreadTuiHandoff(threadId: string) {
  const client = useClient();
  const status = useHostSelector((snapshot) => snapshot.state.cards[threadId]?.status);
  const engineRef = useHostSelector((snapshot) => snapshot.state.cards[threadId]?.engineRef ?? null);
  const connection = useHostSelector((snapshot) => snapshot.connection);
  const [pending, setPending] = useState(false);
  const blocker = tuiHandoffBlocker(status === undefined ? null : { status, engineRef }, connection);
  return {
    blocker,
    pending,
    open: () => {
      if (blocker !== null || pending) return;
      setPending(true);
      void openThreadTuiInDrawer(client, threadId).finally(() => setPending(false));
    },
  };
}

/** The hand-off button in the drawer's action group (see the header). */
export function TuiHandoffAction({ root, sidebar, threadId }: { root: HTMLElement | null; sidebar: boolean; threadId: string }) {
  const group = useDrawerActionGroup(root);
  const handoff = useThreadTuiHandoff(threadId);
  if (!group) return null;
  return createPortal(drawerActionButton(sidebar, {
    label: OPEN_TUI_LABEL, onClick: handoff.open, disabledReason: handoff.blocker, data: { "data-tui-handoff": "" },
    children: <TerminalIcon className="size-3.25" />,
  }), group);
}
