// Ports of GOAT v1 apps/desktop/src/preview/BrowserSession.test.ts:336-471 @ 916b5ccc1b2 (permission verdicts) on
// node:test, plus GOAT 2's non-modal per-origin permission dock bridge (3-way decisions, coalescing, lifecycle).
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it, mock } from "node:test";
import {
  createBrowserPermissionDockBridge,
  installBrowserPermissions,
  type BrowserPermissionRequest,
  type BrowserPermissionSettledEvent,
  type BrowserPermissionsPort,
  type PromptPermission,
} from "./BrowserPermissions.ts";

type RequestHandler = (wc: unknown, permission: string, callback: (granted: boolean) => void, details?: unknown) => void;
type CheckHandler = (wc: unknown, permission: string, origin?: string, details?: unknown) => boolean;

/** A prompt nobody answers: denies without remembering. */
const denyUntilDockAsks: PromptPermission = (_requester, _prompt, callback) => callback(undefined);

interface FakeRequester extends EventEmitter {
  id: number;
  destroyed: boolean;
  isDestroyed(): boolean;
}

const makeFakeRequester = (id = 101): FakeRequester => {
  const emitter = new EventEmitter() as FakeRequester;
  emitter.id = id;
  emitter.destroyed = false;
  emitter.isDestroyed = () => emitter.destroyed;
  return emitter;
};

const install = (
  promptPermission: PromptPermission = denyUntilDockAsks,
  platform: NodeJS.Platform = "linux",
  overrides: Partial<BrowserPermissionsPort> = {},
) => {
  let requestHandler: RequestHandler | undefined;
  let checkHandler: CheckHandler | undefined;
  const session = {
    setPermissionRequestHandler: (handler: RequestHandler) => {
      requestHandler = handler;
    },
    setPermissionCheckHandler: (handler: CheckHandler) => {
      checkHandler = handler;
    },
  };
  const port: BrowserPermissionsPort = {
    platform,
    promptPermission,
    getMediaAccessStatus: () => "granted",
    askForMediaAccess: async () => true,
    showMediaBlocked: async () => undefined,
    ...overrides,
  };
  const handle = installBrowserPermissions(session as never, port);
  assert.ok(requestHandler && checkHandler);
  const request = (permission: string, details: object = {}, wc: unknown = null) =>
    new Promise<boolean>((resolve) => requestHandler!(wc, permission, resolve, details));
  return { request, check: checkHandler, handle };
};

