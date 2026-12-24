// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { item, line } from "../host/fakeHost.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider } from "../details/V1ThreadDetailsPopover.tsx";

vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: () => [], useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("mounts actual live preview cards in the main thread canvas", async () => {
  const now = new Date().toISOString();
  const card = { ...thread_card__example, id: "mount-thread", title: "Mount test", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const state = emptyState(); state.cards["mount-thread"] = card;
  const call = item("mount-thread", "r", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes" }] } } });
  state.threads["mount-thread"] = { ...emptyThread("mount-thread", null), lines: [line(1, now, { type: "item.completed", runId: "r", engineLocator: null, item: call })] };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, watchForgeCapability: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {} };
  const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><V1StartedThreadDetailsProvider><V1StartedThreadCanvas threadId="mount-thread" card={card} cards={state.cards}><div>Thread body</div></V1StartedThreadCanvas></V1StartedThreadDetailsProvider></HostProvider>));
    const canvas = container.querySelector("[data-started-thread-canvas]");
    await vi.waitFor(() => {
      expect(canvas?.textContent).toContain("Notes");
      expect(canvas?.querySelector('aside[aria-label="Agents on screen"]')).not.toBeNull();
    });
  } finally { act(() => root.unmount()); container.remove(); }
});
