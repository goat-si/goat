import { ThreadId, type ResolvedKeybindingsConfig } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { useEffect, useEffectEvent, useLayoutEffect, useRef } from "react";
import { useClient } from "../../../host/HostProvider.tsx";
import { ChatTerminalDrawers } from "../../components/chat/ChatTerminalDrawers";
import { isTerminalToggleShortcut, shortcutLabelForCommand, type ShortcutEventLike } from "../../keybindings";
import { focusActiveDrawerTerminal, isTerminalFocused } from "../../lib/terminalFocus";
import { isElectron } from "../../env";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../terminalUiStateStore";
import { V1Boundary } from "../V1Boundary";
import { installTerminalHost } from "../state/terminal";
import { isConfirmDialogActive } from "./confirmDialog";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { getResolvedKeybindings, hasBlockingShortcutOverlay, useResolvedKeybindings } from "./keybindingsStore";
import { ThreadProjectScriptsControl, useProjectScriptRunError, useProjectScriptShortcuts, useThreadTerminalCwd } from "./terminal/projectScripts";
import { useTerminalContextInserter } from "./terminal/terminalContextInsert";

const refOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** Default v1 terminal.toggle binding label (mod+j); components should prefer useThreadTerminalDrawer().shortcutLabel for live rebinds. */
export const terminalToggleShortcutLabel = shortcutLabelForCommand(DEFAULT_RESOLVED_KEYBINDINGS, "terminal.toggle");

export interface TerminalToggleKeyEventLike extends ShortcutEventLike {
  readonly defaultPrevented?: boolean | undefined;
  readonly isComposing?: boolean | undefined;
  readonly keyCode?: number | undefined;
}

/** Pure matcher for terminal.toggle honoring live custom keybindings, IME composition, keybinding capture, and confirm dialogs. */
export function shouldToggleThreadTerminalOnKeyDown(
  event: TerminalToggleKeyEventLike,
  options: {
    readonly threadId: string | null;
    readonly terminalOpen: boolean;
    readonly terminalFocus: boolean;
    readonly confirmDialogActive?: boolean | undefined;
    readonly hasBlockingOverlay?: boolean | undefined;
    readonly doc?: Pick<Document, "querySelector"> | null | undefined;
    readonly keybindings?: ResolvedKeybindingsConfig | undefined;
    readonly platform?: string | undefined;
    readonly isDesktop?: boolean | undefined;
  },
): boolean {
  if (options.threadId === null || event.defaultPrevented || event.repeat || event.isComposing || event.keyCode === 229) {
    return false;
  }
  if (options.confirmDialogActive) return false;
  if (options.hasBlockingOverlay ?? hasBlockingShortcutOverlay(options.doc)) return false;
  const target = event.target;
  if (
    target !== null &&
    target !== undefined &&
    typeof (target as Element).closest === "function" &&
    (target as Element).closest("[data-keybinding-capture]") !== null
  ) {
    return false;
  }
  const desktop = options.isDesktop ?? isElectron;
  const keybindings = options.keybindings ?? getResolvedKeybindings();
  const context = {
    terminalOpen: options.terminalOpen,
    terminalFocus: options.terminalFocus,
    isDesktop: desktop,
    isWeb: !desktop,
  };
  return isTerminalToggleShortcut(event, keybindings, {
    ...(options.platform !== undefined ? { platform: options.platform } : {}),
    context,
  });
}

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
  const keybindings = useResolvedKeybindings();
  const folder = useThreadTerminalCwd(threadId, cwd);
  const available = threadId !== null && folder !== null;
  return {
    open: available && open,
    available,
    shortcutLabel: shortcutLabelForCommand(keybindings, "terminal.toggle"),
    toggle: () => { if (available) toggleThreadTerminalDrawer(threadId); },
  };
}

export function V1ThreadTerminal({ threadId, cwd }: { threadId: string | null; cwd: string | null }) {
  const client = useClient();
  const root = useRef<HTMLDivElement>(null);
  const threadRef = threadId === null ? null : refOf(threadId);
  const open = useTerminalUiStateStore((state) =>
    selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen);
  const keybindings = useResolvedKeybindings();
  useLayoutEffect(() => installTerminalHost(client), [client]);
  // A thread without a folder opens its terminals in its project's root (v1 gitCwd), script runs included.
  const folder = useThreadTerminalCwd(threadId, cwd);
  // P3-T project scripts: script.<id>.run shortcuts for the thread's project, and a failed run's message.
  useProjectScriptShortcuts(threadId, cwd);
  const runError = useProjectScriptRunError(threadId);
  const handleAddTerminalContext = useTerminalContextInserter(threadId);

  const toggle = useEffectEvent((event: KeyboardEvent) => {
    const terminalFocus = isTerminalFocused();
    if (
      !shouldToggleThreadTerminalOnKeyDown(event, {
        threadId,
        terminalOpen: open,
        terminalFocus,
        confirmDialogActive: isConfirmDialogActive(),
      })
    ) {
      return;
    }
    event.preventDefault();
    if (!toggleThreadTerminalDrawer(threadId!) && terminalFocus) root.current?.parentElement?.querySelector("textarea")?.focus();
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
            splitShortcutLabel={shortcutLabelForCommand(keybindings, "terminal.split") ?? undefined}
            splitVerticalShortcutLabel={shortcutLabelForCommand(keybindings, "terminal.splitVertical") ?? undefined}
            newShortcutLabel={shortcutLabelForCommand(keybindings, "terminal.new") ?? undefined}
            closeShortcutLabel={shortcutLabelForCommand(keybindings, "terminal.close") ?? undefined}
            keybindings={keybindings}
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
