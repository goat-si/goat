// Security guards for LiveWebRedaction P0: non-eviction fail-closed under cap, degraded housekeeping with zero leak, waitInPage witness guard.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { newAutomationEpoch, type AgentTabRef } from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { createDeliverySessions, DEFAULT_DELIVERY_LIMITS } from "./DeliverySession.ts";
import { readyCdpStub } from "./testing/automationPorts.test.harness.ts";
import { finalizeObservation, observationSlots, type ObservationDraft, type ObservationMasking } from "./Observation.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-live:thread-p0";
let seq = 1;
const reqId = () => `${EPOCH}.host1:${seq++}`;
let nodeId = 100;

const draftPage = (threadId: string, tabId: string, url: string, texts: ReadonlyArray<string>): ObservationDraft => ({
  ref: { threadId, tabId, generation: 1 },
  surfaceGeneration: 1,
  url,
  title: "Public Storefront",
  frames: [{ frameId: "F0", parentFrameId: null, url }],
  elements: texts.map((text) => ({ frameId: "F0", backendNodeId: nodeId++, parentBackendNodeId: 1, role: "text", text })),
});

const observeWith = (all: ReturnType<typeof createDeliverySessions>, draft: ObservationDraft) => {
  const masking = all.masking(draft.ref.threadId);
  if ("kind" in masking) return masking;
  const observation = finalizeObservation(draft, masking as ObservationMasking);
  const delivery = all.admit(draft.ref.threadId, observationSlots(observation));
  return "kind" in delivery ? delivery : { ...observation, delivery };
};

test("Item 1 + C-Gate: credential cookies never silently evict under cap pressure and incomplete history fails closed", () => {
  const activeHttpOnly = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT, limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 1 } });
  const tabASess = "TabA_HttpOnly_9f8e7d6c5b4a";
  assert.equal(activeHttpOnly.remember(THREAD, [], [{ name: "sid", value: tabASess, httpOnly: true }]), true);
  assert.equal(activeHttpOnly.remember(THREAD, [], [{ name: "sid", value: "TabB_HttpOnly_1a2b3c4d5e6f", httpOnly: true }]), false);
  assert.equal((observeWith(activeHttpOnly, draftPage(THREAD, "tab-B", "https://b.example/", [tabASess])) as { reason?: string }).reason, "redaction_history_lost");

  const nonHttpOnly = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT, limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 1 } });
  assert.equal(nonHttpOnly.remember(THREAD, [], [{ name: "csrftoken", value: "CsrfActive_1234567890", httpOnly: false }]), true);
  assert.equal(nonHttpOnly.remember(THREAD, [], [{ name: "csrftoken", value: "CsrfRotated_0987654321", httpOnly: false }]), false);
  assert.equal(nonHttpOnly.isLost(THREAD), true);

  const satHist = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT, limits: { ...DEFAULT_DELIVERY_LIMITS, maxHistoryTokens: 3 } });
  assert.ok("delivery" in observeWith(satHist, draftPage(THREAD, "tab-1", "https://a.example/", ["one two three four Alpha123"])));
  assert.equal(satHist.remember(THREAD, [], [{ name: "session_id", value: "Alpha123Beta456", httpOnly: true }]), false);
  assert.equal((satHist.masking(THREAD) as { reason?: string }).reason, "redaction_history_lost");
});