describe("browser permissions", () => {
  it("grants preview permissions through both the request and check handlers", async () => {
    const { request, check } = install();
    for (const permission of ["clipboard-sanitized-write", "fullscreen", "pointerLock", "loopback-network"]) {
      assert.equal(await request(permission), true, `request handler should allow ${permission}`);
      assert.equal(check(null, permission), true, `check handler should allow ${permission}`);
    }
    // `clipboard-write` is not a real Electron permission — the async write API
    // uses `clipboard-sanitized-write` — so the stale name must not be granted,
    // and unrelated permissions stay denied.
    for (const permission of ["clipboard-write", "notifications", "midi", "local-network", "local-network-access"]) {
      assert.equal(await request(permission), false, `request handler should deny ${permission}`);
      assert.equal(check(null, permission), false, `check handler should deny ${permission}`);
    }
  });

  // Electron's permission details name only the requesting page, never the address it wants to reach, so a
  // loopback page cannot be granted local network access without also opening the private LAN. Loopback
  // subresources of an agent tab are decided by the egress guard instead.
  it("keeps local network access denied even for loopback pages, since no destination can be checked", async () => {
    const { request, check } = install();
    for (const permission of ["local-network-access", "local-network"]) {
      for (const origin of ["http://127.0.0.1:5173", "http://localhost:5173", "http://[::1]:5173", "https://example.com"]) {
        assert.equal(await request(permission, { requestingUrl: `${origin}/`, isMainFrame: false }), false, `${permission} from ${origin}`);
        assert.equal(
          check(null, permission, origin, { requestingUrl: `${origin}/`, embeddingOrigin: "http://127.0.0.1:5173", isMainFrame: false }),
          false,
          `${permission} check from ${origin}`,
        );
      }
    }
  });

  it("denies every ask until the needs-you dock exists, and remembers none of them", async () => {
    const { request, check } = install();
    assert.equal(await request("geolocation", { requestingUrl: "https://maps.test/x" }), false);
    assert.equal(await request("clipboard-read", { requestingUrl: "https://docs.test/" }), false);
    assert.equal(await request("media", { securityOrigin: "https://meet.test", mediaTypes: ["audio", "video"] }), false);
    assert.equal(await request("openExternal", { externalURL: "mailto:someone@example.com" }), false);
    assert.equal(check(null, "geolocation", "https://maps.test"), false);
    assert.equal(check(null, "media", "https://meet.test", { mediaType: "audio" }), false);
  });

  // v1 :424-471, with an answering prompt standing in for the dock.
  for (const permission of ["clipboard-read", "geolocation"] as const) {
    it(`asks once per origin before granting ${permission}`, async () => {
      const prompt = mock.fn<PromptPermission>((_requester, value, callback) =>
        callback(!value.message.startsWith("https://blocked.test")),
      );
      const { request, check } = install(prompt);
      assert.equal(check(null, permission, "https://allowed.test"), false);
      assert.equal(await request(permission, { requestingUrl: "https://allowed.test/page" }), true);
      assert.equal(await request(permission, { requestingUrl: "https://allowed.test/other" }), true);
      assert.equal(check(null, permission, "https://allowed.test"), true);
      assert.equal(await request(permission, { requestingUrl: "https://blocked.test/" }), false);
      assert.equal(await request(permission, { requestingUrl: "https://blocked.test/again" }), false);
      assert.equal(check(null, permission, "https://blocked.test"), false);
      assert.equal(prompt.mock.callCount(), 2);
      // A frame URL such as about:srcdoc cannot establish its origin.
      assert.equal(await request(permission, { requestingUrl: "about:srcdoc" }), false);
    });
  }

  it("opens custom-scheme links externally only after the user confirms", async () => {
    const prompt = mock.fn<PromptPermission>((_requester, _value, callback) => callback(true));
    const { request } = install(prompt);
    assert.equal(await request("openExternal", { externalURL: "https://example.com/" }), false);
    assert.equal(await request("openExternal", { externalURL: "javascript:alert(1)" }), false);
    assert.equal(await request("openExternal", { externalURL: "goat2://app/thread" }), false);
    assert.equal(await request("openExternal", { externalURL: "goat2-dev://app/thread" }), false);
    assert.equal(
      await request("openExternal", {
        externalURL: `goat2-local-preview://${"a".repeat(48)}/index.html`,
      }),
      false,
    );
    assert.equal(prompt.mock.callCount(), 0);
    assert.equal(await request("openExternal", { externalURL: "mailto:someone@example.com" }), true);
    assert.equal(prompt.mock.calls[0]!.arguments[1].message, "Open this mailto link?");
    assert.equal(prompt.mock.calls[0]!.arguments[1].canRememberOrigin, false);
  });

  it("supports allow-once without remembering decisions for origin permissions and media", async () => {
    const prompt = mock.fn<PromptPermission>((_requester, _prompt, callback) => callback("allow-once"));
    const askForMediaAccess = mock.fn(async () => true);
    const { request, check } = install(prompt, "darwin", {
      getMediaAccessStatus: () => "not-determined",
      askForMediaAccess,
    });

    // Geolocation allow-once grants this request, keeps check=false, and prompts again next time.
    assert.equal(await request("geolocation", { requestingUrl: "https://once.test/a" }), true);
    assert.equal(check(null, "geolocation", "https://once.test"), false);
    assert.equal(await request("geolocation", { requestingUrl: "https://once.test/b" }), true);
    assert.equal(prompt.mock.callCount(), 2);

    // Media allow-once still runs macOS system media access and does not store in mediaDecisions.
    assert.equal(
      await request("media", { securityOrigin: "https://call.test", mediaTypes: ["audio"] }),
      true,
    );
    assert.equal(askForMediaAccess.mock.callCount(), 1);
    assert.equal(check(null, "media", "https://call.test", { mediaType: "audio" }), false);
    assert.equal(
      await request("media", { securityOrigin: "https://call.test", mediaTypes: ["audio"] }),
      true,
    );
    assert.equal(prompt.mock.callCount(), 4);
  });

  it("clears remembered per-origin decisions via clearOriginDecisions", async () => {
    const prompt = mock.fn<PromptPermission>((_requester, _prompt, callback) => callback("allow-origin"));
    const { request, check, handle } = install(prompt);
    assert.equal(await request("clipboard-read", { requestingUrl: "https://a.test/1" }), true);
    assert.equal(await request("clipboard-read", { requestingUrl: "https://b.test/1" }), true);
    assert.equal(await request("media", { securityOrigin: "https://a.test", mediaTypes: ["video"] }), true);
    assert.equal(check(null, "clipboard-read", "https://a.test"), true);
    assert.equal(check(null, "media", "https://a.test", { mediaType: "video" }), true);

    handle.clearOriginDecisions("https://a.test/subpath");
    assert.equal(check(null, "clipboard-read", "https://a.test"), false);
    assert.equal(check(null, "media", "https://a.test", { mediaType: "video" }), false);
    assert.equal(check(null, "clipboard-read", "https://b.test"), true);

    handle.clearOriginDecisions();
    assert.equal(check(null, "clipboard-read", "https://b.test"), false);
  });
});

