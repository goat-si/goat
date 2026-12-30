// Security/isolation guards for sleeping agent tabs: ephemeral tabs never sleep; wrong-partition wake closes tab.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { AGENT_TAB_IDLE_MS } from "./AutomationAgentTabSleep.ts";
import { deadlineClock, type AutomationEvent } from "./AutomationPort.ts";
import { THREAD, state, harness, flush, openTab } from "./testing/automationPorts.test.harness.ts";

const PERSISTENT = "persist:goat2-browser";

function clocked(partition: string | null | (() => string | null) = PERSISTENT) {
  const clock = { now: 1_000_000 };
  const h = harness(1000, 5_000, { now: () => clock.now, ...(partition === "unset" ? {} : { partition }) });
  return { h, clock, port: h.ports.portFor(THREAD) };
}
const refused = (value: unknown): string | null =>
  typeof value === "object" && value !== null && (value as { kind?: unknown }).kind === "refused" ? String((value as { reason?: unknown }).reason) : null;

test("an agent tab in an ephemeral or unknown partition never sleeps", async () => {
  for (const partition of ["goat2-browser-ephemeral-0123456789abcdef0123", null, "unset"]) {
    const { h, clock, port } = clocked(partition);
    const { runtime } = await openTab(h, port);
    clock.now += 10 * AGENT_TAB_IDLE_MS;
    assert.equal(h.ports.keepAgentTabAwake(runtime), true, String(partition));
  }
});

test("a woken guest in another partition than the one the tab slept in closes the tab instead of serving the agent", async () => {
  const partition = { value: PERSISTENT };
  const { h, clock, port } = clocked(() => partition.value);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const { ref, runtime } = await openTab(h, port);
  clock.now += AGENT_TAB_IDLE_MS + 1;
  h.idleClose(runtime);
  partition.value = "persist:goat2-browser-profile-0123456789abcdef0123";
  const waking = port.wakeAgentTab?.(ref, deadlineClock() + 10_000);
  await flush();
  h.set(runtime, state(runtime, { webContentsId: 78, navStatus: { kind: "Success", url: "https://example.com/", title: "" } }));
  await waking;
  assert.ok(h.calls.includes("close tab1"));
  assert.ok(events.some((event) => event.kind === "state" && event.reset === "closed"));
  assert.equal(refused(await port.observe(ref)), "tab_closed");
});
