// PERF-P1-04 (docs/lanes/goat2_perf_workers.md): what evicting a hidden terminal drawer costs when the person comes
// back. The real drawer on the demo host, its terminal holding about 500 KB of output (the demo host keeps 512 KB, the
// real host up to 8 MiB). Coming back to a drawer that stayed mounted (hidden, then shown) writes only what arrived
// while it was hidden; coming back after eviction (unmounted, mounted again) replays the whole retained history into a
// new surface on the main thread.
import { ThreadId } from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { createRoot } from "react-dom/client";
import { afterAll, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { PersistentThreadTerminalDrawer } from "../components/PersistentThreadTerminals.tsx";
import { threadRefOf } from "../terminal/projectScriptRun";
import { installTerminalHost } from "../state/terminal";
import { frames, longTaskRecorder } from "../test/mainThreadProbe";

vi.setConfig({ testTimeout: 120_000, expect: { poll: { timeout: 30_000 } } });

const THREAD = "t-copy";
const world = demoWorld();
const fake = new FakeHost(world, { connect: "open" });
const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
// The app installs the terminal transport where it mounts the thread terminal (V1ThreadTerminal.tsx:166).
const uninstall = installTerminalHost(client);
const box = document.createElement("div");
box.style.cssText = "width:1100px;height:700px;display:flex;flex-direction:column";
document.body.append(box);
const root = createRoot(box);
afterAll(() => { root.unmount(); uninstall(); client.close(); box.remove(); });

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

const subscribes = () => fake.received.filter((f) => f.type === "subscribe_terminal").length;
// Terminal output bytes the host sends to this client (the demo host's delivery, as the real host's frames).
let outputBytes = 0;
const deliverable = fake as unknown as { deliver(frame: { type: string; data?: string }): void };
const deliver = deliverable.deliver.bind(fake);
deliverable.deliver = (frame) => { if (frame.type === "terminal_output") outputBytes += frame.data?.length ?? 0; deliver(frame); };

/** Long tasks and re-sent output from the step until the output stops (no new bytes for 500 ms, at most 20 s). */
async function measure(step: () => void) {
  const tasks = longTaskRecorder();
  const bytesBefore = outputBytes;
  step();
  await settled();
  await frames(3);
  return { resentKB: Math.round((outputBytes - bytesBefore) / 1024), longTasks: tasks.stop().summary };
}

async function settled() {
  const deadline = performance.now() + 20_000;
  let seen = -1;
  while (performance.now() < deadline && seen !== outputBytes) {
    seen = outputBytes;
    await new Promise((r) => setTimeout(r, 500));
  }
}

it("measures coming back to a busy terminal kept mounted against one evicted and mounted again", async () => {
  useTerminalUiStateStore.getState().setTerminalOpen(threadRefOf(THREAD), true);
  render(true);
  await expect.poll(() => fake.received.find((f) => f.type === "terminal_open")).toBeDefined();
  await expect.poll(() => subscribes()).toBeGreaterThan(0);
  const terminalId = useTerminalUiStateStore.getState().terminalUiStateByThreadKey;
  const layout = Object.values(terminalId)[0]!;
  const id = layout.terminalIds[0]!;
  // About 500 KB of build-log output, in 64 KB writes (the demo shell echoes input as output).
  const line = "[build] compiling crate goat2-host-core v0.1.0 (/work/crates/goat2-host-core) step 0042 ok\r";
  for (let i = 0; i < 8; i++) await client.writeTerminal(id, line.repeat(Math.floor(65536 / line.length)), { threadId: THREAD });
  // The demo shell echoes the writes: wait until all of it reached the drawer.
  await expect.poll(() => outputBytes, { timeout: 30_000 }).toBeGreaterThan(8 * Math.floor(65536 / line.length) * line.length);
  await settled();

  // Kept: hidden, then shown again.
  render(false);
  await frames(5);
  const kept = await measure(() => render(true));

  // Evicted: unmounted (the retention dropped it), then mounted again.
  const before = subscribes();
  root.render(<></>);
  await frames(5);
  const evicted = await measure(() => render(true));
  const resubscribed = subscribes() - before;

  console.log("TERMINAL_RETURN " + JSON.stringify({ outputKB: Math.round((8 * Math.floor(65536 / line.length) * line.length) / 1024), kept, evicted, resubscribed }));
  expect(kept.resentKB).toBe(0);
  expect(evicted.resentKB).toBeGreaterThan(400);
  expect(resubscribed).toBeGreaterThan(0);
});