describe("createBrowserPermissionDockBridge", () => {
  it("fails closed immediately when no dock listener is available", async () => {
    const requests: BrowserPermissionRequest[] = [];
    const bridge = createBrowserPermissionDockBridge({
      hasDockListener: () => false,
      onRequest: (req) => requests.push(req),
    });
    const { request } = install(bridge.promptPermission);
    assert.equal(await request("geolocation", { requestingUrl: "https://maps.test/" }), false);
    assert.equal(requests.length, 0);
    assert.equal(bridge.listPending().length, 0);
  });

  it("delivers 3-way decisions, normalizes allow-origin on openExternal, and settles idempotently", async () => {
    const requests: BrowserPermissionRequest[] = [];
    const settled: BrowserPermissionSettledEvent[] = [];
    let idSeq = 1;
    const bridge = createBrowserPermissionDockBridge({
      hasDockListener: () => true,
      onRequest: (req) => requests.push(req),
      onSettled: (ev) => settled.push(ev),
      randomId: () => `req-${idSeq++}`,
      now: () => 123456,
    });
    const { request, check } = install(bridge.promptPermission);

    const pendingGeo = request("geolocation", { requestingUrl: "https://geo.test/page" });
    assert.equal(requests.length, 1);
    assert.deepEqual(requests[0]?.choices, ["allow-once", "allow-origin", "block"]);
    assert.equal(requests[0]?.createdAt, 123456);
    assert.equal(bridge.listPending().length, 1);

    assert.equal(bridge.respond("req-1", "allow-origin"), true);
    assert.equal(bridge.respond("req-1", "block"), false);
    assert.equal(await pendingGeo, true);
    assert.equal(check(null, "geolocation", "https://geo.test"), true);
    assert.deepEqual(settled[0], { requestId: "req-1", reason: "allow-origin" });

    // openExternal has canRememberOrigin=false, so allow-origin normalizes to allow-once.
    const pendingExt = request("openExternal", {
      externalURL: "mailto:hi@example.com",
      requestingUrl: "https://mail.test/",
    });
    assert.equal(requests.length, 2);
    assert.deepEqual(requests[1]?.choices, ["allow-once", "block"]);
    assert.equal(bridge.respond("req-2", "allow-origin"), true);
    assert.equal(await pendingExt, true);
    assert.deepEqual(settled[1], { requestId: "req-2", reason: "allow-once" });

    // dismiss denies without remembering.
    const pendingClip = request("clipboard-read", { requestingUrl: "https://clip.test/" });
    assert.equal(bridge.respond("req-3", "dismiss"), true);
    assert.equal(await pendingClip, false);
    assert.equal(check(null, "clipboard-read", "https://clip.test"), false);
    assert.deepEqual(settled[2], { requestId: "req-3", reason: "dismiss" });
  });

  it("coalesces concurrent identical requests and enforces maxPending", async () => {
    const requests: BrowserPermissionRequest[] = [];
    let idSeq = 1;
    const bridge = createBrowserPermissionDockBridge({
      hasDockListener: () => true,
      onRequest: (req) => requests.push(req),
      randomId: () => `req-${idSeq++}`,
      maxPending: 2,
    });
    const { request } = install(bridge.promptPermission);

    // Two concurrent media requests for same origin/devices (different order) coalesce into one prompt.
    const m1 = request("media", { securityOrigin: "https://meet.test", mediaTypes: ["video", "audio"] });
    const m2 = request("media", { securityOrigin: "https://meet.test", mediaTypes: ["audio", "video"] });
    assert.equal(requests.length, 1);

    // Second distinct slot succeeds.
    const g1 = request("geolocation", { requestingUrl: "https://geo1.test/" });
    assert.equal(requests.length, 2);

    // Third distinct slot exceeds maxPending=2 and fails closed immediately.
    const g2 = await request("geolocation", { requestingUrl: "https://geo2.test/" });
    assert.equal(g2, false);
    assert.equal(requests.length, 2);

    bridge.respond("req-1", "allow-once");
    bridge.respond("req-2", "block");
    assert.deepEqual(await Promise.all([m1, m2, g1]), [true, true, false]);
  });

  it("cancels pending requests on requester destroy or cross-origin navigation and cleans up listeners", async () => {
    const settled: BrowserPermissionSettledEvent[] = [];
    let idSeq = 1;
    const bridge = createBrowserPermissionDockBridge({
      hasDockListener: () => true,
      onSettled: (ev) => settled.push(ev),
      randomId: () => `req-${idSeq++}`,
    });
    const { request } = install(bridge.promptPermission);

    // Same-origin navigation keeps request pending; cross-origin navigation cancels it.
    const wc1 = makeFakeRequester(11);
    const p1 = request("geolocation", { requestingUrl: "https://app.test/a" }, wc1);
    assert.equal(wc1.listenerCount("destroyed"), 1);
    assert.equal(wc1.listenerCount("did-navigate"), 1);

    wc1.emit("did-navigate", {}, "https://app.test/b");
    assert.equal(bridge.listPending().length, 1);

    wc1.emit("did-navigate", {}, "https://other.test/c");
    assert.equal(await p1, false);
    assert.equal(bridge.listPending().length, 0);
    assert.equal(wc1.listenerCount("destroyed"), 0);
    assert.equal(wc1.listenerCount("did-navigate"), 0);
    assert.deepEqual(settled[0], { requestId: "req-1", reason: "requester-closed" });

    // Destroyed requester cancels pending request and removes listeners.
    const wc2 = makeFakeRequester(22);
    const p2 = request("clipboard-read", { requestingUrl: "https://doc.test/" }, wc2);
    wc2.destroyed = true;
    wc2.emit("destroyed");
    assert.equal(await p2, false);
    assert.equal(wc2.listenerCount("did-navigate"), 0);
    assert.deepEqual(settled[1], { requestId: "req-2", reason: "requester-closed" });

    // Normal settle also removes requester listeners.
    const wc3 = makeFakeRequester(33);
    const p3 = request("clipboard-read", { requestingUrl: "https://ok.test/" }, wc3);
    bridge.respond("req-3", "allow-once");
    assert.equal(await p3, true);
    assert.equal(wc3.listenerCount("destroyed"), 0);
    assert.equal(wc3.listenerCount("did-navigate"), 0);
  });

  it("handles timeout and destroy cleanly", async () => {
    const settled: BrowserPermissionSettledEvent[] = [];
    const timers: Array<{ cb: () => void; cleared: boolean }> = [];
    let idSeq = 1;
    const bridge = createBrowserPermissionDockBridge({
      hasDockListener: () => true,
      onSettled: (ev) => settled.push(ev),
      randomId: () => `req-${idSeq++}`,
      timeoutMs: 500,
      setTimeout: (cb) => {
        const entry = { cb, cleared: false };
        timers.push(entry);
        return entry;
      },
      clearTimeout: (handle) => {
        (handle as { cleared: boolean }).cleared = true;
      },
    });
    const { request } = install(bridge.promptPermission);

    const p1 = request("geolocation", { requestingUrl: "https://timeout.test/" });
    assert.equal(timers.length, 1);
    timers[0]!.cb();
    assert.equal(await p1, false);
    assert.deepEqual(settled[0], { requestId: "req-1", reason: "timeout" });

    const p2 = request("clipboard-read", { requestingUrl: "https://quit.test/" });
    bridge.destroy();
    assert.equal(await p2, false);
    assert.equal(timers[1]!.cleared, true);
    assert.deepEqual(settled[1], { requestId: "req-2", reason: "destroyed" });

    // Further requests after destroy fail closed immediately.
    assert.equal(await request("geolocation", { requestingUrl: "https://after.test/" }), false);
  });

  it("isolates openExternal coalescing by origin, enforces maxPendingPerOrigin, and cancels pending without destroying bridge", async () => {
    const requests: BrowserPermissionRequest[] = [];
    const settled: BrowserPermissionSettledEvent[] = [];
    let idSeq = 1;
    let dockReady = true;
    const bridge = createBrowserPermissionDockBridge({
      hasDockListener: () => dockReady,
      onRequest: (req) => requests.push(req),
      onSettled: (ev) => settled.push(ev),
      randomId: () => `req-${idSeq++}`,
      maxPending: 10,
      maxPendingPerOrigin: 2,
    });
    const { request } = install(bridge.promptPermission);

    // Two distinct origins requesting the same external URL do NOT coalesce into one prompt.
    const extA = request("openExternal", {
      requestingUrl: "https://a.test/page",
      externalURL: "mailto:hi@example.com",
    });
    const extB = request("openExternal", {
      requestingUrl: "https://b.test/page",
      externalURL: "mailto:hi@example.com",
    });
    assert.equal(requests.length, 2);
    assert.equal(requests[0]?.origin, "https://a.test");
    assert.equal(requests[1]?.origin, "https://b.test");

    // Per-origin cap (maxPendingPerOrigin=2) prevents one origin from starving another.
    const extA2 = request("openExternal", {
      requestingUrl: "https://a.test/page",
      externalURL: "mailto:two@example.com",
    });
    assert.equal(requests.length, 3);
    const extA3 = await request("openExternal", {
      requestingUrl: "https://a.test/page",
      externalURL: "mailto:three@example.com",
    });
    assert.equal(extA3, false);
    assert.equal(requests.length, 3);

    // Another origin still has its own pending budget.
    const geoC = request("geolocation", { requestingUrl: "https://c.test/" });
    assert.equal(requests.length, 4);

    // When dock disconnects, cancelPending fails closed immediately without permanently destroying bridge.
    dockReady = false;
    bridge.cancelPending();
    assert.deepEqual(await Promise.all([extA, extB, extA2, geoC]), [false, false, false, false]);
    assert.equal(bridge.listPending().length, 0);
    assert.equal(settled.length, 4);
    assert.equal(await request("geolocation", { requestingUrl: "https://d.test/" }), false);

    // Re-attaching a dock listener allows subsequent prompts to proceed.
    dockReady = true;
    const pAfter = request("geolocation", { requestingUrl: "https://d.test/" });
    assert.equal(requests.length, 5);
    bridge.respond(requests[4]!.requestId, "allow-once");
    assert.equal(await pAfter, true);
  });
});

