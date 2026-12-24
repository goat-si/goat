// A popout window's right panel host: it has no panel, so a tab opened there is handed to the main window, which shows the
// thread with that tab. Thread links go there too. The popout itself stays open.
import type { ScopedThreadRef } from "@goat2/contracts";
import { threadPopoutRefOfKey, threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router.tsx";
import { installRightPanelHost } from "../rightPanel/panelHost.ts";
import { encodePanelTab } from "../rightPanel/panelHandoff.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { openThreadInNewTab } from "./surfacePopout.ts";

/** Opens a thread by its cards key: its own popout when it has one, else the main window. On the web, a new tab. */
export function openThreadOutsidePopout(key: string): void {
  const bridge = threadPopoutsBridge();
  if (!bridge) {
    openThreadInNewTab(key);
    return;
  }
  const ref = threadPopoutRefOfKey(key);
  const show = async () => {
    const popouts = await bridge.list().catch(() => []);
    if (popouts.some((open) => open.threadId === ref.threadId && open.machineId === ref.machineId)) await bridge.open(ref);
    else await bridge.dock({ ...ref, keepOpen: true });
  };
  void show().catch(() => undefined);
}

function openThreadWithTab(ref: ScopedThreadRef): void {
  const panelTab = encodePanelTab(ref);
  void threadPopoutsBridge()?.dock({ ...threadPopoutRefOfKey(ref.threadId), keepOpen: true, ...(panelTab === null ? {} : { panelTab }) }).catch(() => undefined);
}

/** A desktop popout hands its tabs over, so it never saves its own copy of every thread's panels over the main window's. */
const UNSAVED = { getItem: () => null, setItem: () => undefined, removeItem: () => undefined };

export function installPopoutPanelHost(): () => void {
  if (threadPopoutsBridge() !== null) useRightPanelStore.persist.setOptions({ storage: UNSAVED });
  const uninstall = installRightPanelHost({ panelRef: () => null, reveal: () => undefined, view: () => ({ key: "popout", panel: false }), openThread: openThreadWithTab });
  setGoat2Navigator(({ to }) => {
    const match = /^\/([^/]+)\/([^/]+)$/.exec(to ?? "");
    if (!match?.[1] || !match[2] || match[1] === "settings") return;
    const machine = decodeURIComponent(match[1]);
    const threadId = decodeURIComponent(match[2]);
    openThreadOutsidePopout(machine === GOAT2_ENVIRONMENT_ID ? threadId : threadKey(threadId, { nodeId: machine }));
  });
  return () => {
    uninstall();
    setGoat2Navigator(() => undefined);
  };
}
