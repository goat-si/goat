// @vitest-environment jsdom
// Explicit desktop Take over is a SOFT_PAUSE: the person holds the app, the run stays alive, Resume hands back.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { item, line } from "../host/fakeHost.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { PreviewSessionStack } from "./PreviewSessionStack.tsx";
import { releaseDesktopThread, useDesktopHolds } from "./desktopHolds.ts";
import { resetDeviceStateStoreForTests } from "../state/device.ts";

vi.mock("../assets/assetUrls.ts", () => ({ useAssetUrls: (_env: unknown, resources: unknown[]) => resources.map(() => "https://example.test/screen.png"), useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let unmount: (() => void) | undefined;
afterEach(() => { unmount?.(); unmount = undefined; resetDeviceStateStoreForTests(); for (const threadId of Object.keys(useDesktopHolds.getState().held)) releaseDesktopThread(threadId, null, () => {}); vi.restoreAllMocks(); });

async function mountDesktopCard(overrides: Record<string, unknown>) {
  const now = new Date().toISOString();
  const state = emptyState();
  const id = "app-thread";
  const target = { kind: "app", label: "Notes" } as const;
  state.cards[id] = { ...thread_card__example, id, title: id, activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const call = item(id, "run", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [target] } } });
  // The thread on screen: its timeline subscribed to it.
  state.threads[id] = { ...emptyThread(id, "s1"), caughtUp: true, lines: [line(1, now, { type: "item.completed", runId: "run", engineLocator: null, item: call })], running: { current: { ...call, id: "current" } } };
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const controlListeners = new Set<(control: { threadId: string; surface: string; controller: string }) => void>();
  const host = {
    push: (control: { threadId: string; surface: string; controller: string }) => { for (const cb of controlListeners) cb(control); },
    setSnapshot: (next: Partial<typeof snapshot>) => { snapshot = { ...snapshot, ...next }; for (const fn of listeners) fn(); },
  };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, subscribeLiveViewControl: (cb: (control: { threadId: string; surface: string; controller: string }) => void) => { controlListeners.add(cb); return () => controlListeners.delete(cb); }, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }), stopComputerUse: vi.fn().mockResolvedValue({ ok: true }), resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }), ...overrides };
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack threadId={id} onOpenThread={() => {}} /></HostProvider>));
  return { container, client, host };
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

it("drops the hold when the host ends the control or the connection, so the card never claims a hold the agent ignores", async () => {
  const liveViewTakeControl = vi.fn().mockResolvedValue({ ok: true });
  const liveViewReleaseControl = vi.fn().mockResolvedValue({ ok: true });
  const { container, client, host } = await mountDesktopCard({ liveViewTakeControl, liveViewReleaseControl });
  const takeOver = async () => act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());

  await takeOver();
  expect(useDesktopHolds.getState().held).toEqual({ "app-thread": true });
  // Another thread's or surface's change leaves this hold alone.
  await act(async () => host.push({ threadId: "other", surface: "desktop", controller: "none" }));
  await act(async () => host.push({ threadId: "app-thread", surface: "browser", controller: "none" }));
  expect(useDesktopHolds.getState().held).toEqual({ "app-thread": true });
  // The host revoked the lease (emergency stop, lost driver): the card offers Take over again.
  await act(async () => host.push({ threadId: "app-thread", surface: "desktop", controller: "none" }));
  expect(useDesktopHolds.getState().held).toEqual({});
  expect(container.querySelector('[aria-label="Take over"]')).not.toBeNull();

  await takeOver();
  expect(useDesktopHolds.getState().held).toEqual({ "app-thread": true });
  await act(async () => host.setSnapshot({ connection: "closed" }));
  expect(useDesktopHolds.getState().held).toEqual({});

  // An emergency stop on top of a hold: Resume hands the app back and resumes computer use.
  await act(async () => host.setSnapshot({ connection: "open" }));
  await takeOver();
  await act(async () => host.setSnapshot({ computerUseState: { emergencyStopped: true } }));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(liveViewReleaseControl).toHaveBeenCalledWith({ threadId: "app-thread", surface: "desktop" });
  expect(client.resumeComputerUse).toHaveBeenCalledOnce();
  expect(useDesktopHolds.getState().held).toEqual({});
});