describe("agent-controlled browser permissions", () => {
  const AGENT_ID = 7;
  const PERSON_ID = 8;
  const denied = [
    "fullscreen", "automatic-fullscreen", "pointerLock", "keyboardLock", "clipboard-read", "clipboard-sanitized-write", "geolocation", "media", "openExternal",
  ] as const;
  const details = { requestingUrl: "https://a.test/page?secret=1", mediaTypes: ["audio"], externalURL: "mailto:a@b.test", isMainFrame: true };

  it("denies every guarded permission in both handlers without a prompt, whatever a person allowed", async () => {
    const prompt = mock.fn<PromptPermission>((_requester, _prompt, callback) => callback("allow-origin"));
    const { request, check } = install(prompt, "linux", { isAgentControlledWebContents: (id) => id === AGENT_ID });
    const person = makeFakeRequester(PERSON_ID);
    const agent = makeFakeRequester(AGENT_ID);
    assert.equal(await request("clipboard-read", details, person), true);
    assert.equal(check(person as never, "clipboard-read", "https://a.test"), true);
    // The person allows the origin everywhere in their own tab first; none of it reaches the agent's.
    for (const permission of ["geolocation", "media", "openExternal", "clipboard-sanitized-write"]) {
      assert.equal(await request(permission, details, person), true, permission);
    }
    assert.equal(check(person as never, "geolocation", "https://a.test"), true);
    assert.equal(check(person as never, "media", "https://a.test", { mediaType: "audio" }), true);
    const asked = prompt.mock.callCount();
    for (const permission of denied) {
      assert.equal(await request(permission, details, agent), false, permission);
      assert.equal(check(agent as never, permission, "https://a.test"), false, permission);
      assert.equal(await request(permission, details, null), false, permission);
      assert.equal(check(null, permission, "https://a.test"), false, permission);
    }
    assert.equal(check(agent as never, "media", "https://a.test", { mediaType: "audio" }), false);
    assert.equal(prompt.mock.callCount(), asked, "the agent's page never prompts the person");
    assert.equal(check(person as never, "geolocation", "https://a.test"), true, "the person keeps their grant");
  });

  it("judges a cross-origin subframe's check by the page that embeds it", () => {
    const { check } = install(denyUntilDockAsks, "linux", {
      isAgentControlledWebContents: () => false,
      isAgentControlledOrigin: (origin) => origin === null || origin === "https://agent.test",
    });
    const embeddedIn = (embeddingOrigin: string) => check(null, "clipboard-sanitized-write", "https://frame.test", { embeddingOrigin });
    assert.equal(embeddedIn("https://person.test/"), true, "a person's page keeps copying from its frames");
    assert.equal(embeddedIn("https://agent.test/"), false);
    assert.equal(embeddedIn("not an origin"), false);
    assert.equal(check(null, "clipboard-sanitized-write", "https://frame.test"), false, "no contents and no embedder");
    assert.equal(check(null, "fullscreen", "https://frame.test", { embeddingOrigin: "https://person.test/" }), false);
  });

  it("drops a location, capture or external-app answer that arrives after the agent took the tab", async () => {
    for (const permission of ["geolocation", "media", "openExternal"]) {
      let agentDrives = false;
      let answer: ((value: "allow-origin") => void) | undefined;
      const { request, check } = install((_requester, _prompt, callback) => { answer = callback; }, "linux", {
        isAgentControlledWebContents: () => agentDrives,
      });
      const tab = makeFakeRequester();
      const pending = request(permission, details, tab);
      agentDrives = true;
      answer?.("allow-origin");
      assert.equal(await pending, false, permission);
      agentDrives = false;
      assert.equal(check(tab as never, permission, "https://a.test", { mediaType: "audio" }), false, permission + " is not remembered");
    }
  });

  it("keeps a person's tab unchanged and follows takeover and hand-back", async () => {
    let agentDrives = false;
    const { request, check } = install(denyUntilDockAsks, "linux", { isAgentControlledWebContents: () => agentDrives });
    const tab = makeFakeRequester();
    for (const expected of [true, false, true]) {
      agentDrives = !expected;
      for (const permission of ["fullscreen", "pointerLock", "clipboard-sanitized-write"]) {
        assert.equal(await request(permission, details, tab), expected);
        assert.equal(check(tab as never, permission, "https://a.test"), expected);
      }
    }
    assert.equal(await request("keyboardLock", details, tab), false);
    assert.equal(await request("automatic-fullscreen", details, tab), false);
  });

  it("drops a clipboard answer that arrives after the agent took the tab", async () => {
    let agentDrives = false;
    let answer: ((value: "allow-origin") => void) | undefined;
    const prompt = mock.fn<PromptPermission>((_requester, _prompt, callback) => {
      answer = callback;
    });
    const { request, check } = install(prompt, "linux", { isAgentControlledWebContents: () => agentDrives });
    const tab = makeFakeRequester();
    const pending = request("clipboard-read", details, tab);
    agentDrives = true;
    answer?.("allow-origin");
    assert.equal(await pending, false);
    agentDrives = false;
    assert.equal(check(tab as never, "clipboard-read", "https://a.test"), false);
  });

  it("logs the permission and origin only, once per origin", async () => {
    const lines: string[] = [];
    const { request, check } = install(denyUntilDockAsks, "linux", {
      isAgentControlledWebContents: () => true,
      log: (line) => lines.push(line),
    });
    const tab = makeFakeRequester(AGENT_ID);
    await request("clipboard-read", details, tab);
    check(tab as never, "clipboard-read", "https://a.test/other?secret=2");
    assert.deepEqual(lines, ["browser_permission_denied_agent permission=clipboard-read origin=https://a.test"]);
  });
});
