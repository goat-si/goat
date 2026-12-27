// A screenshot that gets no frame in time is tried once more, and a refused one says why in fixed words.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { flush } from "../test-fixtures/previewTestkit.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { createPreviewManager } from "./Manager.ts";
import type { PreviewPort } from "./previewPort.ts";

const PUBLIC_DNS_EGRESS = { lookup: async () => [{ address: "93.184.216.34", family: 4 as const }] };

/** An agent tab on a fake guest. Long capture timeouts take milliseconds. */
const openTab = async (cdp: ReturnType<typeof makeFakeCdp>, capturePage: () => Promise<unknown>) => {
  const logs: string[] = [];
  const guest = makeCaptureGuest({ id: 61, cdp, capturePage: capturePage as never });
  const port: PreviewPort = {
    fromId: () => guest.wc as unknown as Electron.WebContents,
    platform: "darwin",
    now: () => Date.UTC(2026, 10, 29, 12),
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs >= 1_000 ? 15 : 0), // discipline-allow: test-fixed-sleep the timer of the port under test, only shortened
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
  };
  const manager = createPreviewManager(port, { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
  const agent = manager.automation.portFor("goat2-local:thread-retry");
  manager.subscribeAgentTabRequests((request) => {
    if (request.action !== "open") return;
    const runtimeTabId = runtimeTabIdFor(request.threadKey, request.tabId);
    if (!runtimeTabId) return;
    void (async () => {
      await manager.createTab(runtimeTabId);
      await manager.registerWebview(runtimeTabId, guest.wc.id);
    })();
  });
  const tab = await agent.openAgentTab({ requestId: agent.epoch + ".c:1", url: "https://example.com" });
  assert.ok("tabId" in tab);
  await flush();
  return { agent, tab, logs };
};

/** Answers Page.captureScreenshot from the list, one entry per call; "hang" never answers. */
const withCaptures = (cdp: ReturnType<typeof makeFakeCdp>, answers: ReadonlyArray<"hang" | "png">): { calls: number } => {
  const count = { calls: 0 };
  const send = cdp.debuggee.sendCommand.bind(cdp.debuggee);
  cdp.debuggee.sendCommand = ((method: string, params?: object, sessionId?: string) => {
    if (method !== "Page.captureScreenshot") return send(method, params as never, sessionId);
    const answer = answers[count.calls] ?? "hang";
    count.calls += 1;
    return answer === "hang" ? new Promise(() => undefined) : Promise.resolve({ data: PNG_1X1 });
  }) as typeof cdp.debuggee.sendCommand;
  return count;
};
const PNG_1X1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

describe("a screenshot that gets no frame in time", () => {
  it("is taken by the second try, with new masks", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const captures = withCaptures(cdp, ["hang", "png"]);
    const { agent, tab, logs } = await openTab(cdp, () => new Promise(() => undefined));
    const shot = await agent.capturePng(tab);
    assert.ok(!("kind" in shot), JSON.stringify(shot));
    assert.equal(captures.calls, 2);
    assert.equal(cdp.helperCalls.filter((call) => call.method === "collect").length, 2, "the page is read again for the second picture");
    assert.equal(cdp.helperCalls.filter((call) => call.method === "cleanup").length, 2);
    assert.ok(logs.some((line) => line.includes("retrying once")));
    agent.dispose();
  });

  it("is refused as capture_timeout after two tries, never more", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const captures = withCaptures(cdp, []);
    const { agent, tab } = await openTab(cdp, () => new Promise(() => undefined));
    const shot = await agent.capturePng(tab);
    assert.equal("kind" in shot && shot.reason, "capture_timeout");
    assert.equal(captures.calls, 2);
    agent.dispose();
  });
});

describe("a refused screenshot", () => {
  it("says which check refused it and nothing about the page", async () => {
    const SECRET = "hunter2-zebra";
    const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const send = cdp.debuggee.sendCommand.bind(cdp.debuggee);
    let verified = 0;
    cdp.debuggee.sendCommand = (async (method: string, params?: object, sessionId?: string) => {
      const expression = String((params as { expression?: unknown } | undefined)?.expression);
      if (method === "Runtime.evaluate" && expression.includes("].collect("))
        return { result: { value: { fields: [{ index: 0, type: "password", autocomplete: null, name: "pw-" + SECRET, id: null, label: SECRET, value: SECRET }], texts: [], used: 10, overflow: false } } };
      if (method === "Runtime.evaluate" && expression.includes("].verify(") && (verified += 1) > 1)
        return { result: { value: { ok: false, forced: 0, failures: 1, masked: true, hides: true } } };
      return send(method, params as never, sessionId);
    }) as typeof cdp.debuggee.sendCommand;
    const { agent, tab, logs } = await openTab(cdp, async () => pngImage(Buffer.from("png")));
    const shot = await agent.capturePng(tab);
    assert.ok("kind" in shot);
    assert.equal(shot.reason, "redaction_refused");
    assert.deepEqual(shot.diagnostic, { rule: "mask_moved", category: "sensitive_field", phase: "verify", elementRole: "field", frameKind: "top" });
    assert.ok(!JSON.stringify(shot).includes(SECRET) && !logs.join("\n").includes(SECRET), "nothing of the page is told");
    assert.ok(logs.some((line) => line.includes("rule=mask_moved")), "the log says why too");
    agent.dispose();
  });

  it("always has a reason, also where none was worked out", () => {
    const error = new PreviewCaptureRedactionError({ tabId: "t", webContentsId: 1, reason: "no-control-session" });
    assert.equal(error.diagnostic.rule, "no_control_session");
  });
});
