// Security & deadline guards for AutomationPortsObserve: fenced localStorage/paste, bounded logs, expired deadlines.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { deadlineClock, type AgentTabRef } from "./AutomationPort.ts";
import { THREAD, harness, flush, id, openTab, echoPage } from "./testing/automationPorts.test.harness.ts";

test("localStorage import and virtual paste run no script before unknown-effect read-back or during human control", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const writes = [
    () => port.importLocalStorage?.(ref, { expectedOrigin: "https://example.test", entries: [{ key: "k", value: "v" }] }),
    () => port.fieldStep?.(ref, undefined, { op: "paste", key: "k", phase: "looks", text: "hello" }),
  ];
  const expectRefused = async (reason: string) => {
    const before = h.sent.filter(([, m]) => m === "Runtime.evaluate").length;
    for (const write of writes) assert.equal(((await write()) as { reason?: string } | undefined)?.reason, reason);
    assert.equal(h.sent.filter(([, m]) => m === "Runtime.evaluate").length, before);
  };

  h.setNavigateFails(true);
  assert.equal((await port.navigate(id(90), ref, "https://example.test/")).kind, "unknown");
  await expectRefused("unavailable");
  h.setNavigateFails(false);
  h.setSources(echoPage("Zq8Wn4Tr6"));
  assert.ok(!("kind" in (await port.observe(ref))));

  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), controller: "human" });
  await flush();
  await expectRefused("user_in_control");
  h.ports.destroy();
});

test("I3b: oversized page log strings/URLs are bounded at insertion and reattach keeps entries without leaking listeners", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  await flush();
  h.cdpEvent("Runtime.consoleAPICalled", { type: "log", args: Array.from({ length: 16 }, () => ({ type: "string", value: "y".repeat(1_000_000) })) });
  h.cdpEvent("Network.requestWillBeSent", { requestId: "big", request: { url: "data:text/plain," + "z".repeat(1_000_000), method: "GET" } });
  h.cdpEvent("Network.loadingFailed", { requestId: "big", errorText: "x" });
  const logs = await port.logs(ref, 0);
  assert.ok(!("kind" in logs) && JSON.stringify(logs).length < 20_000);

  h.detach();
  assert.equal(h.listenerCount(), 0);
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), webContentsId: 77 });
  await flush();
  assert.equal(h.listenerCount(), 2);
  h.detach();
  h.setDevtools(true);
  assert.equal(((await port.logs({ ...ref, generation: 2 }, 0)) as { reason?: string }).reason, "devtools_open");
  h.ports.destroy();
});

test("caller deadlines: expired ids stay expired on replay and renderer-dropped late requests refuse expired", async () => {
  const h = harness(1_000);
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.attach();
  const ref = (await opening) as AgentTabRef;

  const past = await port.navigate(id(2), ref, "https://example.com/a", { deadlineAt: 0 });
  assert.deepEqual([past.kind, (past as { reason?: string }).reason], ["refused", "expired"]);
  assert.equal(((await port.navigate(id(2), ref, "https://example.com/a", { deadlineAt: deadlineClock() + 60_000 })) as { reason?: string }).reason, "expired");

  h.setNavigateExpires(true);
  const during = await port.navigate(id(3), ref, "https://example.com/b", { deadlineAt: deadlineClock() + 60_000 });
  assert.deepEqual([during.kind, (during as { reason?: string }).reason], ["refused", "expired"]);
  assert.deepEqual(h.calls, []);

  h.setRendererLate(true);
  const lateOpen = await port.openAgentTab({ requestId: id(4), url: "https://example.com/b", deadlineAt: deadlineClock() + 60_000 });
  assert.equal((lateOpen as { reason?: string }).reason, "expired");
  assert.equal(((await port.openAgentTab({ requestId: id(4), url: "https://example.com/b" })) as { reason?: string }).reason, "expired");
  h.ports.destroy();
});
