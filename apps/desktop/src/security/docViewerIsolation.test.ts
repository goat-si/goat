// The document viewer's desktop isolation against fakes of Electron's session and web contents: the memory-only
// partition, refused permissions, the request filter, the <webview> gate, the guest guards, the per-document blocked
// count and the in-memory document route. (The real session is exercised by scripts/doc-viewer-isolation-probe.ts.)
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_PERMISSIONS_POLICY,
} from "@goat2/client/doc-viewer-sandbox";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { isBrowserPartition } from "../preview/BrowserSession.ts";
import {
  DOC_VIEWER_MAX_REFUSED_URLS,
  DOC_VIEWER_WEB_PREFERENCES,
  classifyDocViewerRequest,
  createDocViewerIsolation,
  type DocViewerContentsLike,
  type DocViewerSessionLike,
} from "./docViewerIsolation.ts";
import { DOC_VIEWER_CUSTOM_SCHEME, DOC_VIEWER_PARTITION } from "./docViewerScheme.ts";

type Listener = (...args: never[]) => void;
type RequestListener = Parameters<DocViewerSessionLike["webRequest"]["onBeforeRequest"]>[0];
type ProtocolHandler = (request: Request) => Response | Promise<Response>;

function fakeSession() {
  const events = new Map<string, Listener>();
  const state = {
    onBeforeRequest: undefined as RequestListener | undefined,
    protocol: new Map<string, ProtocolHandler>(),
    permissionRequest: undefined as ((contents: unknown, permission: string, callback: (granted: boolean) => void) => void) | undefined,
    permissionCheck: undefined as ((...args: unknown[]) => boolean) | undefined,
    devicePermission: undefined as ((...args: unknown[]) => boolean) | undefined,
    spellChecker: true,
    events,
  };
  const session: DocViewerSessionLike = {
    webRequest: { onBeforeRequest: (listener) => void (state.onBeforeRequest = listener) },
    protocol: { handle: (scheme, handler) => void state.protocol.set(scheme, handler) },
    setPermissionRequestHandler: (handler) => void (state.permissionRequest = handler),
    setPermissionCheckHandler: (handler) => void (state.permissionCheck = handler),
    setDevicePermissionHandler: (handler) => void (state.devicePermission = handler),
    setSpellCheckerEnabled: (enabled) => void (state.spellChecker = enabled),
    on: (event, listener) => events.set(event, listener),
  };
  return { session, state };
}

function fakeContents(id: number, extra: { session?: unknown; hostWebContents?: DocViewerContentsLike | null; url?: string } = {}) {
  const listeners = new Map<string, Listener[]>();
  const sent: Array<{ readonly channel: string; readonly payload: unknown }> = [];
  const calls = { webrtc: [] as string[], openHandler: undefined as undefined | ((d: { readonly url: string }) => { action: "deny" }) };
  let destroyed = false;
  const mainFrame = { main: true };
  const contents: DocViewerContentsLike & { emit(event: string, ...args: unknown[]): void; destroy(): void } = {
    id,
    session: extra.session,
    mainFrame,
    hostWebContents: extra.hostWebContents ?? null,
    isDestroyed: () => destroyed,
    getURL: () => extra.url ?? "",
    send: (channel, payload) => void sent.push({ channel, payload }),
    once: (event, listener) => {
      listeners.set(event, [...(listeners.get(event) ?? []), listener as Listener]);
    },
    on: (event, listener) => {
      listeners.set(event, [...(listeners.get(event) ?? []), listener]);
    },
    setWindowOpenHandler: (handler) => void (calls.openHandler = handler),
    setWebRTCIPHandlingPolicy: (policy) => void calls.webrtc.push(policy),
    emit(event, ...args) {
      for (const listener of listeners.get(event) ?? []) (listener as (...a: unknown[]) => void)(...args);
    },
    destroy() {
      destroyed = true;
      this.emit("destroyed");
    },
  };
  return { contents, sent, calls, mainFrame };
}

