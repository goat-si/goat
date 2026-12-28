// Form actions through the automation port: what the tab layer is asked to do, and what the caller is told.
import assert from "node:assert/strict";
import * as fs from "node:fs/promises";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { describe, it } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
import { GuestInputRefusedError } from "../preview/automation/AutomationHeldInput.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = newAutomationEpoch();
const ORIGIN = "https://app.example.test";

async function setup(tabs: Partial<AutomationTabSource>) {
  const store = createTabStore(makeTestPort("darwin").port);
  const sent: string[] = [];
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-forms",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const state: DesktopPreviewTabState = {
          tabId: runtimeTabId, webContentsId: 9, navStatus: { kind: "Success", url, title: "Form" }, canGoBack: false, canGoForward: false,
          zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false, controller: "none", capturing: false,
          updatedAt: "2026-12-23T00:00:00.000Z",
        };
        store.set(runtimeTabId, state);
        store.emitIfCurrent(runtimeTabId, state);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method: string) => {
          sent.push(method);
          return method === "DOM.getDocument" ? { root: { nodeId: 1 } } : {};
        },
      }),
      ...tabs,
    },
  });
  const port = ports.portFor("env-1:thread-forms");
  let seq = 0;
  const id = () => `${EPOCH}.forms:${(seq += 1)}`;
  const ref = (await port.openAgentTab({ requestId: id(), url: `${ORIGIN}/login` })) as AgentTabRef;
  const serve = (request: Record<string, unknown>) => serveRequest(port, id(), { tabRef: ref, ...request } as Parameters<typeof serveRequest>[2], performance.now() + 60_000, () => performance.now());
  return { port, ref, id, serve, sent, destroy: () => ports.destroy() };
}

