// Port of GOAT v1 apps/desktop/src/preview/Manager.navigation.test.ts @ 916b5ccc1b2 (both cases) on node:test.
import assert from "node:assert/strict";
import * as NodeEvents from "node:events";
import { it, mock } from "node:test";
import { makeTestManager } from "../test-fixtures/previewTestkit.ts";

const makeContents = (id: number, loadURL: (url: string) => Promise<void>, extra: object = {}) => {
  const contents = Object.assign(new NodeEvents.EventEmitter(), {
    id,
    isDestroyed: () => false,
    getType: () => "webview",
    getURL: () => "about:blank",
    getTitle: () => "",
    isLoadingMainFrame: () => false,
    isDevToolsOpened: () => false,
    getZoomFactor: () => 1,
    setZoomFactor: mock.fn(),
    setAudioMuted: mock.fn(),
    isCurrentlyAudible: () => false,
    send: mock.fn(),
    setIgnoreMenuShortcuts: mock.fn(),
    setWindowOpenHandler: mock.fn(),
    isFocused: () => true,
    focusedFrame: {},
    ipc: new NodeEvents.EventEmitter(),
    session: Object.assign(new NodeEvents.EventEmitter(), { fetch: mock.fn() }),
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    debugger: Object.assign(new NodeEvents.EventEmitter(), {
      isAttached: () => false,
      attach: mock.fn(),
      sendCommand: mock.fn(),
    }),
    loadURL: mock.fn(loadURL),
    ...extra,
  });
  return contents;
};

it("accepts a redirect but rejects a load superseded by another navigate", async () => {
  const { manager, setFromId } = makeTestManager();
  const started = Promise.withResolvers<void>();
  let rejectFirst: (error: Error) => void = () => {};
  const aborted = () => Object.assign(new Error("ERR_ABORTED"), { errno: -3 });
  const contents: NodeEvents.EventEmitter = makeContents(42, (url: string) => {
    contents.emit("did-start-navigation", { isMainFrame: true, isSameDocument: false, url });
    if (url.endsWith("/first"))
      return new Promise<void>((_resolve, reject) => {
        rejectFirst = reject;
        contents.emit("did-redirect-navigation", {
          isMainFrame: true,
          isSameDocument: false,
          url: "https://example.com/first-redirect",
        });
        started.resolve();
      });
    if (url.endsWith("/redirect")) {
      contents.emit("will-navigate", { isMainFrame: true, isSameDocument: false, url: "https://example.com/target" });
      contents.emit("did-start-navigation", {
        isMainFrame: true,
        isSameDocument: false,
        url: "https://example.com/target",
      });
      return Promise.reject(aborted());
    }
    if (url.endsWith("/unload")) {
      contents.emit("did-redirect-navigation", { isMainFrame: true, isSameDocument: false });
      contents.emit("will-prevent-unload");
      return Promise.reject(aborted());
    }
    if (url.endsWith("/subframe")) {
      contents.emit("did-redirect-navigation", { isMainFrame: false, isSameDocument: false });
      return Promise.reject(aborted());
    }
    if (url.endsWith("/failed")) return Promise.reject(Object.assign(new Error("DNS"), { errno: -105 }));
    if (url.endsWith("/unexplained-abort")) return Promise.reject(aborted());
    if (url.endsWith("/blocked-redirect")) {
      const ev = {
        isMainFrame: true,
        isSameDocument: false,
        url: "http://169.254.169.254/latest/meta-data",
        defaultPrevented: false,
        preventDefault() {
          this.defaultPrevented = true;
        },
      };
      contents.once("will-redirect", (e: { preventDefault?: () => void }) => e.preventDefault?.());
      contents.emit("will-redirect", ev);
      return Promise.reject(aborted());
    }
    if (url.endsWith("/will-redirect")) {
      contents.emit("will-redirect", {
        isMainFrame: true,
        isSameDocument: false,
        url: "https://shoppinghow.kakao.com/top",
        defaultPrevented: false,
      });
      return Promise.reject(aborted());
    }
    if (url === "https://shoppinghow.kakao.com/") {
      contents.emit("did-start-navigation", {
        isMainFrame: true,
        isSameDocument: false,
        url: "https://shoppinghow.kakao.com/top",
      });
      return Promise.reject(aborted());
    }
    if (url.endsWith("/commit-then-redirect")) {
      contents.emit("did-navigate", {}, url, 200, "OK");
      return Promise.reject(Object.assign(new Error("ERR_ABORTED"), { code: "ERR_ABORTED" }));
    }
    rejectFirst(aborted());
    return Promise.resolve();
  });
  setFromId(() => contents);
  await manager.createTab("navigation-test");
  await manager.registerWebview("navigation-test", 42);
  const first = manager.navigate("navigation-test", "https://example.com/first").then(
    () => "success",
    () => "failure",
  );
  await started.promise;
  await manager.navigate("navigation-test", "https://example.com/second");
  assert.equal(await first, "failure");
  await manager.navigate("navigation-test", "https://example.com/redirect");
  // BR-N2: immediate server (`will-redirect`) and client-side (`location.replace("/top")` /
  // `did-start-navigation` #2 / post-commit redirect) same-tab redirects settle cleanly.
  await manager.navigate("navigation-test", "https://example.com/will-redirect");
  await manager.navigate("navigation-test", "https://shoppinghow.kakao.com");
  await manager.navigate("navigation-test", "https://example.com/commit-then-redirect");
  for (const name of ["unload", "subframe", "failed", "unexplained-abort", "blocked-redirect"]) {
    await assert.rejects(manager.navigate("navigation-test", `https://example.com/${name}`), {
      _tag: "PreviewOperationError",
      operation: "navigate.loadURL",
    });
  }
});

it("regression: a load the person stopped is not a failed navigation", async () => {
  const { manager, setFromId } = makeTestManager();
  const started = Promise.withResolvers<void>();
  let abortLoad: () => void = () => {};
  const contents = makeContents(
    43,
    // Electron rejects a stopped loadURL with ERR_ABORTED (-3).
    () =>
      new Promise<void>((_resolve, reject) => {
        abortLoad = () => reject(Object.assign(new Error("ERR_ABORTED"), { errno: -3 }));
        started.resolve();
      }),
    { stop: mock.fn(() => abortLoad()) },
  );
  setFromId(() => contents);
  await manager.createTab("stop-test");
  await manager.registerWebview("stop-test", 43);
  const load = manager.navigate("stop-test", "https://example.com/slow");
  await started.promise;

  await manager.stopLoading("stop-test");

  assert.equal((contents as unknown as { stop: ReturnType<typeof mock.fn> }).stop.mock.callCount(), 1);
  await load;
});
