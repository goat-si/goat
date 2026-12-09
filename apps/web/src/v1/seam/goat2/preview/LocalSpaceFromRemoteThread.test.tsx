// @vitest-environment jsdom
// P2 "a local space clicked from a remote thread": the Spaces chip names a space's thread by its store key
// (spaceThreadKey: the raw id for this machine's thread), and ThreadMode opens that key as it is (openThreadKey). Its
// openFromThread would place the raw id on the open remote thread's machine, opening the remote thread instead.
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client";
import { demoWorld } from "../../../../host/demoWorld";
import { FakeHost } from "../../../../host/fakeHost";
import { HostProvider } from "../../../../host/HostProvider";
import { memoryStorage } from "../../../../host/outbox";
import { resolveThreadOpenKey, threadKey, threadKeyNodeId } from "../../../../host/threadIdentity";
import { useRightPanelStore } from "../../../rightPanelStore";
import { V1Boundary } from "../../V1Boundary";
import { openGoat2BrowserTab, readGoat2ThreadBrowser, removeGoat2BrowserTabs } from "../../previewStateStore";
import { applyAgentCursorFrame, resetAgentCursorStoreForTests } from "../browser/agentCursorStore";
import { rightPanelThreadRef, V1ThreadRightPanel } from "../rightPanel/V1ThreadRightPanel";
import { resetSpaceThumbnailsForTests } from "./spacePreviewModel";
import { DEFAULT_HOVER_OPEN_DELAY_MS } from "./useHoverPreviewIntent";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element.prototype.getAnimations !== "function") Element.prototype.getAnimations = () => [];
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({ matches: false, media: "", onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined,
      addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false }) as MediaQueryList;
}

const THREAD_B = "local-space-b";
const refB = rightPanelThreadRef(THREAD_B);
const cleanups: Array<() => void> = [];
const makeCursor = (targetId: string, extra: Partial<AgentCursorSnapshot>): AgentCursorSnapshot => ({
  identity: { environmentId: "goat2-local", runId: "run-1", turnId: "turn-1", targetId, generation: 1, sequence: 1 },
  phase: "resting",
  point: { fx: 0.5, fy: 0.5 },
  label: "Browser Agent",
  ...extra,
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(refB);
  removeGoat2BrowserTabs(`${refB.environmentId}:${refB.threadId}`, Object.keys(readGoat2ThreadBrowser(refB).tabs));
  resetAgentCursorStoreForTests();
  resetSpaceThumbnailsForTests();
  vi.useRealTimers();
});
describe("a local space opened from a remote thread with the same raw id", () => {
  it("opens the local thread, never the remote one (ThreadMode openThreadKey)", () => {
    vi.useFakeTimers();
    const remoteKey = threadKey(THREAD_B, { nodeId: "peer" });
    const remoteRef = rightPanelThreadRef(remoteKey);
    useRightPanelStore.getState().open(remoteRef, "files");
    // The local thread with the open remote thread's raw id has a browser space waiting on the person.
    openGoat2BrowserTab(refB, "tab-local", "https://local.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "tab-local");
    applyAgentCursorFrame(THREAD_B, makeCursor("tab-local", { needsYou: true, label: "Local Bot" }));
    cleanups.push(() => useRightPanelStore.getState().removeThread(remoteRef));

    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const opened: string[] = [];
    // ThreadMode's two opens: a thread id from the open thread's surfaces resolves on that thread's machine first
    // (openFromThread); a store key a surface already resolved opens as it is (openThreadKey).
    const openFromThread = (id: string) => opened.push(resolveThreadOpenKey(client.getSnapshot().state.cards, id, threadKeyNodeId(remoteKey)).key);
    const openThreadKey = (key: string) => opened.push(key);
    const row = document.createElement("div");
    document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => {
      act(() => root.unmount());
      row.remove();
    });
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1ThreadRightPanel threadId={remoteKey} cwd="/tmp/spaces" container={row} onOpenThread={openFromThread} onOpenThreadKey={openThreadKey} />
          </V1Boundary>
        </HostProvider>,
      );
    });
    const chip = row.querySelector<HTMLButtonElement>("[data-right-panel-surface-content] [data-spaces-chip]");
    expect(chip).not.toBeNull();
    act(() => {
      chip?.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
      chip?.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    const jump = document.querySelector<HTMLButtonElement>(`[data-hover-preview-jump="${THREAD_B}"]`);
    expect(jump).not.toBeNull();
    act(() => jump?.click());
    expect(opened).toEqual([THREAD_B]);
  });
});
