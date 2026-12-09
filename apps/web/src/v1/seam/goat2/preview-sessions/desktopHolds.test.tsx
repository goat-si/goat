// @vitest-environment jsdom
// Explicit desktop Take over is a SOFT_PAUSE: the person holds the app, the run stays alive, Resume hands back.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../../../../host/store.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { PreviewSessionStack } from "./PreviewSessionStack.tsx";
import { useDesktopHolds } from "./desktopHolds.ts";
import { resetDeviceStateStoreForTests } from "../../state/device.ts";

vi.mock("../../assets/assetUrls.ts", () => ({ useAssetUrls: (_env: unknown, resources: unknown[]) => resources.map(() => "https://example.test/screen.png"), useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let unmount: (() => void) | undefined;
afterEach(() => { unmount?.(); unmount = undefined; resetDeviceStateStoreForTests(); useDesktopHolds.setState({ held: {} }); vi.restoreAllMocks(); });

async function mountDesktopCard(overrides: Record<string, unknown>) {
  const now = new Date().toISOString();
  const state = emptyState();
  const id = "app-thread";
  const target = { kind: "app", label: "Notes" } as const;
  state.cards[id] = { ...thread_card__example, id, title: id, activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const call = item(id, "run", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [target] } } });
  state.threads[id] = { ...emptyThread(id, null), lines: [line(1, now, { type: "item.completed", runId: "run", engineLocator: null, item: call })], running: { current: { ...call, id: "current" } } };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }), stopComputerUse: vi.fn().mockResolvedValue({ ok: true }), resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }), ...overrides };
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack threadId={id} onOpenThread={() => {}} /></HostProvider>));
  return { container, client };
}

it("holds the desktop app for the person instead of stopping computer use, and Resume hands it back", async () => {
  const liveViewTakeControl = vi.fn().mockResolvedValue({ ok: true });
  const liveViewReleaseControl = vi.fn().mockResolvedValue({ ok: true });
  const { container, client } = await mountDesktopCard({ liveViewTakeControl, liveViewReleaseControl });
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(liveViewTakeControl).toHaveBeenCalledWith({ threadId: "app-thread", surface: "desktop" });
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(client.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));
  expect(container.textContent).toContain("Paused, you’re in control");
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(liveViewReleaseControl).toHaveBeenCalledWith({ threadId: "app-thread", surface: "desktop" });
  expect(client.resumeComputerUse).not.toHaveBeenCalled();
  expect(container.querySelector('[aria-label="Take over"]')).not.toBeNull();
});

it("reports a refused hold and stops nothing", async () => {
  const liveViewTakeControl = vi.fn().mockResolvedValue({ ok: false, error: { message: "Open desktop live view before taking control." } });
  const { container, client } = await mountDesktopCard({ liveViewTakeControl });
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(client.stopComputerUse).not.toHaveBeenCalled();
  expect(container.querySelector('[aria-label="Resume"]')).toBeNull();
  expect(useDesktopHolds.getState().held).toEqual({});
});
