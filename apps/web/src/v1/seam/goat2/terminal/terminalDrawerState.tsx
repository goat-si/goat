// Lightweight terminal drawer state, toggle helpers, and shortcut controller kept separate from
// V1ThreadTerminal.tsx so @v1/surfaces and cold-path thread views never pull ChatTerminalDrawers or
// GhosttyTerminalSurface into the entry chunk until the user actually opens a terminal drawer.
import { ThreadId, type ResolvedKeybindingsConfig } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { useEffect, useEffectEvent, useLayoutEffect, useRef } from "react";
import { useClient } from "../../../../host/HostProvider.tsx";
import { useMainComposer } from "../../../../threads/mainComposer.ts";
import { isTerminalToggleShortcut, shortcutLabelForCommand, type ShortcutEventLike } from "../../../keybindings";
import { focusActiveDrawerTerminal, isTerminalFocused } from "../../../lib/terminalFocus";
import { isElectron } from "../../../env";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { V1Boundary } from "../../V1Boundary";
import { installTerminalHost } from "../../state/terminal";
import { isConfirmDialogActive } from "../confirmDialog";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { getResolvedKeybindings, hasBlockingShortcutOverlay, useResolvedKeybindings } from "../keybindingsStore";
import { useProjectScriptRunError, useProjectScriptShortcuts, useThreadTerminalCwd } from "./projectScripts";

const refOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** Default v1 terminal.toggle binding label (mod+j); components should prefer useThreadTerminalDrawer().shortcutLabel for live rebinds. */
export const terminalToggleShortcutLabel = shortcutLabelForCommand(
  DEFAULT_RESOLVED_KEYBINDINGS,
  "terminal.toggle",
);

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
    readonly hasWorkspaceFolder?: boolean | undefined;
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
  if (
    options.threadId === null ||
    options.hasWorkspaceFolder === false ||
    event.defaultPrevented ||
    event.repeat ||
    event.isComposing ||
    event.keyCode === 229
  ) {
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
  const open = useTerminalUiStateStore(
    (state) => selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen,
  );
  const keybindings = useResolvedKeybindings();
  const folder = useThreadTerminalCwd(threadId, cwd);
  const available = threadId !== null && folder !== null;
  return {
    open: available && open,
    available,
    shortcutLabel: shortcutLabelForCommand(keybindings, "terminal.toggle"),
    toggle: () => {
      if (available) toggleThreadTerminalDrawer(threadId);
    },
  };
}

/** Focus sits in an editable field outside the terminal drawer, so closing the drawer must not take it away. */
function isTypingElsewhere(active: Element | null): boolean {
  if (!(active instanceof HTMLElement) || active.closest('[data-terminal-owner="drawer"]')) return false;
  return (
    active.isContentEditable ||
    active instanceof HTMLTextAreaElement ||
    active instanceof HTMLSelectElement ||
    (active instanceof HTMLInputElement &&
      !["button", "checkbox", "radio", "submit", "reset"].includes(active.type))
  );
}

/** Lightweight eager controller for thread terminal shortcuts, host wiring, focus restoration, and project-script
 * run errors. Kept outside the lazy Ghostty/ChatTerminalDrawers chunk so mod+j and script shortcuts work before
 * the terminal drawer chunk is ever loaded. */
export function V1ThreadTerminalController({
  threadId,
  cwd,
}: {
  readonly threadId: string | null;
  readonly cwd: string | null;
}) {
  const client = useClient();
  const threadRef = threadId === null ? null : refOf(threadId);
  const open = useTerminalUiStateStore(
    (state) => selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen,
  );
  const composer = useMainComposer(threadId);
  const focusComposer = useEffectEvent(() => {
    if (isTypingElsewhere(document.activeElement)) return;
    composer?.focusAtEnd?.();
  });
  const shown = useRef({ threadId, open });
  // ratchet-allow react-effect-hooks -- moves DOM focus to the composer on the drawer's open-to-closed edge (v1 does the same)
  useEffect(() => {
    const previous = shown.current;
    shown.current = { threadId, open };
    if (previous.threadId !== threadId || !previous.open || open) return;
    const frame = requestAnimationFrame(() => focusComposer());
    return () => cancelAnimationFrame(frame);
  }, [threadId, open]);
  // ratchet-allow react-effect-hooks -- binds the host client to the module-level terminal host registry on mount
  useLayoutEffect(() => installTerminalHost(client), [client]);
  const folder = useThreadTerminalCwd(threadId, cwd);
  useProjectScriptShortcuts(threadId, cwd);
  const runError = useProjectScriptRunError(threadId);

  const toggle = useEffectEvent((event: KeyboardEvent) => {
    if (folder === null || threadId === null) return;
    const terminalFocus = isTerminalFocused();
    if (
      !shouldToggleThreadTerminalOnKeyDown(event, {
        threadId,
        hasWorkspaceFolder: true,
        terminalOpen: open,
        terminalFocus,
        confirmDialogActive: isConfirmDialogActive(),
      })
    ) {
      return;
    }
    event.preventDefault();
    toggleThreadTerminalDrawer(threadId);
  });
  // ratchet-allow react-effect-hooks -- subscribes to global keydown for terminal.toggle (mod+j)
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => toggle(event);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  if (runError.error === null) return null;
  return (
    <div style={{ flexShrink: 0 }}>
      <V1Boundary>
        <div
          role="alert"
          data-project-script-error=""
          className="flex items-center gap-2 px-3 py-1 text-xs text-destructive"
        >
          <span className="min-w-0 flex-1 truncate">{runError.error}</span>
          <button
            type="button"
            className="text-muted-foreground hover:text-foreground"
            onClick={runError.dismiss}
          >
            Dismiss
          </button>
        </div>
      </V1Boundary>
    </div>
  );
}
