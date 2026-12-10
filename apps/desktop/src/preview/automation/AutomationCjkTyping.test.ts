// Tests verifying agent automation CJK / multi-byte typing uses CDP Input.insertText
// verbatim (never per-character Input.dispatchKeyEvent) while Backspace/Enter keys work cleanly.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  checkCdpParams,
  type AgentTabRef,
  type CdpLease,
} from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";

const EPOCH = "a".repeat(32);
const THREAD = "env1:thread-cjk";
const reqId = (seq: number) => `${EPOCH}.host-1:${seq}`;

const makeTabState = (tabId: string, webContentsId: number): DesktopPreviewTabState => ({
  tabId,
  webContentsId,
  navStatus: { kind: "Success", url: "https://example.test/form", title: "Form" },
  canGoBack: false,
  canGoForward: false,
  zoomFactor: 1,
  pictureInPicture: false,
  colorScheme: "system",
  audioMuted: false,
  audible: false,
  controller: "agent",
  capturing: false,
  updatedAt: "2026-12-01T00:00:00.000Z",
});

function createTypingHarness() {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const sent: Array<{ readonly method: string; readonly params: Record<string, unknown> }> = [];
  let nextTab = 0;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `tab-${++nextTab}`,
    renderer: {
      open: ({ threadKey, tabId }) => {
        const runtimeId = runtimeTabIdFor(threadKey, tabId);
        if (!runtimeId) return false;
        const nextState = makeTabState(runtimeId, 42);
        tabs.set(runtimeId, nextState);
        queueMicrotask(() => {
          for (const listener of [...listeners]) listener(runtimeId, nextState);
        });
        return true;
      },
      close: () => true,
    },
    tabs: {
      observeSources: async () => null,
      cdp: async (id) =>
        tabs.has(id)
          ? {
              send: async (method, params) => {
                if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
                sent.push({ method, params });
                return {};
              },
              onEvent: () => () => undefined,
              onDetach: () => () => undefined,
              devtoolsOpen: () => false,
            }
          : null,
      state: (id) => tabs.get(id) ?? null,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
    },
  });

  return { ports, sent };
}

describe("Automation CJK and multi-byte typing", () => {
  it("admits Korean, Japanese, Chinese, mixed ASCII+CJK, and emoji verbatim via Input.insertText", async () => {
    const samples = [
      "안세영",
      "東京テスト",
      "東京こんにちは",
      "你好世界",
      "Hello 안세영 東京テスト 你好世界\nSecond line 🚀",
    ] as const;

    for (const text of samples) {
      const checked = checkCdpParams("Input.insertText", { text });
      assert.ok(!("kind" in checked), `Expected Input.insertText to accept ${text}`);
      assert.equal(checked.params["text"], text);
    }

    const { ports, sent } = createTypingHarness();
    const port = ports.portFor(THREAD);
    const opened = await port.openAgentTab({ requestId: reqId(1), url: "https://example.test/form" });
    assert.ok(!("kind" in opened), "openAgentTab must return an AgentTabRef");
    const ref: AgentTabRef = opened;

    const leaseResult = await port.cdp(ref);
    assert.ok(!("kind" in leaseResult), "cdp() must return a live lease");
    const lease: CdpLease = leaseResult;

    let seq = 10;
    for (const text of samples) {
      const callId = reqId(seq++);
      const response = await lease.send("Input.insertText", { text }, callId);
      assert.ok(!("kind" in response), `Input.insertText failed for ${text}`);
      assert.equal(response.receipt?.kind, "dispatched");
    }

    // Every CJK sample was sent as a single Input.insertText call, never split into per-char dispatchKeyEvent.
    const inputCalls = () => sent.filter((entry) => entry.method.startsWith("Input."));
    assert.deepEqual(
      inputCalls(),
      samples.map((text) => ({ method: "Input.insertText", params: { text } })),
    );
    assert.equal(
      inputCalls().some((entry) => entry.method === "Input.dispatchKeyEvent"),
      false,
    );

    // Replaying the same requestId with identical CJK text is idempotent; different text is refused.
    const replay = await lease.send("Input.insertText", { text: "안세영" }, reqId(10));
    assert.ok(!("kind" in replay) && replay.receipt?.kind === "dispatched");
    assert.equal(inputCalls().length, samples.length);

    const conflict = await lease.send("Input.insertText", { text: "김연아" }, reqId(10));
    assert.ok("kind" in conflict && conflict.reason === "request_id_reused");

    lease.end();
    port.dispose();
    ports.destroy();
  });

  it("supports Backspace and Enter via Input.dispatchKeyEvent alongside CJK Input.insertText", async () => {
    const { ports, sent } = createTypingHarness();
    const port = ports.portFor(THREAD);
    const opened = await port.openAgentTab({ requestId: reqId(1), url: "https://example.test/form" });
    assert.ok(!("kind" in opened));
    const leaseResult = await port.cdp(opened);
    assert.ok(!("kind" in leaseResult));
    const lease: CdpLease = leaseResult;

    const inserted = await lease.send("Input.insertText", { text: "안세영" }, reqId(2));
    assert.ok(!("kind" in inserted) && inserted.receipt?.kind === "dispatched");

    const backspace = await lease.send(
      "Input.dispatchKeyEvent",
      { type: "rawKeyDown", key: "Backspace", code: "Backspace", windowsVirtualKeyCode: 8, commands: ["deleteBackward"] },
      reqId(3),
    );
    assert.ok(!("kind" in backspace) && backspace.receipt?.kind === "dispatched");

    const enterDown = await lease.send(
      "Input.dispatchKeyEvent",
      { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" },
      reqId(4),
    );
    assert.ok(!("kind" in enterDown) && enterDown.receipt?.kind === "dispatched");

    const enterUp = await lease.send(
      "Input.dispatchKeyEvent",
      { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 },
      reqId(5),
    );
    assert.ok(!("kind" in enterUp) && enterUp.receipt?.kind === "dispatched");

    const inputCalls = sent.filter((entry) => entry.method.startsWith("Input."));
    assert.deepEqual(
      inputCalls.map((entry) => entry.method),
      ["Input.insertText", "Input.dispatchKeyEvent", "Input.dispatchKeyEvent", "Input.dispatchKeyEvent"],
    );
    assert.equal(inputCalls[0]?.params["text"], "안세영");
    assert.equal(inputCalls[1]?.params["key"], "Backspace");
    assert.equal(inputCalls[2]?.params["key"], "Enter");
    assert.equal(inputCalls[3]?.params["type"], "keyUp");

    lease.end();
    port.dispose();
    ports.destroy();
  });
});
