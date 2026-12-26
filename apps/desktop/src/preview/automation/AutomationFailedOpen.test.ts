// openAgentTab when the first page does not load: the tab closes and the answer names the failure.
import { strict as assert } from "node:assert";
import { test, type TestContext } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { THREAD, harness, flush, id } from "./testing/automationPorts.test.harness.ts";

/** The shared harness, its ports destroyed after the test, also when the test fails. */
function harnessFor(t: TestContext, ...args: Parameters<typeof harness>) {
  const h = harness(...args);
  t.after(() => h.ports.destroy());
  return h;
}

const loadFailed = (code: number, committed = false) =>
  ({ navStatus: { kind: "LoadFailed", url: "http://localhost:3999/", title: "", code, description: "", ...(committed ? { committed } : {}) } }) as Partial<DesktopPreviewTabState>;

test("a page that was cut off while it loaded opens: what arrived can be read", async (t) => {
  const h = harnessFor(t);
  const opening = h.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  // A committed page still reads as loading until its main frame is done, so it never was a Success.
  const runtime = h.attach(7, { navStatus: { kind: "Loading", url: "https://example.com/", title: "" } });
  await flush();
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), ...loadFailed(-354, true) });
  assert.ok(!("kind" in (await opening)));
  assert.deepEqual(h.calls, []);
});

test("an open whose first load failed closes the tab and names the failure, also when the id is replayed", async (t) => {
  for (const [code, reason] of [[-102, "navigation_failed"], [-105, "navigation_failed"], [-20, "navigation_blocked"]] as const) {
    const h = harnessFor(t);
    const port = h.ports.portFor(THREAD);
    const request = { requestId: id(1), url: "http://localhost:3999/" };
    const opening = port.openAgentTab(request);
    await flush();
    h.attach(7, loadFailed(code));
    const opened = await opening;
    assert.ok("kind" in opened && opened.kind === "unknown", JSON.stringify(opened));
    assert.equal(opened.reason, reason);
    assert.deepEqual(h.calls, ["close tab1"], "the tab does not stay behind");
    const replayed = await port.openAgentTab(request);
    assert.ok("kind" in replayed && replayed.kind === "unknown", JSON.stringify(replayed));
    assert.equal(replayed.reason, reason);
    assert.equal(h.opens.length, 1, "a replay opens nothing");
  }
});

test("a load that fails while the open waits for its first page is a failed open", async (t) => {
  const h = harnessFor(t);
  const opening = h.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "http://localhost:3999/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Loading", url: "http://localhost:3999/", title: "" } });
  await flush();
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), ...loadFailed(-102) });
  const opened = await opening;
  assert.ok("kind" in opened && opened.kind === "unknown" && opened.reason === "navigation_failed", JSON.stringify(opened));
});

test("a page that never committed and fails during the DOM check is a failed open", async (t) => {
  const h = harnessFor(t, 1_000, 20);
  const opening = h.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "http://localhost:3999/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Loading", url: "http://localhost:3999/", title: "" } });
  h.setOnSend(() => { h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), ...loadFailed(-102) }); });
  const opened = await opening;
  assert.ok("kind" in opened && opened.kind === "unknown" && opened.reason === "navigation_failed", JSON.stringify(opened));
});

test("a crashed page and a page that failed after it committed keep their tab", async (t) => {
  const crashed = harnessFor(t);
  const opening = crashed.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  crashed.attach(7, loadFailed(-1000));
  assert.ok(!("kind" in (await opening)), "a gone renderer has its own recovery");

  const cut = harnessFor(t);
  const committed = cut.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = cut.attach();
  // The log collectors send too, maybe before the open looks at the page, so only the DOM check fails it.
  cut.setOnSend((method) => { if (method === "DOM.getDocument") cut.set(runtime, { ...(cut.tabs.get(runtime) as DesktopPreviewTabState), ...loadFailed(-354) }); });
  assert.ok(!("kind" in (await committed)), "the document is there to read");
});
