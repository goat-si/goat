// Live retro 2026-12-11 (B2-2): an incognito (or any profile) agent tab attaches on about:blank, which never reports a
// committed page. It used to wait the whole openCommitWaitMs (5 s) before loading the page; it now lands at once,
// still only after its partition was read back, and the open still settles only after the DOM is ready.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { resolvePartitionScope } from "../BrowserSession.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "env1:thread1";

function profileHarness(opts: { readonly partitionFor: (runtimeTabId: string) => string; readonly domReady?: boolean }) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const calls: string[] = [];
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-incognito",
    openWaitMs: 30_000,
    openCommitWaitMs: 5_000,
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId) as string;
        calls.push(`open ${url}`);
        queueMicrotask(() => {
          // The guest attached on about:blank: the preview reports Idle for it, never Success.
          const st = {
            tabId: runtimeTabId, webContentsId: 970, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
            zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
            controller: "none", capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
          } as DesktopPreviewTabState;
          states.set(runtimeTabId, st);
          for (const l of subs) l(runtimeTabId, st);
        });
        return true;
      },
      close: () => (calls.push("close"), true),
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async (_id, url) => void calls.push(`navigate ${url}`),
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      guestPartition: (id) => opts.partitionFor(id),
      hasPartition: () => true,
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method: string) => (method === "DOM.getDocument" && opts.domReady !== false ? { root: { nodeId: 1 } } : {}),
      }),
    },
  });
  return { ports, calls };
}

test("an incognito agent tab loads its page as soon as its guest attached, without the 5 s commit wait", async () => {
  const h = profileHarness({ partitionFor: (id) => resolvePartitionScope("env1", "incognito", true, id).partition });
  const started = performance.now();
  const opened = await h.ports.portFor(THREAD).openAgentTab({ requestId: `${EPOCH}.incognito:1`, url: "https://example.com/", profile: { incognito: true } });
  const elapsed = performance.now() - started;
  assert.ok(!("kind" in opened), `the open answers the tab: ${JSON.stringify(opened)}`);
  assert.ok(elapsed < 1_000, `landed in ${Math.round(elapsed)} ms; it must not wait openCommitWaitMs`);
  assert.deepEqual(h.calls, ["open about:blank", "navigate https://example.com/"], "the page loads only after the partition check");
  h.ports.destroy();
});

test("the fast landing keeps the profile and readiness guarantees", async () => {
  const wrong = profileHarness({ partitionFor: () => "persist:goat2-browser" });
  const refused = await wrong.ports.portFor(THREAD).openAgentTab({ requestId: `${EPOCH}.incognito:2`, url: "https://example.com/", profile: { incognito: true } });
  assert.ok("kind" in refused && refused.kind === "refused" && refused.reason === "method_not_allowed");
  assert.deepEqual(wrong.calls, ["open about:blank", "close"], "a tab in the wrong partition closes before any page loads");
  wrong.ports.destroy();

  const unready = profileHarness({ partitionFor: (id) => resolvePartitionScope("env1", "incognito", true, id).partition, domReady: false });
  const lost = await unready.ports.portFor(THREAD).openAgentTab({ requestId: `${EPOCH}.incognito:3`, url: "https://example.com/", profile: { incognito: true } });
  assert.ok("kind" in lost && lost.kind === "unknown", "a page whose DOM never became ready is never answered as a ready tab");
  assert.equal(unready.calls.at(-1), "close");
  unready.ports.destroy();
});
