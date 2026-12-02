import { ThreadId } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { useLayoutEffect, useState } from "react";
import { ChatTerminalDrawers } from "../../components/chat/ChatTerminalDrawers";
import { shortcutLabelForCommand } from "../../keybindings";
import { observeResize } from "../../lib/observeResize";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../terminalUiStateStore";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { useResolvedKeybindings } from "./keybindingsStore";
import { ThreadProjectScriptsControl, useThreadTerminalCwd } from "./terminal/projectScripts";
import { useTerminalContextInserter } from "./terminal/terminalContextInsert";
import {
  shouldToggleThreadTerminalOnKeyDown,
  terminalToggleShortcutLabel,
  toggleThreadTerminalDrawer,
  useThreadTerminalDrawer,
  V1ThreadTerminalController,
  type TerminalToggleKeyEventLike,
} from "./terminal/terminalDrawerState";

export {
  shouldToggleThreadTerminalOnKeyDown,
  terminalToggleShortcutLabel,
  toggleThreadTerminalDrawer,
  useThreadTerminalDrawer,
  V1ThreadTerminalController,
  type TerminalToggleKeyEventLike,
};

const refOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** The composer's reserved height for the drawer cap (v1 ChatView.tsx:2341-2353 composerReservedHeight, measured with
 * observeResize at :2390-2406): GOAT 2's composer area sits in the column's flow, so a drawer taller than the column
 * minus header and composer would squeeze it out of view. */
function useComposerHeight(composerArea: HTMLElement | null): number {
  const [height, setHeight] = useState(0);
  // ratchet-allow react-effect-hooks -- subscribes to the composer element's size (observeResize), an external DOM source
  useLayoutEffect(() => {
    if (!composerArea) {
      setHeight(0);
      return;
    }
    const update = () => setHeight(Math.ceil(composerArea.getBoundingClientRect().height));
    update();
    return observeResize(composerArea, update);
  }, [composerArea]);
  return height;
}

export function V1ThreadTerminal({
  threadId,
  cwd,
  composerArea = null,
  skipController = false,
}: {
  threadId: string | null;
  cwd: string | null;
  /** The thread's composer area (banners and composer below the timeline); its height caps the drawer. */
  composerArea?: HTMLElement | null;
  /** Set when the caller mounts V1ThreadTerminalController eagerly outside this lazy chunk. */
  skipController?: boolean;
}) {
  const threadRef = threadId === null ? null : refOf(threadId);
  const open = useTerminalUiStateStore(
    (state) => selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef).terminalOpen,
  );
  const keybindings = useResolvedKeybindings();
  const composerHeight = useComposerHeight(composerArea);
  // A thread without a folder opens its terminals in its project's root (v1 gitCwd), script runs included.
  const folder = useThreadTerminalCwd(threadId, cwd);
  const handleAddTerminalContext = useTerminalContextInserter(threadId);

  return (
    <>
      {!skipController ? <V1ThreadTerminalController threadId={threadId} cwd={cwd} /> : null}
      <div style={{ flexShrink: 0 }}>
        <V1Boundary>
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
    </>
  );
}

/** v1's ProjectScriptsControl for the thread's project (P3-T, seam terminal/projectScripts.tsx). */
export function V1ThreadProjectScripts({
  threadId,
  cwd,
  displayMode = "toolbar",
}: {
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