describe("form actions through the port", () => {
  it("hands the frame of an observed target to every fill", async () => {
    const seen: unknown[] = [];
    const h = await setup({
      fillSecretField: async (_tab, node, _value, origin, kind, frameId) => (seen.push(["secret", node, origin, kind, frameId]), "ok"),
      fillLoginFields: async (_tab, node, _login, origin, frameId) => (seen.push(["login", node, origin, frameId]), { delivery: "complete", filledFields: ["password"] }),
      fillCardFields: async (_tab, node, _card, origin, frameId) => (seen.push(["card", node, origin, frameId]), { delivery: "complete", filledFields: ["number"] }),
    });
    const target = { kind: "ref", elementRef: { backendNodeId: 7, frameId: "frame-a" } };
    assert.equal((await h.serve({ op: "fill_secret", target, origin: ORIGIN, value: "pw" })).kind, "ok");
    assert.equal((await h.serve({ op: "fill_login", target, origin: ORIGIN, password: "pw" })).kind, "ok");
    assert.equal((await h.serve({ op: "fill_card", target, origin: ORIGIN, number: "4242" })).kind, "ok");
    assert.deepEqual(seen, [["secret", 7, ORIGIN, "secret", "frame-a"], ["login", 7, ORIGIN, "frame-a"], ["card", 7, ORIGIN, "frame-a"]]);
    // Without a frame the tab's own origin has to match, and a frame alone names no field.
    const wrongOrigin = await h.serve({ op: "fill_secret", target: { kind: "ref", elementRef: { backendNodeId: 7 } }, origin: "https://pay.example.test", value: "pw" });
    assert.deepEqual({ kind: wrongOrigin.kind, reason: "reason" in wrongOrigin ? wrongOrigin.reason : undefined }, { kind: "refused", reason: "origin_mismatch" });
    assert.equal(wrongOrigin.submission_diagnostics?.schema_version, 1);
    const frameOnly = await h.port.fillSecret(h.id(), h.ref, { origin: ORIGIN, frameId: "frame-a" }, "pw");
    assert.equal("reason" in frameOnly && frameOnly.reason, "params_not_allowed");
    assert.equal(seen.length, 3);
    h.destroy();
  });

  it("reports input an unfocused guest cannot take as refused, with nothing sent", async () => {
    const h = await setup({
      dispatchDirectInput: async (_tab, method) => {
        if (method === "Input.imeSetComposition") throw new GuestInputRefusedError("Nothing was sent.");
        return true;
      },
    });
    const lease = await h.port.cdp(h.ref);
    assert.ok(!("kind" in lease));
    h.sent.length = 0;
    const refused = await lease.send("Input.imeSetComposition", { text: "한", selectionStart: 1, selectionEnd: 1 }, h.id());
    assert.ok("kind" in refused);
    assert.deepEqual([refused.reason, refused.nothingSent, refused.message], ["unavailable", true, "Nothing was sent."]);
    const pasted = await h.port.pasteVirtualClipboard?.(h.ref, { text: "" });
    assert.ok(pasted && !("kind" in pasted));
    assert.equal(h.sent.some((method) => method.startsWith("Input.")), false, "the root target gets no input");
    // The refusal leaves no unknown effect behind: the next input goes out.
    assert.equal("receipt" in (await lease.send("Input.insertText", { text: "한글" }, h.id())), true);
    h.destroy();
  });

  it("answers a fill whose outcome is not known as unknown, and a missing target as nothing sent", async () => {
    let status: "unknown_after_effect" | "target_gone" = "unknown_after_effect";
    const target = { kind: "ref", elementRef: { backendNodeId: 7 } };
    const fills = [
      { op: "fill_secret", target, origin: ORIGIN, value: "123456" },
      { op: "fill_login", target, origin: ORIGIN, password: "pw" },
      { op: "fill_card", target, origin: ORIGIN, number: "4242" },
    ];
    for (const fill of fills) {
      const h = await setup({ fillSecretField: async () => status, fillLoginFields: async () => status, fillCardFields: async () => status, evaluateExpression: async () => ({ value: 1 }) });
      status = "target_gone";
      const gone = await h.serve(fill);
      assert.deepEqual({ kind: gone.kind, reason: "reason" in gone ? gone.reason : undefined }, { kind: "refused", reason: "params_not_allowed" }, fill.op);
      assert.equal(gone.submission_diagnostics?.schema_version, 1, fill.op);
      status = "unknown_after_effect";
      const outcome = await h.serve(fill);
      assert.deepEqual([outcome.kind, "reason" in outcome && outcome.reason], ["unknown", "lost_channel"], fill.op);
      // The page may hold the value, so it stays fenced.
      const evaluated = await h.serve({ op: "evaluate", expression: "document.title" });
      assert.notEqual(evaluated.kind, "ok", fill.op);
      h.destroy();
    }
  });

  it("uploads through a button within the relay's deadline, and clicks nothing once it has passed", async () => {
    const dir = await fs.mkdtemp(path.join(tmpdir(), "goat2-forms-port-"));
    try {
      const file = path.join(dir, "a.txt");
      await fs.writeFile(file, "a");
      const listeners = new Set<(event: unknown, method: string, params: unknown) => void>();
      const methods: string[] = [];
      let stall = 0;
      const send = async (method: string, params: Record<string, unknown> = {}): Promise<unknown> => {
        methods.push(method);
        if (method === "DOM.describeNode") return { node: { nodeName: "BUTTON", attributes: [] } };
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "DOM.getContentQuads") return { quads: [[0, 0, 20, 0, 20, 20, 0, 20]] };
        // The page takes longer than the deadline to answer the arm.
        if (method === "Page.setInterceptFileChooserDialog" && params["enabled"] === true) clock += stall;
        if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseReleased") {
          queueMicrotask(() => listeners.forEach((listener) => listener({}, "Page.fileChooserOpened", { frameId: "main", backendNodeId: 5, mode: "selectSingle" })));
        }
        return {};
      };
      const helpers = createAutomationDomHelpers(async () => ({
        isDestroyed: () => false, isDevToolsOpened: () => false, send, sendMain: send,
        onMessage: (listener) => void listeners.add(listener), offMessage: (listener) => void listeners.delete(listener),
      }));
      const realNow = performance.now.bind(performance);
      let clock = 0;
      performance.now = () => realNow() + clock;
      try {
        const h = await setup({ uploadFiles: helpers.uploadFiles });
        const upload = () => h.serve({ op: "upload", target: { kind: "ref", elementRef: { backendNodeId: 7 } }, files: [file] });
        assert.equal((await upload()).kind, "ok");
        assert.ok(methods.includes("DOM.setFileInputFiles"));
        methods.length = 0;
        stall = 120_000;
        assert.deepEqual(await upload(), { kind: "refused", reason: "expired" });
        assert.equal(methods.includes("Input.dispatchMouseEvent"), false);
        assert.equal(methods.at(-1), "Page.setInterceptFileChooserDialog", "disarmed");
        h.destroy();
      } finally {
        performance.now = realNow;
      }
    } finally {
      await fs.rm(dir, { recursive: true, force: true });
    }
  });

  it("checks a directory before the tab sees it, and names a covered upload button", async () => {
    const dir = await fs.realpath(await fs.mkdtemp(path.join(tmpdir(), "goat2-forms-port-")));
    try {
      await fs.writeFile(path.join(dir, "a.txt"), "a");
      const uploads: unknown[] = [];
      let answer: "ok" | "occluded" = "ok";
      const h = await setup({ uploadFiles: async (_tab, node, files, frameId, _deadline, directory) => (uploads.push([node, files, frameId, directory]), answer) });
      const target = { kind: "ref", elementRef: { backendNodeId: 7, frameId: "frame-a" } };
      const upload = (files: ReadonlyArray<string>) => h.serve({ op: "upload", target, files });
      assert.equal((await upload([dir])).kind, "ok");
      assert.equal((await upload([path.join(dir, "a.txt")])).kind, "ok");
      assert.deepEqual(uploads, [[7, [dir], "frame-a", true], [7, [path.join(dir, "a.txt")], "frame-a", false]]);
      assert.deepEqual(await upload([dir, path.join(dir, "a.txt")]), { kind: "refused", reason: "params_not_allowed" }, "a directory goes alone");
      answer = "occluded";
      assert.deepEqual(await upload([dir]), { kind: "refused", reason: "occluded" });
      await fs.writeFile(path.join(dir, ".env"), "TOKEN=x");
      assert.deepEqual(await upload([dir]), { kind: "refused", reason: "params_not_allowed" });
      assert.equal(uploads.length, 3, "the refused directories never reach the tab");
      h.destroy();
    } finally {
      await fs.rm(dir, { recursive: true, force: true });
    }
  });
});
