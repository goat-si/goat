import { ThreadId } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { useEffect, useEffectEvent, useLayoutEffect, useRef } from "react";
import { useClient } from "../../../host/HostProvider.tsx";
import { ChatTerminalDrawers } from "../../components/chat/ChatTerminalDrawers";
import { isTerminalToggleShortcut, shortcutLabelForCommand } from "../../keybindings";
import { focusActiveDrawerTerminal, isTerminalFocused } from "../../lib/terminalFocus";
import { isElectron } from "../../env";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../terminalUiStateStore";
import { V1Boundary } from "../V1Boundary";
import { installTerminalHost } from "../state/terminal";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { ThreadProjectScriptsControl, useProjectScriptRunError, useProjectScriptShortcuts, useThreadTerminalCwd } from "./terminal/projectScripts";
import { useTerminalContextInserter } from "./terminal/terminalContextInsert";

const refOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** v1's terminal.toggle binding label (mod+j), shown by the header's "Toggle terminal drawer" button. */
export const terminalToggleShortcutLabel = shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "terminal.toggle");

/** Opens or closes the thread's drawer in v1's terminalUiStateStore (v1 useChatTerminalActions.ts setTerminalOpen):
 * one path for the header button and the mod+j binding. Returns whether the drawer is now open. */
export function toggleThreadTerminalDrawer(threadId: string): boolean {
  const threadRef = refOf(threadId);
  const store = useTerminalUiStateStore.getState();
  const open = !selectThreadTerminalUiState(store.terminalUiStateByThreadKey, threadRef).terminalOpen;
  store.setTerminalOpen(threadRef, open);
  if (open) focusActiveDrawerTerminal(threadRef);
  return open;
}

/** The header's terminal drawer toggle (v1 PanelLayoutControls "Toggle terminal drawer", ChatView terminalAvailable:
 * a thread with a workspace folder, its own or its project's root). */
export function useThreadTerminalDrawer(threadId: string | null, cwd: string | null) {
  const threadRef = threadId === null ? null : refOf(threadId);
  const open = useTerminalUiStateStore((state) =>
    selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen);
  const folder = useThreadTerminalCwd(threadId, cwd);
  const available = threadId !== null && folder !== null;
  return {
    open: available && open,
    available,
    shortcutLabel: terminalToggleShortcutLabel,
    toggle: () => { if (available) toggleThreadTerminalDrawer(threadId); },
  };
}

export function V1ThreadTerminal({ threadId, cwd }: { threadId: string | null; cwd: string | null }) {
  const client = useClient();
  const root = useRef<HTMLDivElement>(null);
  const threadRef = threadId === null ? null : refOf(threadId);
  const open = useTerminalUiStateStore((state) =>
    selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen);
  useLayoutEffect(() => installTerminalHost(client), [client]);
  // A thread without a folder opens its terminals in its project's root (v1 gitCwd), script runs included.
  const folder = useThreadTerminalCwd(threadId, cwd);
  // P3-T project scripts: script.<id>.run shortcuts for the thread's project, and a failed run's message.
  useProjectScriptShortcuts(threadId, cwd);
  const runError = useProjectScriptRunError(threadId);
  const handleAddTerminalContext = useTerminalContextInserter(threadId);

  const toggle = useEffectEvent((event: KeyboardEvent) => {
    if (threadId === null || event.defaultPrevented || event.repeat || event.isComposing) return;
    const terminalFocus = isTerminalFocused();
    const context = { terminalOpen: open, terminalFocus, isDesktop: isElectron, isWeb: !isElectron };
    if (!isTerminalToggleShortcut(event, DEFAULT_RESOLVED_KEYBINDINGS, { context })) return;
    event.preventDefault();
    if (!toggleThreadTerminalDrawer(threadId) && terminalFocus) root.current?.parentElement?.querySelector("textarea")?.focus();
  });
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => toggle(event);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  return (
    <div ref={root} style={{ flexShrink: 0 }}>
      <V1Boundary>
        {runError.error !== null && (
          <div role="alert" data-project-script-error="" className="flex items-center gap-2 px-3 py-1 text-xs text-destructive">
            <span className="min-w-0 flex-1 truncate">{runError.error}</span>
            <button type="button" className="text-muted-foreground hover:text-foreground" onClick={runError.dismiss}>Dismiss</button>
          </div>
        )}
        <AppAtomRegistryProvider>
          <ChatTerminalDrawers
            activeThreadKey={threadRef ? scopedThreadKey(threadRef) : null}
            activeTerminalOpen={open}
            composerHeight={0}
            launchContext={folder ? { cwd: folder } : null}
            splitShortcutLabel={shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "terminal.split") ?? undefined}
            splitVerticalShortcutLabel={shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "terminal.splitVertical") ?? undefined}
            newShortcutLabel={shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "terminal.new") ?? undefined}
            closeShortcutLabel={shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "terminal.close") ?? undefined}
            keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
            onAddTerminalContext={handleAddTerminalContext}
          />
        </AppAtomRegistryProvider>
      </V1Boundary>
    </div>
  );
}

/** v1's ProjectScriptsControl for the thread's project (P3-T, seam terminal/projectScripts.tsx). */
export function V1ThreadProjectScripts({ threadId, cwd, displayMode = "toolbar" }: {
  threadId: string | null;
  cwd: string | null;
  displayMode?: "toolbar" | "panel";
}) {
  return (
    <V1Boundary data-project-scripts="" style={{ display: "contents" }}>
      <AppAtomRegistryProvider>
        <ThreadProjectScriptsControl threadId={threadId} cwd={cwd} displayMode={displayMode} />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}