function setup() {
  const { session, state } = fakeSession();
  const partitions: string[] = [];
  const all = new Map<number, DocViewerContentsLike>();
  const logs: string[] = [];
  const timers: Array<() => void> = [];
  const cancelledTimers: number[] = [];
  let seq = 0;
  const pointerGuarded: number[] = [];
  const isolation = createDocViewerIsolation({
    schedule: (run) => {
      const idx = timers.push(run) - 1;
      return () => cancelledTimers.push(idx);
    },
    onGuest: (guest) => void pointerGuarded.push(guest.id),
    fromPartition: (partition) => {
      partitions.push(partition);
      return session;
    },
    fromId: (id) => all.get(id),
    log: (line) => logs.push(line),
    newId: () => (++seq).toString(16).padStart(32, "0"),
  });
  const owner = fakeContents(1);
  all.set(1, owner.contents);
  const guest = fakeContents(7, { session, hostWebContents: owner.contents });
  all.set(7, guest.contents);
  return { isolation, state, partitions, owner, guest, all, logs, session, timers, cancelledTimers, pointerGuarded };
}

function request(state: ReturnType<typeof fakeSession>["state"], url: string, resourceType: string, webContentsId?: number) {
  let response: { cancel?: boolean } | undefined;
  state.onBeforeRequest?.({ url, resourceType, ...(webContentsId === undefined ? {} : { webContentsId }) }, (r) => (response = r));
  return response?.cancel === true ? "cancel" : "allow";
}

function attached(env: ReturnType<typeof setup>) {
  const url = env.isolation.open(env.owner.contents, "<!doctype html><p>doc</p>");
  assert.ok(url);
  const prefs: Record<string, unknown> = { preload: "/evil.cjs", enableBlinkFeatures: "X", nodeIntegration: true };
  assert.equal(env.isolation.admit(1, prefs, { partition: DOC_VIEWER_PARTITION, src: url }), true);
  assert.equal(env.isolation.claim(1, env.guest.contents), true);
  env.guest.contents.emit("did-start-navigation", { url, isMainFrame: true });
  return { url, prefs };
}

