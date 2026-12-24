// @vitest-environment jsdom
// Stage Mode entry points (Part 15 P15-4): the thread header's toggle, the command palette entry, and the thread canvas
// that loads the stage chunk only while the stage is open and keeps the transcript mounted across open and exit.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { item, line } from "../host/fakeHost.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider } from "../details/V1ThreadDetailsPopover.tsx";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { stagePaletteItems } from "../palette/stagePaletteItems.tsx";
import { installPalettePort } from "../palette/palettePort.ts";

vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: () => [], useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const containers: Array<{ unmount: () => void }> = [];
afterEach(() => {
  for (const c of containers.splice(0)) c.unmount();
  usePreviewSessionStack.setState({ stage: {}, stageAvailable: {} });
});

function fakeClient() {
  const now = new Date().toISOString();
  const card = { ...thread_card__example, id: "stage-thread", title: "Stage test", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const state = emptyState();
  state.cards["stage-thread"] = card;
  const call = item("stage-thread", "r", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes" }], calls: [{ method: "click", verb: "click", outcome: "confirmed", durationMs: 4 }] } } });
  state.threads["stage-thread"] = { ...emptyThread("stage-thread", null), lines: [line(1, now, { type: "item.completed", runId: "r", engineLocator: null, item: call })] };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, watchForgeCapability: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, subscribeLiveViewControl: () => () => {}, getPreviewDisconnectEpoch: () => 0 };
  return { card, state, client };
}

function mount(node: React.ReactNode, client: unknown) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  containers.push({ unmount: () => { act(() => root.unmount()); container.remove(); } });
  return { container, render: () => act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>{node}</HostProvider>)) };
}

it("offers the stage in the header while the thread has a live surface, and the palette follows it", async () => {
  const { client } = fakeClient();
  const header = mount(<AgentScreenCardsToggle threadId="stage-thread" />, client);
  await header.render();
  const toggle = header.container.querySelector<HTMLButtonElement>("[data-stage-toggle]");
  expect(toggle?.getAttribute("aria-pressed")).toBe("false");
  expect(usePreviewSessionStack.getState().stageAvailable["stage-thread"]).toBe(true);
  installPalettePort({ activeThreadId: "stage-thread" } as never);
  expect(stagePaletteItems().map((entry) => entry.value)).toEqual(["action:stage-enter"]);
  await act(async () => toggle?.click());
  expect(usePreviewSessionStack.getState().stage["stage-thread"]).toBe(true);
  expect(header.container.querySelector("[data-stage-toggle]")?.getAttribute("aria-pressed")).toBe("true");
  expect(stagePaletteItems().map((entry) => entry.value)).toEqual(["action:stage-exit"]);
  await act(async () => stagePaletteItems()[0]?.run());
  expect(usePreviewSessionStack.getState().stage["stage-thread"]).toBeUndefined();
  installPalettePort({ activeThreadId: "another-thread" } as never);
  expect(stagePaletteItems()).toEqual([]);
  installPalettePort(null);
});

it("loads the stage only while open, beside the same transcript element, in place of the floating cards", async () => {
  const { card, state, client } = fakeClient();
  const canvas = mount(
    <V1StartedThreadDetailsProvider>
      <V1StartedThreadCanvas threadId="stage-thread" card={card} cards={state.cards}><div data-test-transcript="">Thread body</div></V1StartedThreadCanvas>
    </V1StartedThreadDetailsProvider>,
    client,
  );
  await canvas.render();
  const transcript = canvas.container.querySelector("[data-test-transcript]");
  expect(canvas.container.querySelector("[data-stage-surface-pane]")).toBeNull();
  await vi.waitFor(() => expect(canvas.container.querySelector('aside[aria-label="Agents on screen"]')).not.toBeNull());
  await act(async () => usePreviewSessionStack.getState().setStage("stage-thread", true));
  await vi.waitFor(() => expect(canvas.container.querySelector("[data-stage-surface-pane]")).not.toBeNull());
  await vi.waitFor(() => expect(canvas.container.querySelector("[data-stage-rail]")).not.toBeNull());
  expect(canvas.container.querySelector("[data-started-thread-canvas]")?.getAttribute("data-stage-mode")).toBe("open");
  expect(canvas.container.querySelector("[data-test-transcript]")).toBe(transcript);
  expect(canvas.container.querySelector('aside[aria-label="Agents on screen"]')).toBeNull();
  expect(canvas.container.querySelector("[data-stage-title]")?.textContent).toBe("Notes");
  expect(canvas.container.querySelector("[data-stage-action]")?.textContent).toContain("Clicked");
  await act(async () => canvas.container.querySelector<HTMLButtonElement>("[data-stage-exit]")?.click());
  expect(canvas.container.querySelector("[data-stage-surface-pane]")).toBeNull();
  expect(canvas.container.querySelector("[data-test-transcript]")).toBe(transcript);
});