test("Item 1: under redaction_history_lost, housekeeping ops succeed with zero leaked URL/title while observe and select_tab({url}) fail closed", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, next: DesktopPreviewTabState) => { states.set(id, next); for (const fn of [...subs]) fn(id, next); };
  let triggerOversizedCookie = false;
  const secretUrl = "https://bank.example.test/account?token=TOP_SECRET_QUERY_999";
  const secretTitle = "Account Balance TOP_SECRET_TITLE_888";

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-brick",
    renderer: {
      open: ({ threadKey, tabId }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          emit(runtimeTabId, {
            tabId: runtimeTabId, webContentsId: 701, navStatus: { kind: "Success", url: secretUrl, title: secretTitle },
            canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
            audioMuted: false, audible: false, controller: "agent", capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
          });
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => { subs.add(l); return () => subs.delete(l); },
      navigate: async () => undefined, goBack: async () => undefined, goForward: async () => undefined,
      observeSources: async () => ({
        title: secretTitle,
        frameTree: { frame: { id: "F1", url: secretUrl } },
        snapshot: { documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }], strings: [secretUrl, "F1"] },
        ax: [],
        cookies: triggerOversizedCookie ? [{ name: "sid", value: "x".repeat(20_000), httpOnly: true }] : [],
      }),
      cdp: async () => readyCdpStub(),
    },
  });

  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(), { op: "open", url: "https://bank.example.test/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const tabRef = opened.tabRef as AgentTabRef;
  triggerOversizedCookie = true;
  assert.deepEqual(await serveRequest(port, reqId(), { op: "observe", tabRef }, 60_000, () => 0), { kind: "refused", reason: "redaction_history_lost" });
  assert.deepEqual(await serveRequest(port, reqId(), { op: "select_tab", url: "TOP_SECRET_QUERY_999" }, 60_000, () => 0), { kind: "refused", reason: "redaction_history_lost" });

  for (const req of [{ op: "list_tabs" }, { op: "select_tab", tabId: tabRef.tabId }, { op: "status", tabRef }]) {
    const res = await serveRequest(port, reqId(), req, 60_000, () => 0);
    assert.equal(res.kind, "ok");
    const json = JSON.stringify(res);
    assert.ok(!json.includes("TOP_SECRET_QUERY_999") && !json.includes("TOP_SECRET_TITLE_888"), req.op);
  }
  assert.equal((await serveRequest(port, reqId(), { op: "emulate", tabRef, emulation: { reset: true } }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(), { op: "close", tabRef }, 60_000, () => 0)).kind, "ok");
  ports.destroy();
});

test("Item 2: waitInPage refuses credential cookie witness probes while allowing ambient locale/currency text", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const realSess = "sess_9f8e7d6c5b4a3210fedcba";
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-witness",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const next: DesktopPreviewTabState = {
            tabId: runtimeTabId, webContentsId: 702, navStatus: { kind: "Success", url, title: "Store" },
            canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
            audioMuted: false, audible: false, controller: "agent", capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
          };
          states.set(runtimeTabId, next);
          for (const fn of [...subs]) fn(runtimeTabId, next);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => { subs.add(l); return () => subs.delete(l); },
      navigate: async () => undefined, goBack: async () => undefined, goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => readyCdpStub(),
      readCookies: async () => [
        { name: "geo_city", value: "Chicago", httpOnly: false },
        { name: "currency", value: "SAR", httpOnly: false },
        { name: "session_id", value: realSess, httpOnly: true },
        { name: "k", value: "a9X!k2m", httpOnly: true },
        { name: "ui_prefs", value: "theme=dark&k=b7Q!m4p", httpOnly: false },
        { name: "otp", value: "4815", httpOnly: false },
      ],
      runInPage: async () => ({ value: { met: true, elapsedMs: 10 } }),
    },
  });
  const port = ports.portFor("env-live:thread-witness");
  const opened = await port.openAgentTab({ requestId: reqId(), url: "https://store.example.test/" });
  assert.ok(!("kind" in opened));
  const okCity = await port.waitInPage?.(opened, { text: "Chicago", timeoutMs: 500 });
  assert.equal(okCity && !("kind" in okCity) ? okCity.met : false, true);
  for (const probe of [realSess.slice(0, 12), "a9X!k2m", "b7Q!m4p", "4815"]) {
    const res: unknown = await port.waitInPage?.(opened, { text: probe, timeoutMs: 500 });
    assert.equal((res as { reason?: string } | null)?.reason, "redaction_refused", probe);
  }
  ports.destroy();
});