describe("document viewer desktop isolation", () => {
  it("uses its own memory-only partition, shared with no browser partition", () => {
    const env = setup();
    assert.deepEqual(env.partitions, ["goat2-doc-viewer-isolated"]);
    assert.equal(DOC_VIEWER_PARTITION.startsWith("persist:"), false);
    assert.equal(isBrowserPartition(DOC_VIEWER_PARTITION), false);
    assert.deepEqual(DOC_VIEWER_CUSTOM_SCHEME.privileges, {
      standard: true,
      secure: true,
      supportFetchAPI: false,
      corsEnabled: false,
      stream: false,
      allowServiceWorkers: false,
      bypassCSP: false,
    });
  });

  it("refuses every permission, device, download and the spellchecker's dictionary fetch", () => {
    const { state } = setup();
    for (const permission of ["media", "geolocation", "notifications", "clipboard-read", "display-capture", "midi"]) {
      let granted: boolean | undefined;
      state.permissionRequest?.({}, permission, (value) => (granted = value));
      assert.equal(granted, false, permission);
    }
    assert.equal(state.permissionCheck?.({}, "media"), false);
    assert.equal(state.devicePermission?.({}), false);
    assert.equal(state.spellChecker, false);
    let prevented = 0;
    const event = { preventDefault: () => void (prevented += 1) };
    (state.events.get("will-download") as unknown as (e: typeof event) => void)(event);
    (state.events.get("select-hid-device") as unknown as (e: typeof event, d: unknown, cb: () => void) => void)(event, {}, () => undefined);
    (state.events.get("select-usb-device") as unknown as (e: typeof event, d: unknown, cb: () => void) => void)(event, {}, () => undefined);
    (state.events.get("select-serial-port") as unknown as (e: typeof event, p: unknown, c: unknown, cb: (id: string) => void) => void)(
      event,
      [],
      {},
      () => undefined,
    );
    assert.equal(prevented, 4);
  });

  it("lets through only the registered document and inline media", () => {
    const doc = "goat2-doc-viewer://doc/" + "a".repeat(32);
    assert.equal(classifyDocViewerRequest(doc, "mainFrame", doc), "allow");
    assert.equal(classifyDocViewerRequest("data:image/png;base64,AA==", "image", doc), "allow");
    assert.equal(classifyDocViewerRequest("blob:goat2-doc-viewer://doc/x", "media", doc), "allow");
    for (const [url, type] of [
      ["http://127.0.0.1:9/p.png", "image"],
      ["https://example.com/", "mainFrame"],
      ["ws://127.0.0.1:9/socket", "webSocket"],
      ["wss://example.com/socket", "webSocket"],
      ["http://127.0.0.1:9/fetch", "xhr"],
      ["http://127.0.0.1:9/beacon", "ping"],
      ["file:///etc/passwd", "mainFrame"],
      ["goat2://app/", "subFrame"],
      ["goat2-doc-viewer://doc/" + "b".repeat(32), "mainFrame"],
      [doc, "subFrame"],
      ["data:text/html,<p>x</p>", "subFrame"],
      ["data:text/javascript,1", "script"],
      ["blob:null/x", "xhr"],
    ] as const) {
      assert.equal(classifyDocViewerRequest(url, type, doc), "cancel", url + " " + type);
    }
    assert.equal(classifyDocViewerRequest(doc, "mainFrame", undefined), "cancel");
  });

  it("admits a <webview> only for a document this window registered and locks its preferences", () => {
    const env = setup();
    const url = env.isolation.open(env.owner.contents, "<p>x</p>");
    assert.ok(url);
    const other = fakeContents(2);
    env.all.set(2, other.contents);
    const foreign = env.isolation.open(other.contents, "<p>y</p>");
    assert.ok(foreign);
    assert.equal(env.isolation.admit(1, {}, { partition: "persist:goat2-browser", src: url }), false);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: foreign }), false);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: "goat2-doc-viewer://doc/" + "f".repeat(32) }), false);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: url, allowpopups: "" }), false);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: url, preload: "file:///evil.cjs" }), false);
    const prefs: Record<string, unknown> = { preload: "/evil.cjs", preloadURL: "file:///evil.cjs", enableBlinkFeatures: "X", nodeIntegration: true, webSecurity: false };
    assert.equal(env.isolation.admit(1, prefs, { partition: DOC_VIEWER_PARTITION, src: url }), true);
    assert.equal("preload" in prefs || "preloadURL" in prefs || "enableBlinkFeatures" in prefs, false);
    assert.deepEqual(prefs, { ...DOC_VIEWER_WEB_PREFERENCES });
    assert.equal(prefs.contextIsolation, true);
    assert.equal(prefs.nodeIntegration, false);
    assert.equal(prefs.sandbox, true);
    assert.equal(prefs.webSecurity, true);
    assert.equal(prefs.allowRunningInsecureContent, false);
    assert.equal(prefs.backgroundThrottling, true);
  });

  it("claims only guests of its own session and guards them", () => {
    const env = setup();
    const stranger = fakeContents(9, { session: {} });
    assert.equal(env.isolation.claim(1, stranger.contents), false);
    assert.deepEqual(env.pointerGuarded, []);
    const { url } = attached(env);
    assert.deepEqual(env.pointerGuarded, [7], "its presses are checked too (preview/backgroundPointerGuard.ts)");
    assert.deepEqual(env.guest.calls.webrtc, ["disable_non_proxied_udp"]);
    assert.deepEqual(env.guest.calls.openHandler?.({ url: "http://127.0.0.1:9/popup" }), { action: "deny" });
    let prevented = 0;
    env.guest.contents.emit("will-frame-navigate", { url, preventDefault: () => void (prevented += 1) });
    assert.equal(prevented, 0);
    env.guest.contents.emit("will-frame-navigate", { url: "http://127.0.0.1:9/navigate", preventDefault: () => void (prevented += 1) });
    env.guest.contents.emit("will-redirect", { url: "http://127.0.0.1:9/redirect", preventDefault: () => void (prevented += 1) });
    assert.equal(prevented, 2);
    assert.equal(env.isolation.blockedCount(url), 3);
  });


  it("binds each guest by the document its main frame loads, whatever order the webviews attach in", () => {
    const env = setup();
    const first = env.isolation.open(env.owner.contents, "<p>first</p>");
    const second = env.isolation.open(env.owner.contents, "<p>second</p>");
    assert.ok(first && second);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: first }), true);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: second }), true);
    // The second webview attaches first and loads its own document; the first never attaches.
    const late = fakeContents(11, { session: env.session, hostWebContents: env.owner.contents });
    env.all.set(11, late.contents);
    assert.equal(env.isolation.claim(1, late.contents), true);
    late.contents.emit("did-start-navigation", { url: second, isMainFrame: true });
    assert.equal(request(env.state, second, "mainFrame", 11), "allow");
    request(env.state, "http://127.0.0.1:9/p.png", "image", 11);
    assert.equal(env.isolation.blockedCount(second), 1);
    assert.equal(env.isolation.blockedCount(first), 0);
    // A guest already showing its document when claimed binds from its URL.
    const shown = fakeContents(12, { session: env.session, hostWebContents: env.owner.contents, url: first });
    env.all.set(12, shown.contents);
    env.isolation.claim(1, shown.contents);
    request(env.state, "https://example.com/x", "xhr", 12);
    assert.equal(env.isolation.blockedCount(first), 1);
  });

  it("never binds a guest to a document its window did not admit, and releases documents no guest loads", () => {
    const env = setup();
    const url = env.isolation.open(env.owner.contents, "<p>x</p>");
    assert.ok(url);
    const stray = fakeContents(13, { session: env.session, hostWebContents: env.owner.contents });
    env.all.set(13, stray.contents);
    env.isolation.claim(1, stray.contents);
    stray.contents.emit("did-start-navigation", { url, isMainFrame: true });
    assert.equal(request(env.state, url, "mainFrame", 13), "cancel");
    assert.equal(env.timers.length, 1);
    env.timers[0]?.();
    assert.equal(env.isolation.blockedCount(url), undefined);
    const kept = env.isolation.open(env.owner.contents, "<p>y</p>");
    assert.ok(kept);
    env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: kept });
    env.isolation.claim(1, env.guest.contents);
    env.guest.contents.emit("did-start-navigation", { url: kept, isMainFrame: true });
    env.timers[1]?.();
    assert.equal(env.isolation.blockedCount(kept), 0);
  });

  it("cancels every request but the document, counting each blocked URL once for its document", () => {
    const env = setup();
    const { url } = attached(env);
    assert.equal(request(env.state, url, "mainFrame", 7), "allow");
    assert.equal(request(env.state, "http://127.0.0.1:9/p.png", "image", 7), "cancel");
    assert.equal(request(env.state, "http://127.0.0.1:9/p.png", "image", 7), "cancel");
    assert.equal(request(env.state, "ws://127.0.0.1:9/socket", "webSocket", 7), "cancel");
    assert.equal(request(env.state, "https://example.com/", "other"), "cancel");
    assert.equal(env.isolation.blockedCount(url), 2);
    const last = env.owner.sent.at(-1);
    assert.deepEqual(last, {
      channel: IPC_CHANNELS.DOC_VIEWER_EVENT,
      payload: { url, message: { type: "goat.docViewer.blocked", count: 2, scripts: 0 } },
    });
  });

  it("binds a guest whose first request comes before did-attach-webview, only for its host's document", () => {
    const env = setup();
    const url = env.isolation.open(env.owner.contents, "<p>x</p>");
    assert.ok(url);
    assert.equal(env.isolation.admit(1, {}, { partition: DOC_VIEWER_PARTITION, src: url }), true);
    const intruder = fakeContents(8, { session: env.session, hostWebContents: fakeContents(5).contents });
    env.all.set(8, intruder.contents);
    assert.equal(request(env.state, url, "mainFrame", 8), "cancel");
    assert.equal(request(env.state, url, "mainFrame", 7), "allow");
  });

  it("adds the bootstrap's own count from the guest's main frame only, and forwards link opens", () => {
    const env = setup();
    const { url } = attached(env);
    request(env.state, "http://127.0.0.1:9/p.png", "image", 7);
    const line = (message: unknown) => "goat-doc-viewer:" + JSON.stringify(message);
    env.guest.contents.emit("console-message", { message: line({ type: "goat.docViewer.blocked", count: 3, scripts: 2 }), frame: {} });
    assert.equal(env.isolation.blockedCount(url), 1);
    env.guest.contents.emit("console-message", {
      message: "Refused to load " + line({ type: "goat.docViewer.blocked", count: 50, scripts: 0 }),
      frame: env.guest.mainFrame,
    });
    assert.equal(env.isolation.blockedCount(url), 1);
    env.guest.contents.emit("console-message", { message: line({ type: "goat.docViewer.blocked", count: 3, scripts: 2 }), frame: env.guest.mainFrame });
    assert.equal(env.isolation.blockedCount(url), 4);
    assert.deepEqual(env.owner.sent.at(-1)?.payload, { url, message: { type: "goat.docViewer.blocked", count: 4, scripts: 2 } });
    env.guest.contents.emit("console-message", {
      message: line({ type: "goat.docViewer.openLink", href: "https://example.com/a", metaKey: false, ctrlKey: true }),
      frame: env.guest.mainFrame,
    });
    assert.deepEqual(env.owner.sent.at(-1)?.payload, {
      url,
      message: { type: "goat.docViewer.openLink", href: "https://example.com/a", metaKey: false, ctrlKey: true },
    });
  });

  it("serves a registered document from memory under the viewer policy, and nothing else", async () => {
    const env = setup();
    const url = env.isolation.open(env.owner.contents, "<!doctype html><p>doc</p>");
    assert.ok(url);
    const handle = env.state.protocol.get("goat2-doc-viewer");
    assert.ok(handle);
    const ok = await handle(new Request(url));
    assert.equal(ok.status, 200);
    assert.equal(await ok.text(), "<!doctype html><p>doc</p>");
    assert.equal(ok.headers.get("content-security-policy"), DOC_VIEWER_HEADER_CSP);
    assert.match(DOC_VIEWER_HEADER_CSP, /; sandbox allow-scripts$/u);
    assert.equal(ok.headers.get("permissions-policy"), DOC_VIEWER_PERMISSIONS_POLICY);
    assert.equal(ok.headers.get("referrer-policy"), "no-referrer");
    assert.equal(ok.headers.get("cache-control"), "no-store");
    assert.equal((await handle(new Request("goat2-doc-viewer://doc/" + "e".repeat(32)))).status, 404);
    assert.equal((await handle(new Request(url, { method: "POST", body: "x" }))).status, 404);
  });

  it("frees documents on close by their owner, on guest or window destroy, and holds no more than the window cap", () => {
    const env = setup();
    const url = env.isolation.open(env.owner.contents, "<p>x</p>");
    assert.ok(url);
    env.isolation.close(2, url);
    assert.equal(env.isolation.blockedCount(url), 0);
    env.isolation.close(1, url);
    assert.equal(env.isolation.blockedCount(url), undefined);
    const { url: viewed } = attached(env);
    env.guest.contents.destroy();
    assert.equal(env.isolation.blockedCount(viewed), undefined);
    const kept = env.isolation.open(env.owner.contents, "<p>y</p>");
    assert.ok(kept);
    env.owner.contents.destroy();
    assert.equal(env.isolation.blockedCount(kept), undefined);
    const fresh = fakeContents(3);
    env.all.set(3, fresh.contents);
    const big = "x".repeat(60 * 1024 * 1024);
    const first = env.isolation.open(fresh.contents, big);
    const second = env.isolation.open(fresh.contents, big);
    const third = env.isolation.open(fresh.contents, big);
    assert.ok(first && second && third);
    assert.equal(env.isolation.blockedCount(first), undefined);
    assert.equal(env.isolation.blockedCount(second), 0);
    assert.equal(env.isolation.open(fresh.contents, "x".repeat(65 * 1024 * 1024)), null);
    assert.equal(env.isolation.open(fresh.contents, 42), null);
  });

  it("cancels expiry timers on close, bind, and eviction and bounds refused-URL tracking", () => {
    const env = setup();
    const closedUrl = env.isolation.open(env.owner.contents, "<p>close-me</p>");
    assert.ok(closedUrl);
    env.isolation.close(1, closedUrl);
    assert.deepEqual(env.cancelledTimers, [0]);

    const { url: boundUrl } = attached(env);
    assert.deepEqual(env.cancelledTimers, [0, 1], "binding a guest cancels the unclaimed expiry timer");

    for (let i = 0; i < DOC_VIEWER_MAX_REFUSED_URLS + 50; i += 1) {
      assert.equal(request(env.state, `https://tracker.example/pixel-${i}.png`, "image", 7), "cancel");
    }
    assert.equal(env.isolation.blockedCount(boundUrl), DOC_VIEWER_MAX_REFUSED_URLS);

    // Evicting an unclaimed large document cancels its expiry timer immediately.
    const fresh = fakeContents(4);
    env.all.set(4, fresh.contents);
    const big = "x".repeat(60 * 1024 * 1024);
    assert.ok(env.isolation.open(fresh.contents, big));
    assert.ok(env.isolation.open(fresh.contents, big));
    assert.ok(env.isolation.open(fresh.contents, big));
    assert.ok(env.cancelledTimers.includes(2), "evicted document expiry timer is cancelled");
  });
});
