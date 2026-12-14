// P14-6 pillar 3 in Chromium with the real drawer, Ghostty surface and demo host: a terminal drawer hidden for a minute
// gives its surface (WASM terminal and scrollback, canvas) back at the next idle reclaim pass, keeps its host watch,
// and shows the same history plus what arrived while it was suspended when it is shown again, with no new
// subscribe_terminal and no byte sent again.
import { ThreadId } from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/shared/keybindings";
import { createRoot } from "react-dom/client";
import { afterAll, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { PersistentThreadTerminalDrawer } from "../components/PersistentThreadTerminals.tsx";
import { installTerminalHost } from "../state/terminal";
import { GhosttyTerminalSurface } from "./ghostty/surface";
import { threadRefOf } from "./projectScriptRun";

vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 15_000 } } });

const THREAD = "t-copy";
const world = demoWorld();
const fake = new FakeHost(world, { connect: "open" });
const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
const uninstall = installTerminalHost(client);
const box = document.createElement("div");
box.style.cssText = "width:1000px;height:640px;display:flex;flex-direction:column";
document.body.append(box);
const root = createRoot(box);
afterAll(() => {
  root.unmount();
  uninstall();
  client.close();
  box.remove();
});

let outputBytes = 0;
let replays = 0;
const deliverable = fake as unknown as { deliver(frame: { type: string; data?: string; reset?: boolean }): void };
const deliver = deliverable.deliver.bind(fake);
deliverable.deliver = (frame) => {
  if (frame.type === "terminal_output") {
    outputBytes += frame.data?.length ?? 0;
    if (frame.reset === true && (frame.data?.length ?? 0) > 0) replays += 1;
  }
  deliver(frame);
};

const surfaces: GhosttyTerminalSurface[] = [];
const create = GhosttyTerminalSurface.create.bind(GhosttyTerminalSurface);
vi.spyOn(GhosttyTerminalSurface, "create").mockImplementation(async (mount, options) => {
  const surface = await create(mount, options);
  surfaces.push(surface);
  return surface;
});

function render(active: boolean) {
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <PersistentThreadTerminalDrawer threadRef={threadRefOf(THREAD)} threadId={ThreadId.make(THREAD)} active={active}
        composerHeight={0} launchContext={null} keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
        splitShortcutLabel={undefined} splitVerticalShortcutLabel={undefined} newShortcutLabel={undefined}
        closeShortcutLabel={undefined} onAddTerminalContext={() => {}} />
    </HostProvider>,
  );
}

const subscribes = () => fake.received.filter((frame) => frame.type === "subscribe_terminal").length;
const canvases = () => box.querySelectorAll("canvas").length;
// One mounted surface owns one persistent input target, a cursor bitmap and,
// when admitted by the driver, one retained WebGL backing. Count all during teardown.
function expectSurfaceLayers(surface: GhosttyTerminalSurface | undefined) {
  expect(surfaces.filter((s) => box.contains(s.canvas))).toEqual([surface]);
  expect(box.querySelectorAll("canvas.goat-ghostty-cursor")).toHaveLength(1);
  const gpu = box.querySelectorAll("canvas.goat-ghostty-gpu");
  expect(gpu.length).toBeLessThanOrEqual(1);
  expect(canvases()).toBe(2 + gpu.length);
}
const frames = async (count: number) => {
  for (let i = 0; i < count; i += 1) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
};

function screenText(surface: GhosttyTerminalSurface | undefined): string {
  if (!surface) return "";
  surface.selectAll();
  const text = surface.getSelection();
  surface.clearSelection();
  return text;
}

async function reclaimPass(atMs: number) {
  const now = vi.spyOn(Date, "now").mockReturnValue(atMs);
  // The pass waits for an idle period, which a loaded parallel run may not give for seconds: run it as a microtask.
  vi.stubGlobal("requestIdleCallback", (run: IdleRequestCallback) => {
    queueMicrotask(() => run({ didTimeout: false, timeRemaining: () => 50 }));
    return 1;
  });
  try {
    window.dispatchEvent(new Event("blur"));
    await new Promise<void>((resolve) => queueMicrotask(resolve));
  } finally {
    now.mockRestore();
    vi.unstubAllGlobals();
  }
  await frames(2);
}

it("suspends a terminal hidden for a minute and restores it from the retained buffer without resubscribing", async () => {
  useTerminalUiStateStore.getState().setTerminalOpen(threadRefOf(THREAD), true);
  render(true);
  await expect.poll(() => subscribes()).toBeGreaterThan(0);
  await expect.poll(() => surfaces.length).toBe(1);
  const layout = Object.values(useTerminalUiStateStore.getState().terminalUiStateByThreadKey)[0];
  const terminalId = layout?.terminalIds[0] ?? "";
  for (let line = 1; line <= 40; line += 1) await client.writeTerminal(terminalId, "echo p14-6 marker line " + line + "\r", { threadId: THREAD });
  await expect.poll(() => screenText(surfaces[0])).toContain("p14-6 marker line 40");
  const before = screenText(surfaces[0]);
  const subscribedBefore = subscribes();
  const replaysBefore = replays;

  render(false);
  await frames(3);
  const hiddenAt = Date.now();
  // Hidden for less than a minute: the pass keeps the surface.
  await reclaimPass(hiddenAt + 30_000);
  expectSurfaceLayers(surfaces[0]);

  // A minute later the pass suspends it: the canvas and WASM terminal go, the watch stays.
  await reclaimPass(hiddenAt + 61_000);
  await expect.poll(() => canvases()).toBe(0);
  expect(subscribes()).toBe(subscribedBefore);

  // Output while suspended lands in the retained buffer.
  const bytesBeforeWrite = outputBytes;
  await client.writeTerminal(terminalId, "echo after the suspend\r", { threadId: THREAD });
  await expect.poll(() => outputBytes).toBeGreaterThan(bytesBeforeWrite);

  render(true);
  await expect.poll(() => surfaces.length).toBe(2);
  expectSurfaceLayers(surfaces[1]);
  await expect.poll(() => screenText(surfaces[1])).toContain("after the suspend");
  const after = screenText(surfaces[1]);
  for (let line = 1; line <= 40; line += 1) expect(after).toContain("p14-6 marker line " + line);
  expect(after.startsWith(before.slice(0, 200))).toBe(true);
  // Restored from the client's buffer: no new subscription and no history replayed by the host.
  expect(subscribes()).toBe(subscribedBefore);
  expect(replays).toBe(replaysBefore);
});

it("handles an exit that happened while the terminal was suspended when it is shown again", async () => {
  const threadKey = Object.keys(useTerminalUiStateStore.getState().terminalUiStateByThreadKey)[0] ?? "";
  const terminalIds = () => useTerminalUiStateStore.getState().terminalUiStateByThreadKey[threadKey]?.terminalIds ?? [];
  const terminalId = terminalIds()[0] ?? "";
  expect(terminalId).not.toBe("");
  render(false);
  await frames(3);
  await reclaimPass(Date.now() + 61_000);
  await expect.poll(() => canvases()).toBe(0);
  // The shell ends while nothing draws it.
  fake.terminals.end(terminalId, "exited", 0);
  await frames(10);
  render(true);
  // As a drawer that stayed mounted would: the exit is handled and the drawer closes the terminal.
  await expect.poll(() => terminalIds().includes(terminalId)).toBe(false);
});
