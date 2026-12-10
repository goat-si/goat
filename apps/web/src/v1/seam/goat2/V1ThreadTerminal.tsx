import { useWebT } from "../../../i18n/index.ts";
import { ThreadId, type ResolvedKeybindingsConfig } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { useClient } from "../../../host/HostProvider.tsx";
import { useMainComposer } from "../../../threads/mainComposer.ts";
import { ChatTerminalDrawers } from "../../components/chat/ChatTerminalDrawers";
import { isTerminalToggleShortcut, shortcutLabelForCommand, type ShortcutEventLike } from "../../keybindings";
import { observeResize } from "../../lib/observeResize";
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
    (!event.metaKey && !event.ctrlKey && (event.isComposing || event.keyCode === 229))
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

type TerminalToggleOverride = (event: KeyboardEvent) => boolean;
let toggleOverride: TerminalToggleOverride | null = null;

/** MUX-3: the multiplexer answers terminal.toggle first (its seven cases, New chat included); returning false hands the
 * key back to the drawer toggle (a narrow window, where Spaces are off). Returns the release. */
export function setTerminalToggleOverride(override: TerminalToggleOverride): () => void {
  toggleOverride = override;
  return () => { if (toggleOverride === override) toggleOverride = null; };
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

/** Focus sits in an editable field outside the terminal drawer, so closing the drawer must not take it away. */
function isTypingElsewhere(active: Element | null): boolean {
  if (!(active instanceof HTMLElement) || active.closest('[data-terminal-owner="drawer"]')) return false;
  return active.isContentEditable || active instanceof HTMLTextAreaElement || active instanceof HTMLSelectElement
    || (active instanceof HTMLInputElement && !["button", "checkbox", "radio", "submit", "reset"].includes(active.type));
}

/** The composer's reserved height for the drawer cap (v1 ChatView.tsx:2341-2353 composerReservedHeight, measured with
 * observeResize at :2390-2406): GOAT 2's composer area sits in the column's flow, so a drawer taller than the column
 * minus header and composer would squeeze it out of view. */
function useComposerHeight(composerArea: HTMLElement | null): number {
  const [height, setHeight] = useState(0);
  // ratchet-allow react-effect-hooks -- subscribes to the composer element's size (observeResize), an external DOM source
  useLayoutEffect(() => {
    if (!composerArea) { setHeight(0); return; }
    const update = () => setHeight(Math.ceil(composerArea.getBoundingClientRect().height));
    update();
    return observeResize(composerArea, update);
  }, [composerArea]);
  return height;
}

export function V1ThreadTerminal({ threadId, cwd, composerArea = null }: {
  threadId: string | null;
  cwd: string | null;
  /** The thread's composer area (banners and composer below the timeline); its height caps the drawer. */
  composerArea?: HTMLElement | null;
}) {
  const t = useWebT();
  const client = useClient();
  const threadRef = threadId === null ? null : refOf(threadId);
  const open = useTerminalUiStateStore((state) =>
    selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen);
  const keybindings = useResolvedKeybindings();
  const composerHeight = useComposerHeight(composerArea);
  // The thread's composer handle (ThreadColumn publishes it, mainComposer.ts); v1 focuses composerRef.focusAtEnd().
  const composer = useMainComposer(threadId);
  const focusComposer = useEffectEvent(() => {
    // A drawer that closes by itself (its last terminal exited) leaves alone a person typing in another field (the side
    // chat composer, the Files editor, a panel input); a header button or the page body still hands focus back.
    if (isTypingElsewhere(document.activeElement)) return;
    composer?.focusAtEnd?.();
  });
  // v1 useFocusComposerOnThreadOpen.ts:18-37 reruns restoreFocusOnThreadEnter when terminalOpen flips; with the drawer
  // closed that lands on focusComposer a frame later (terminalFocus.ts restoreFocusOnThreadEnter), whichever control
  // closed it (header button, terminal.toggle, the last terminal exiting). A thread switch is not a close.
  const shown = useRef({ threadId, open });
  // ratchet-allow react-effect-hooks -- moves DOM focus to the composer on the drawer's open-to-closed edge (v1 does the same)
  useEffect(() => {
    const previous = shown.current;
    shown.current = { threadId, open };
    if (previous.threadId !== threadId || !previous.open || open) return;
    const frame = requestAnimationFrame(() => focusComposer());
    return () => cancelAnimationFrame(frame);
  }, [threadId, open]);
  useLayoutEffect(() => installTerminalHost(client), [client]);
  // A thread without a folder opens its terminals in its project's root (v1 gitCwd), script runs included.
  const folder = useThreadTerminalCwd(threadId, cwd);
  // P3-T project scripts: script.<id>.run shortcuts for the thread's project, and a failed run's message.
  useProjectScriptShortcuts(threadId, cwd);
  const runError = useProjectScriptRunError(threadId);
  const handleAddTerminalContext = useTerminalContextInserter(threadId);

  const toggle = useEffectEvent((event: KeyboardEvent) => {
    const override = toggleOverride;
    if (override !== null && shouldToggleThreadTerminalOnKeyDown(event, {
      threadId: threadId ?? "",
      hasWorkspaceFolder: true,
      terminalOpen: open,
      terminalFocus: isTerminalFocused(),
      confirmDialogActive: isConfirmDialogActive(),
    }) && override(event)) {
      event.preventDefault();
      return;
    }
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
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => toggle(event);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  return (
    <div style={{ flexShrink: 0 }}>
      <V1Boundary>
        {runError.error !== null && (
          <div role="alert" data-project-script-error="" className="flex items-center gap-2 px-3 py-1 text-xs text-destructive">
            <span className="min-w-0 flex-1 truncate">{runError.error}</span>
            <button type="button" className="text-muted-foreground hover:text-foreground" onClick={runError.dismiss}>{t("dock.approval.dismiss")}</button>
          </div>
        )}
        <AppAtomRegistryProvider>
          <ChatTerminalDrawers
            activeThreadKey={threadRef ? scopedThreadKey(threadRef) : null}
            activeTerminalOpen={open}
            composerHeight={composerHeight}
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
