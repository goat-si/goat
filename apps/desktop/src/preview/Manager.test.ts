// Ports of the slice-1 cases of GOAT v1 apps/desktop/src/preview/Manager.test.ts @ 916b5ccc1b2 (test names kept;
// line of each v1 case in brackets) on node:test with the fakes of test-fixtures/previewTestkit.ts. Cases for
// recording, screenshots, picture-in-picture, annotation and the server relay belong to later slices.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { HUMAN_INPUT_IDLE_MS, HUMAN_TYPING_IDLE_MS } from "./Input.ts";
import { createPreviewManager, type PreviewTabState } from "./Manager.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import type { DesktopPreviewDownloadRecord, KeybindingShortcut } from "./previewContracts.ts";
import {
  calls,
  flush,
  makeAttachingGuest,
  makeChangeSignal,
  makeFaviconWebContents,
  makeListenedWebContents,
  makeSourcePng,
  makeTestManager,
  makeTestPort,
  makeTestPreviewWebContents,
} from "../test-fixtures/previewTestkit.ts";

const shortcut = (key: string, modifiers: Partial<Omit<KeybindingShortcut, "key">> = {}): KeybindingShortcut => ({
  key,
  metaKey: false,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  modKey: false,
  ...modifiers,
});

const recordStates = (manager: ReturnType<typeof makeTestManager>["manager"], notify?: () => void) => {
  const states: PreviewTabState[] = [];
  manager.subscribeStateChanges((_tabId, state) => {
    states.push(state);
    notify?.();
  });
  return states;
};

describe("PreviewManager", () => {
  // The v1 matcher at 916b5ccc1b2, now in @goat2/client/keybinding-shortcut, forwards Ctrl+Alt+K
  // on Windows. The v1 row at :358 expected the opposite, so it is omitted here.
  for (const [platform, chord, eventKey, code, expected] of [
    ["linux", shortcut("[", { ctrlKey: true, altKey: true }), "[", "BracketLeft", false],
    ["win32", shortcut("8", { ctrlKey: true, altKey: true }), "[", "Digit8", false],
    ["linux", shortcut("`", { ctrlKey: true, altKey: true }), "Dead", "Backquote", false],
    ["darwin", shortcut("[", { ctrlKey: true, altKey: true }), "[", "BracketLeft", true],
    ["linux", shortcut("f7", { ctrlKey: true, altKey: true }), "F7", "F7", true],
  ] as const) {
    it(`handles ambiguous preview chords on ${platform}: ctrl+alt+${chord.key}`, async () => {
      const { manager, setFromId } = makeTestManager(platform);
      const preview = makeFaviconWebContents();
      const send = mock.fn();
      Object.assign(preview.webContents, { hostWebContents: { isDestroyed: () => false, send } });
      setFromId(() => preview.webContents);
      await manager.createTab("tab_alt_graph");
      await manager.registerWebview("tab_alt_graph", 42);
      manager.setForwardedShortcuts([{ command: "view.reopenClosed", shortcut: chord }]);
      const preventDefault = mock.fn();
      preview.listeners.get("before-input-event")!(
        { preventDefault } as never,
        { type: "keyDown", key: eventKey, code, meta: false, control: true, shift: false, alt: true } as never,
      );
      assert.equal(preventDefault.mock.callCount(), expected ? 1 : 0);
      assert.equal(send.mock.callCount(), expected ? 1 : 0);
    });
  }

  // v1 :402.
  it("keeps editing and forwarded shortcuts in whichever tab holds focus", async () => {
    const { manager, setFromId } = makeTestManager();
    const send = mock.fn();
    const focus = mock.fn();
    const host = { isDestroyed: () => false, send, focus };
    const older = makeFaviconWebContents({ id: 42, host });
    const newer = makeFaviconWebContents({ id: 43, host });
    setFromId(() => older.webContents);
    await manager.createTab("tab_older");
    await manager.registerWebview("tab_older", 42);
    setFromId(() => newer.webContents);
    await manager.createTab("tab_newer");
    await manager.registerWebview("tab_newer", 43);
    const reopen = shortcut("t", { shiftKey: true, modKey: true });
    manager.setForwardedShortcuts([{ command: "view.reopenClosed", shortcut: reopen }]);

    const beforeInput = older.listeners.get("before-input-event")!;
    const key = { type: "keyDown", meta: true, control: false, alt: false };
    beforeInput({ preventDefault: mock.fn() } as never, { ...key, key: "v", shift: false } as never);
    assert.deepEqual(calls(older.webContents.setIgnoreMenuShortcuts).at(-1), [false]);

    const preventDefault = mock.fn();
    beforeInput({ preventDefault } as never, { ...key, key: "T", shift: true } as never);
    assert.equal(preventDefault.mock.callCount(), 1);
    assert.deepEqual(calls(send), [["desktop:menu-action", "view.reopenClosed"]]);

    manager.setForwardedShortcuts([{ command: "preview.focusUrl", shortcut: shortcut("l", { modKey: true }) }]);
    beforeInput({ preventDefault } as never, { ...key, key: "l", shift: false } as never);
    assert.equal(focus.mock.callCount(), 1);
    assert.deepEqual(calls(send).at(-1), ["desktop:menu-action", "preview.focusUrl"]);
    manager.setForwardedShortcuts([{ command: "view.reopenClosed", shortcut: reopen }]);
    send.mock.resetCalls();
    Object.assign(newer.webContents, { focusedFrame: null });
    const agentInput = newer.listeners.get("before-input-event")!;
    const agentPreventDefault = mock.fn();
    agentInput({ preventDefault: agentPreventDefault } as never, { ...key, key: "v", shift: false } as never);
    assert.deepEqual(calls(newer.webContents.setIgnoreMenuShortcuts).at(-1), [true]);
    agentInput({ preventDefault: agentPreventDefault } as never, { ...key, key: "T", shift: true } as never);
    assert.equal(agentPreventDefault.mock.callCount(), 0);
    assert.equal(send.mock.callCount(), 0);
  });

  // GOAT 2: v1 pageFirstShortcuts (Manager.ts:149-154) and the page-unhandled path (:1346-1361).
  it("leaves page-first shortcuts to the page and forwards them only when it did not handle them", async () => {
    const { manager, setFromId } = makeTestManager();
    const send = mock.fn();
    const guest = makeListenedWebContents();
    Object.assign(guest.webContents, { hostWebContents: { isDestroyed: () => false, send, focus: mock.fn() } });
    setFromId(() => guest.webContents);
    await manager.createTab("tab_page_first");
    await manager.registerWebview("tab_page_first", 42);
    manager.setForwardedShortcuts([{ command: "preview.zoomIn", shortcut: shortcut("=", { modKey: true }) }]);
    const preventDefault = mock.fn();
    const keys = { key: "=", code: "Equal", meta: true, control: false, shift: false, alt: false };
    guest.listeners.get("before-input-event")!({ preventDefault } as never, { type: "keyDown", ...keys } as never);
    assert.equal(preventDefault.mock.callCount(), 0);
    assert.equal(send.mock.callCount(), 0);

    const unhandled = guest.ipcListeners.get("preview:page-unhandled-shortcut")!;
    const page = { key: "=", code: "Equal", ctrlKey: false, metaKey: true, altKey: false, shiftKey: false };
    // A subframe's report is ignored; the main frame's is forwarded.
    unhandled({ senderFrame: {} } as never, page as never);
    assert.equal(send.mock.callCount(), 0);
    unhandled({ senderFrame: guest.webContents.mainFrame } as never, page as never);
    assert.deepEqual(calls(send), [["desktop:menu-action", "preview.zoomIn"]]);
    unhandled({ senderFrame: guest.webContents.mainFrame } as never, { key: 1 } as never);
    assert.equal(send.mock.callCount(), 1);
  });

  // GOAT 2: v1 isPreviewRefreshShortcut branch (Manager.ts:1336-1344).
  it("reloads the guest on the platform refresh chord instead of the app", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    await manager.createTab("tab_refresh");
    await manager.registerWebview("tab_refresh", 42);
    const preventDefault = mock.fn();
    guest.listeners.get("before-input-event")!(
      { preventDefault } as never,
      { type: "keyDown", key: "r", meta: true, control: false, shift: false, alt: false } as never,
    );
    assert.equal(preventDefault.mock.callCount(), 1);
    assert.equal(guest.webContents.reload.mock.callCount(), 1);
  });

  // v1 :464 (listeners are plain functions here; a throwing one is logged).
  it("isolates failed state listeners and continues delivery", async () => {
    const { manager, logs } = makeTestManager();
    const delivered: Array<[string, PreviewTabState]> = [];
    manager.subscribeStateChanges(() => {
      throw new Error("renderer unavailable");
    });
    manager.subscribeStateChanges((tabId, state) => delivered.push([tabId, state]));

    const state = await manager.createTab("tab_listener_failure");

    assert.deepEqual(delivered, [["tab_listener_failure", state]]);
    assert.equal(logs.length, 1);
    assert.match(logs[0]!, /state-change.*tab_listener_failure.*renderer unavailable/u);
  });

  // v1 :530.
  it("queues navigation until the webview registers", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = Object.assign(makeTestPreviewWebContents(42), { getURL: () => "about:blank", getTitle: () => "" });
    setFromId(() => guest);

    await manager.navigate("tab_pending", "localhost:3200");
    assert.equal(guest.loadURL.mock.callCount(), 0);

    await manager.registerWebview("tab_pending", 42);
    await flush();

    assert.deepEqual(calls(guest.loadURL), [["http://localhost:3200/"]]);
  });

  // v1 :576 (v1 forced the attach with setColorScheme; registration attaches it on its own).
  it("detaches through the pinned debugger after the webview is destroyed", async () => {
    const { manager, setFromId } = makeTestManager();
    let destroyed = false;
    let attached = false;
    const debuggerOff = mock.fn();
    const debuggerDetach = mock.fn(() => {
      attached = false;
    });
    const wcDebugger = {
      isAttached: () => attached,
      attach: mock.fn(() => {
        attached = true;
      }),
      detach: debuggerDetach,
      sendCommand: mock.fn(async () => undefined),
      on: mock.fn(),
      off: debuggerOff,
    };
    const guest = Object.defineProperties(makeTestPreviewWebContents(42), {
      isDestroyed: { value: () => destroyed },
      debugger: {
        get: () => {
          if (destroyed) throw new Error("Object has been destroyed");
          return wcDebugger;
        },
      },
    });
    setFromId(() => guest);
    await manager.createTab("tab_pinned_debugger");
    await manager.registerWebview("tab_pinned_debugger", 42);
    await flush();
    assert.equal(attached, true);
    destroyed = true;

    await manager.navigate("tab_pinned_debugger", "https://example.com/");

    assert.ok(calls(debuggerOff).some(([event]) => event === "message"));
    assert.equal(debuggerDetach.mock.callCount(), 1);
  });

  // v1 :653.
  it("does not let destroyed-webview cleanup detach a same-id replacement", async () => {
    const { manager, setFromId } = makeTestManager();
    const previous = makeFaviconWebContents();
    const replacement = makeFaviconWebContents({ url: "https://example.com/" });
    let current: unknown = previous.webContents;
    let startReplacementRegistration: () => void = () => undefined;
    const replacementReady = new Promise<void>((resolve) => {
      startReplacementRegistration = resolve;
    });
    setFromId(() => current);
    await manager.createTab("tab_destroyed_replacement_race");
    await manager.registerWebview("tab_destroyed_replacement_race", 42);
    await flush();
    const replacementRegistration = replacementReady.then(() =>
      manager.registerWebview("tab_destroyed_replacement_race", 42),
    );
    previous.setDestroyed(true);
    previous.debuggerOff.mock.mockImplementationOnce(() => {
      current = replacement.webContents;
      startReplacementRegistration();
    });
    const states = recordStates(manager);

    await manager.navigate("tab_destroyed_replacement_race", "https://example.com/");
    await replacementRegistration;

    assert.ok(previous.off.mock.callCount() > 0);
    assert.equal(replacement.off.mock.callCount(), 0);
    assert.equal(states.at(-1)?.webContentsId, 42);
    assert.deepEqual(states.at(-1)?.navStatus, { kind: "Loading", url: "https://example.com/", title: "Preview" });
  });

  // v1 :697.
  it("shares an identical in-flight event and lets a changed event win", async () => {
    const { manager, setFromId } = makeTestManager();
    const changes = makeChangeSignal();
    let resolveFirst!: (response: Response) => void;
    const firstResponse = new Promise<Response>((resolve) => {
      resolveFirst = resolve;
    });
    const preview = makeFaviconWebContents({
      changes,
      fetch: (url) =>
        url.endsWith("first.png")
          ? firstResponse
          : Promise.resolve(new Response(new Uint8Array(makeSourcePng()), { headers: { "content-type": "image/png" } })),
    });
    setFromId(() => preview.webContents);
    const states = recordStates(manager, changes.notify);
    await manager.createTab("tab_favicon_latest");
    await manager.registerWebview("tab_favicon_latest", 42);

    const faviconUpdated = preview.listeners.get("page-favicon-updated")!;
    faviconUpdated({} as never, ["http://localhost:3200/first.png"] as never);
    faviconUpdated({} as never, ["http://localhost:3200/first.png"] as never);
    await changes.until(() => preview.fetch.mock.callCount() === 1);
    faviconUpdated({} as never, ["http://localhost:3200/second.png"] as never);
    await changes.until(() => states.at(-1)?.favicon !== undefined);
    resolveFirst(new Response(new Uint8Array(makeSourcePng()), { headers: { "content-type": "image/png" } }));
    await flush();

    assert.equal(preview.fetch.mock.callCount(), 2);
    assert.equal(states.filter((state) => state.favicon !== undefined).length, 1);
  });

  // v1 :746.
  it("does not publish a capture invalidated by navigation", async () => {
    const { manager, setFromId } = makeTestManager();
    const changes = makeChangeSignal();
    let resolveFetch!: (response: Response) => void;
    const preview = makeFaviconWebContents({
      changes,
      fetch: () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    });
    setFromId(() => preview.webContents);
    const states = recordStates(manager, changes.notify);
    await manager.createTab("tab_favicon_navigation");
    await manager.registerWebview("tab_favicon_navigation", 42);
    preview.listeners.get("page-favicon-updated")?.({} as never, ["http://localhost:3200/favicon.png"] as never);
    await changes.until(() => preview.fetch.mock.callCount() === 1);
    preview.listeners.get("did-start-navigation")?.({ isMainFrame: true, isSameDocument: false } as never);
    preview.setUrl("https://example.com/");
    resolveFetch(new Response(new Uint8Array(makeSourcePng()), { headers: { "content-type": "image/png" } }));
    await flush();

    assert.equal(states.some((state) => state.favicon !== undefined), false);
  });

  // v1 :790.
  it("ignores an old capture that completes after webview replacement", async () => {
    const { manager, setFromId } = makeTestManager();
    const changes = makeChangeSignal();
    let resolveFetch!: (response: Response) => void;
    const initial = makeFaviconWebContents({
      changes,
      id: 42,
      fetch: () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    });
    const replacement = makeFaviconWebContents({ changes, id: 43 });
    setFromId((id) => (id === 42 ? initial.webContents : id === 43 ? replacement.webContents : null));
    const states = recordStates(manager, changes.notify);
    await manager.createTab("tab_favicon_late_replace");
    await manager.registerWebview("tab_favicon_late_replace", 42);
    initial.listeners.get("page-favicon-updated")?.({} as never, ["http://localhost:3200/favicon.png"] as never);
    await changes.until(() => initial.fetch.mock.callCount() === 1);

    await manager.registerWebview("tab_favicon_late_replace", 43);
    resolveFetch(new Response(new Uint8Array(makeSourcePng()), { headers: { "content-type": "image/png" } }));
    await flush();

    assert.equal(states.at(-1)?.webContentsId, 43);
    assert.equal(states.some((state) => state.webContentsId === 43 && state.favicon !== undefined), false);
  });

  // v1 :838.
  it("treats a reused WebContents id as a new attachment", async () => {
    const { manager, setFromId } = makeTestManager();
    const changes = makeChangeSignal();
    const initial = makeFaviconWebContents({ changes, id: 42 });
    const replacement = makeFaviconWebContents({ changes, id: 42 });
    let active: unknown = initial.webContents;
    setFromId(() => active);
    const states = recordStates(manager, changes.notify);
    await manager.createTab("tab_favicon_reused_id");
    await manager.registerWebview("tab_favicon_reused_id", 42);
    initial.listeners.get("page-favicon-updated")?.({} as never, ["http://localhost:3200/favicon.png"] as never);
    await changes.until(() => states.at(-1)?.favicon !== undefined);

    active = replacement.webContents;
    await manager.registerWebview("tab_favicon_reused_id", 42);

    assert.equal(states.at(-1)?.favicon, undefined);
    assert.ok(initial.off.mock.callCount() > 0);
    assert.equal(replacement.listeners.has("page-favicon-updated"), true);
  });

  // v1 :871.
  it("reattaches a debugger that Chromium dropped on its own", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeAttachingGuest(48);
    setFromId(() => guest.wc);
    await manager.createTab("tab_detached");
    await manager.registerWebview("tab_detached", 48);
    await flush();
    assert.equal(guest.attach.mock.callCount(), 1);

    guest.chromiumDetach();
    await flush();
    assert.equal(guest.attach.mock.callCount(), 2);
    assert.equal(guest.detach.mock.callCount(), 0);
  });

  // v1 :919.
  it("skips a guest destroyed while another guest's session opens", async () => {
    const { manager } = makeTestManager();
    const slow = makeAttachingGuest(46);
    let releaseSlow = () => {};
    const slowCommand = new Promise<void>((resolve) => {
      releaseSlow = resolve;
    });
    slow.sendCommand.mock.mockImplementation(() => slowCommand);
    const queued = makeAttachingGuest(47);

    const slowPrepare = manager.prepareWebview(slow.wc as never);
    const queuedPrepare = manager.prepareWebview(queued.wc as never);
    queued.destroy();
    releaseSlow();

    await slowPrepare;
    await queuedPrepare;
    assert.equal(slow.attach.mock.callCount(), 1);
    assert.equal(queued.attach.mock.callCount(), 0);
  });

  const makeAudioWebContents = (id: number) => {
    const listeners = new Map<string, (...args: never[]) => void>();
    let audible = false;
    let audibleAfterFirstRead = false;
    let audibleReads = 0;
    const wc = Object.assign(makeTestPreviewWebContents(id), {
      isCurrentlyAudible: () => {
        audibleReads += 1;
        if (audibleAfterFirstRead && audibleReads > 1) return true;
        return audible;
      },
      on: mock.fn((event: string, listener: (...args: never[]) => void) => {
        listeners.set(event, listener);
      }),
      off: mock.fn((event: string) => {
        listeners.delete(event);
      }),
    });
    return {
      emitAudioState: (next: boolean) => {
        audible = next;
        listeners.get("audio-state-changed")?.({ audible: next } as never);
      },
      /** Simulate playback starting during attach before the tab owns the guest and can receive its events. */
      startPlayingAfterFirstRead: () => {
        audibleAfterFirstRead = true;
      },
      wc,
    };
  };

  // v1 :1002.
  it("reconciles audibility that changed while the guest attached", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeAudioWebContents(42);
    guest.startPlayingAfterFirstRead();
    setFromId(() => guest.wc);
    const states = recordStates(manager);
    await manager.createTab("tab_audio_window");
    await manager.registerWebview("tab_audio_window", 42);

    assert.equal(states.at(-1)?.audible, true);
  });

  it("keeps a downloading guest out of idle hibernation until the download finishes", async () => {
    const { manager, setFromId } = makeTestManager();
    const listened = makeListenedWebContents(42);
    const guest = listened.webContents;
    let willDownload: ((...args: never[]) => void) | undefined;
    let done: (() => void) | undefined;
    Object.assign(guest, {
      session: {
        on: mock.fn((event: string, listener: (...args: never[]) => void) => {
          if (event === "will-download") willDownload = listener;
        }),
        off: mock.fn(),
      },
    });
    setFromId(() => guest);
    await manager.createTab("tab_downloading");
    await manager.prepareWebview(guest as never);
    const states = recordStates(manager);
    const item = { once: mock.fn((event: string, listener: () => void) => { if (event === "done") done = listener; }) };
    willDownload!({} as never, item as never, guest as never);
    await manager.registerWebview("tab_downloading", 42);

    assert.equal(states.at(-1)?.downloading, true);
    assert.equal(await manager.reserveIdleTabClose("tab_downloading", 42, 1), null);
    await manager.navigate("tab_downloading", "https://example.test/next");
    assert.equal(states.at(-1)?.downloading, true);
    listened.listeners.get("did-stop-loading")?.({} as never);
    assert.notEqual(states.at(-1)?.navStatus.kind, "Loading");
    assert.equal(states.at(-1)?.downloading, true);
    assert.equal(await manager.reserveIdleTabClose("tab_downloading", 42, 1), null);
    done!();
    assert.equal(states.at(-1)?.downloading, false);
    assert.equal(await manager.reserveIdleTabClose("tab_downloading", 42, 1) !== null, true);
  });

  it("ignores downloads already cancelled by an earlier session will-download policy listener", async () => {
    const { manager, setFromId } = makeTestManager();
    const listened = makeListenedWebContents(45);
    const guest = listened.webContents;
    let willDownload: ((...args: never[]) => void) | undefined;
    Object.assign(guest, {
      session: {
        on: mock.fn((event: string, listener: (...args: never[]) => void) => {
          if (event === "will-download") willDownload = listener;
        }),
        off: mock.fn(),
      },
    });
    setFromId(() => guest);
    await manager.createTab("tab_cancelled_dl");
    await manager.prepareWebview(guest as never);
    await manager.registerWebview("tab_cancelled_dl", 45);
    const states = recordStates(manager);
    const cancelledItem = {
      getState: () => "cancelled",
      once: mock.fn(),
    };
    willDownload!({} as never, cancelledItem as never, guest as never);
    assert.equal(states.some((state) => state.downloading === true), false);
    assert.equal(cancelledItem.once.mock.callCount(), 0);
    assert.equal(await manager.reserveIdleTabClose("tab_cancelled_dl", 45, 1) !== null, true);
  });

  // v1 :1024.
  it("ignores audio state from a replaced guest", async () => {
    const { manager, setFromId } = makeTestManager();
    const first = makeAudioWebContents(42);
    setFromId(() => first.wc);
    const states = recordStates(manager);
    await manager.createTab("tab_audio_stale");
    await manager.registerWebview("tab_audio_stale", 42);

    const replacement = makeAudioWebContents(43);
    setFromId(() => replacement.wc);
    await manager.registerWebview("tab_audio_stale", 43);

    const publishedBefore = states.length;
    first.emitAudioState(true);

    assert.equal(states.length, publishedBefore);
    assert.equal(states.at(-1)?.audible, false);
  });

  // v1 :1055, without the picture-in-picture and recording halves (slice 2): the close is held on the guest's
  // debugger session instead of on a picture-in-picture state listener.
  it("blocks late webview starts during tab close", async () => {
    const { manager, setFromId } = makeTestManager();
    const firstWebContents = makeTestPreviewWebContents(42);
    let releaseBackground = () => {};
    firstWebContents.debugger.sendCommand.mock.mockImplementation(async (method: string) => {
      if (method === "Emulation.setDefaultBackgroundColorOverride")
        await new Promise<void>((resolve) => {
          releaseBackground = resolve;
        });
      return undefined;
    });
    const replacementWebContents = makeTestPreviewWebContents(43);
    setFromId((id) => (id === 42 ? firstWebContents : id === 43 ? replacementWebContents : null));

    await manager.createTab("tab_close_register_race");
    await manager.registerWebview("tab_close_register_race", 42);
    const closed = manager.closeTab("tab_close_register_race");
    const recreated = manager.createTab("tab_close_register_race");
    const registration = manager.registerWebview("tab_close_register_race", 43).then(
      () => undefined,
      (error: unknown) => error,
    );
    await flush();
    assert.equal(replacementWebContents.on.mock.callCount(), 0);
    await manager.closeTab("tab_close_register_race");
    releaseBackground();
    await closed;
    const recreatedState = await recreated;
    const registrationError = await registration;

    assert.ok(registrationError instanceof Error);
    assert.equal((registrationError as { _tag?: string })._tag, "PreviewTabNotFoundError");
    assert.equal((registrationError as { tabId?: string }).tabId, "tab_close_register_race");
    assert.equal(replacementWebContents.on.mock.callCount(), 0);
    assert.equal(replacementWebContents.off.mock.callCount(), 0);
    assert.equal(replacementWebContents.ipc.off.mock.callCount(), 0);
    assert.equal(recreatedState.webContentsId, null);
  });

  // GOAT 2: the generation guard (v1 tabLifecycleGenerations :344, :1621-1631) on its own.
  it("refuses a registration for a tab that was closed and created again", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeTestPreviewWebContents(42);
    setFromId(() => guest);
    const closedStates = recordStates(manager);
    await manager.createTab("tab_generation");
    await manager.registerWebview("tab_generation", 42);
    await manager.closeTab("tab_generation");
    assert.deepEqual(
      { webContentsId: closedStates.at(-1)?.webContentsId, navStatus: closedStates.at(-1)?.navStatus },
      { webContentsId: null, navStatus: { kind: "Idle" } },
    );
    await assert.rejects(manager.registerWebview("tab_generation", 42), { _tag: "PreviewTabNotFoundError" });
    await manager.createTab("tab_generation");
    await manager.registerWebview("tab_generation", 42);
    await assert.rejects(manager.goBack("missing"), { _tag: "PreviewTabNotFoundError" });
  });

  // v1 :1830, without the recording-controller sends (recording is slice 2).
  it("publishes human ownership only on transitions", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    await manager.createTab("tab_human");
    await manager.registerWebview("tab_human", 42);
    const controllers: string[] = [];
    manager.subscribeStateChanges((_tabId, state) => controllers.push(state.controller));
    const humanInput = guest.ipcListeners.get("preview:human-input")!;
    for (const press of [
      { kind: "pointer", x: 10, y: 20, button: 0 },
      { kind: "pointer", x: 30, y: 40, button: 0 },
      { kind: "key", key: "a", code: "KeyA" },
    ]) {
      humanInput({} as never, press as never);
    }
    assert.deepEqual(controllers, ["human"]);
    clock.advance(HUMAN_INPUT_IDLE_MS);
    assert.deepEqual(controllers, ["human"]);
    clock.advance(HUMAN_TYPING_IDLE_MS - HUMAN_INPUT_IDLE_MS);
    assert.deepEqual(controllers, ["human", "none"]);
  });

  // v1 :1886.
  it("keeps human ownership until the last input's idle deadline", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const contents = makeListenedWebContents(42);
    setFromId(() => contents.webContents);
    await manager.createTab("tab_idle");
    await manager.registerWebview("tab_idle", 42);
    const controllers: string[] = [];
    manager.subscribeStateChanges((_tabId, state) => controllers.push(state.controller));
    const humanInput = () => contents.ipcListeners.get("preview:human-input")!;
    const press = () => humanInput()({} as never, { kind: "key", key: "a", code: "KeyA" } as never);
    press();
    clock.advance(500);
    press();
    clock.advance(HUMAN_TYPING_IDLE_MS - 1);
    assert.deepEqual(controllers, ["human"]);
    clock.advance(1);
    assert.deepEqual(controllers, ["human", "none"]);

    press();
    clock.advance(500);
    const staleInput = humanInput();
    const replacement = makeListenedWebContents(43);
    Object.assign(contents.webContents, { isDestroyed: () => true });
    setFromId((id) => (id === 43 ? replacement.webContents : null));
    await manager.registerWebview("tab_idle", 43);
    assert.equal(controllers.at(-1), "none");
    const count = controllers.length;
    staleInput({} as never, { kind: "key", key: "b", code: "KeyB" } as never);
    clock.advance(HUMAN_TYPING_IDLE_MS);
    assert.equal(controllers.length, count);
  });

  it("focuses host window when forwarding preview.find from an unhandled guest shortcut", async () => {
    const { manager, setFromId } = makeTestManager();
    const send = mock.fn();
    const focus = mock.fn();
    const guest = makeListenedWebContents(42);
    Object.assign(guest.webContents, { hostWebContents: { isDestroyed: () => false, send, focus } });
    setFromId(() => guest.webContents);
    await manager.createTab("tab_find_focus");
    await manager.registerWebview("tab_find_focus", 42);
    manager.setForwardedShortcuts([{ command: "preview.find", shortcut: shortcut("f", { modKey: true }) }]);

    const preventDefault = mock.fn();
    guest.listeners.get("before-input-event")!(
      { preventDefault } as never,
      { type: "keyDown", key: "f", code: "KeyF", meta: true, control: false, shift: false, alt: false } as never,
    );
    assert.equal(preventDefault.mock.callCount(), 0);
    assert.equal(send.mock.callCount(), 0);

    const unhandled = guest.ipcListeners.get("preview:page-unhandled-shortcut")!;
    unhandled(
      { senderFrame: guest.webContents.mainFrame } as never,
      { key: "f", code: "KeyF", ctrlKey: false, metaKey: true, altKey: false, shiftKey: false } as never,
    );
    assert.equal(focus.mock.callCount(), 1);
    assert.deepEqual(calls(send), [["desktop:menu-action", "preview.find"]]);
  });

  it("runs findInPage/stopFindInPage, emits found-in-page results, and cleans up listeners on close", async () => {
    const { manager, setFromId } = makeTestManager();
    const findInPage = mock.fn(() => 1);
    const stopFindInPage = mock.fn();
    const guest = makeListenedWebContents(42);
    Object.assign(guest.webContents, { findInPage, stopFindInPage });
    setFromId((id) => (id === 42 ? guest.webContents : null));

    await manager.createTab("tab_find");
    await manager.registerWebview("tab_find", 42);

    const results: Array<{ tabId: string; activeMatchOrdinal: number; matches: number }> = [];
    const unsubscribe = manager.subscribeFindResults((event) => results.push(event));

    await manager.findInPage({ tabId: "tab_find", text: "needle", forward: true, newSession: true });
    await manager.findInPage({ tabId: "tab_find", text: "needle", forward: false, newSession: false });
    assert.deepEqual(calls(findInPage), [
      ["needle", { forward: true, findNext: true }],
      ["needle", { forward: false, findNext: false }],
    ]);

    const onFound = guest.listeners.get("found-in-page");
    assert.ok(onFound, "expected found-in-page listener on registered guest");
    onFound({} as never, { activeMatchOrdinal: 2, matches: 5 } as never);
    assert.deepEqual(results, [{ tabId: "tab_find", activeMatchOrdinal: 2, matches: 5 }]);

    await manager.stopFindInPage("tab_find");
    assert.deepEqual(calls(stopFindInPage), [["clearSelection"]]);

    await manager.closeTab("tab_find");
    assert.ok(
      calls(guest.webContents.off).some(([event]) => event === "found-in-page"),
      "closing the tab must detach found-in-page listener",
    );
    onFound({} as never, { activeMatchOrdinal: 3, matches: 5 } as never);
    assert.equal(results.length, 1);

    // Stopping find on a closed tab is a clean no-op.
    await manager.stopFindInPage("tab_find");
    unsubscribe();
  });

  it("a person's tab takes agent rules only while the agent holds it, and a popup the person had open never does", async () => {
    const kit = makeTestPort("darwin");
    const manager = createPreviewManager(kit.port, {
      browserPartitions: { partitionOf: () => "persist:goat2-browser", has: () => true },
      egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] },
    });
    const guest = makeListenedWebContents(601);
    const wc = guest.webContents as unknown as { getURL: () => string; getTitle: () => string };
    Object.assign(wc, { getURL: () => "https://shop.example/cart", getTitle: () => "Your cart" });
    const popupGuest = makeListenedWebContents(602);
    kit.setFromId((id) => ((id === 601 ? guest.webContents : id === 602 ? popupGuest.webContents : null) as never));
    const threadKey = "goat2-local:thr_claim";
    const runtime = runtimeTabIdFor(threadKey, "mine");
    assert.ok(runtime);
    await manager.createTab(runtime);
    await manager.registerWebview(runtime, 601);
    guest.listeners.get("did-navigate")?.();
    guest.listeners.get("did-stop-loading")?.();
    const port = manager.automation.portFor(threadKey);
    const id = (seq: number) => `${manager.automation.epoch}.host0123456789abcdef-1:${seq}`;
    const personRules = (label: string) => {
      assert.equal(manager.isAgentOrBackgroundWebContents(601), false, `${label}: downloads ask the person where to save`);
      assert.equal(manager.isAgentControlledWebContents(601), false, `${label}: permissions ask the person`);
      assert.equal(manager.agentDownloadThreadId(601), null, label);
    };
    const listed = await port.listTabs();
    assert.ok("tabs" in listed);
    assert.deepEqual([listed.tabs, listed.unclaimed], [[], [{ tabId: runtime, owner: "unclaimed", origin: "https://shop.example", title: "Your cart" }]]);
    personRules("listed");
    const claimed = await port.claimPersonTab?.(id(1), { tabId: runtime, mentioned: true });
    assert.ok(claimed && "tabRef" in claimed, JSON.stringify(claimed));
    assert.equal(manager.isAgentOrBackgroundWebContents(601), true);
    assert.equal(manager.isAgentControlledWebContents(601), true);
    assert.equal(manager.agentDownloadThreadId(601), "thr_claim");
    assert.equal(port.releaseClaimedTabs?.(id(1)), true);
    personRules("given back");
    assert.equal((await port.listTabs() as { unclaimed?: unknown[] }).unclaimed?.length, 1, "the tab is still open");
    await manager.destroy();
  });

  it("routes agent tab & agent popup downloads with thread attribution while preserving person tab dialog mode", async () => {
    const downloads: Array<DesktopPreviewDownloadRecord> = [];
    const kit = makeTestPort("darwin");
    const manager = createPreviewManager(kit.port, {
      downloads: () => downloads,
      egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] },
    });
    const agentGuest = makeListenedWebContents(501);
    let agentWindowOpenHandler: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
    Object.assign(agentGuest.webContents, {
      setWindowOpenHandler: (fn: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
        agentWindowOpenHandler = fn;
      },
    });
    const personGuest = makeListenedWebContents(502);
    const byId = new Map<number, unknown>([
      [501, agentGuest.webContents],
      [502, personGuest.webContents],
    ]);
    kit.setFromId((id) => (byId.get(id) as never) ?? null);

    // Open a person tab directly (not via AutomationPorts).
    await manager.createTab("tab_person");
    await manager.registerWebview("tab_person", 502);
    assert.equal(manager.isAgentOrBackgroundWebContents(502), false, "person tab keeps native Save dialog");
    assert.equal(manager.isAgentControlledWebContents(502), false, "person tab keeps browser permissions");
    assert.equal(manager.isAgentControlledWebContents(999), true, "unknown contents count as agent-controlled");
    assert.equal(manager.agentDownloadThreadId(502), null);

    // Open an agent tab through AutomationPorts and attach its guest.
    const threadKey = "goat2-local:thr_dl_handoff";
    const unsubscribeAgent = manager.subscribeAgentTabRequests((req) => {
      if (req.action === "open") {
        const rt = runtimeTabIdFor(req.threadKey, req.tabId);
        assert.ok(rt, "runtime tab id must resolve");
        void manager.createTab(rt).then(async () => {
          await manager.registerWebview(rt, 501);
          agentGuest.listeners.get("did-finish-load")?.();
        });
      }
    });
    const port = manager.automation.portFor(threadKey);
    const opened = await port.openAgentTab({
      requestId: `${manager.automation.epoch}.host0123456789abcdef-1:1`,
      url: "https://example.com/",
    });
    unsubscribeAgent();
    assert.ok(!("kind" in opened), `agent tab must open: ${JSON.stringify(opened)}`);
    assert.equal(manager.isAgentOrBackgroundWebContents(501), true, "agent tab auto-saves headlessly");
    assert.equal(manager.isAgentControlledWebContents(501), true);
    assert.equal(manager.isAgentControlledOrigin(null), true, "an unknown origin may be any tab's");
    assert.equal(manager.isAgentControlledOrigin("https://other.example"), false);
    assert.equal(manager.agentDownloadThreadId(501), "thr_dl_handoff");

    // Download attributed to the agent tab resolves waitForDownload with path, filename, and bytes.
    const startedAt = Date.now();
    downloads.push({
      id: "dl-agent-1",
      url: "https://example.com/files/report.csv",
      filename: "report.csv",
      mimeType: "text/csv",
      savePath: "/tmp/goat2-data/agent-downloads/t-thr_dl_handoff-000000000000/report.csv",
      totalBytes: 64,
      receivedBytes: 64,
      state: "completed",
      startedAt,
      completedAt: startedAt,
      webContentsId: 501,
    });
    const waited = await port.waitForDownload?.(opened, { filename: "report.csv", timeoutMs: 500 });
    assert.ok(waited && !("kind" in waited), `waitForDownload must succeed: ${JSON.stringify(waited)}`);
    assert.equal(waited.value.met, true);
    assert.equal(waited.value.download?.filename, "report.csv");
    assert.equal(waited.value.download?.bytes, 64);
    assert.equal(
      waited.value.download?.path,
      "/tmp/goat2-data/agent-downloads/t-thr_dl_handoff-000000000000/report.csv",
    );

    // Visible popup opened by the agent tab still auto-saves into the opener's thread bucket and
    // attributes its download to the opener tab even after the blank download popup auto-closes.
    const popupGuest = makeListenedWebContents(503);
    const popupWinListeners = new Map<string, (...args: unknown[]) => void>();
    const popupWindow = {
      isDestroyed: () => false,
      isVisible: () => true,
      close: () => {
        popupWinListeners.get("closed")?.();
      },
      on: (event: string, listener: (...args: unknown[]) => void) => popupWinListeners.set(event, listener),
      once: (event: string, listener: (...args: unknown[]) => void) => popupWinListeners.set(event, listener),
      off: (event: string) => popupWinListeners.delete(event),
      webContents: popupGuest.webContents,
    };
    byId.set(503, popupGuest.webContents);
    assert.ok(agentWindowOpenHandler, "TabLife must install setWindowOpenHandler on agent guest");
    const openDecision = agentWindowOpenHandler({
      url: "https://example.com/files/popup-export.csv",
      disposition: "new-window",
      frameName: "_blank",
      features: "width=400,height=300",
    } as Electron.HandlerDetails);
    assert.equal(openDecision.action, "allow");
    agentGuest.listeners.get("did-create-window")?.(popupWindow as never);
    assert.equal(manager.listPopups(opened.tabId).length, 1, "popup registered under agent opener");
    assert.equal(manager.isAgentOrBackgroundWebContents(503), true, "agent popup auto-saves headlessly");
    assert.equal(manager.isAgentControlledWebContents(503), true);
    assert.equal(manager.agentDownloadThreadId(503), "thr_dl_handoff");

    // Simulate a download started on the popup before the popup closes immediately.
    const popupDlStarted = Date.now();
    downloads.push({
      id: "dl-popup-1",
      url: "https://example.com/files/popup-export.csv",
      filename: "popup-export.csv",
      mimeType: "text/csv",
      savePath: "/tmp/goat2-data/agent-downloads/t-thr_dl_handoff-000000000000/popup-export.csv",
      totalBytes: 99,
      receivedBytes: 99,
      state: "completed",
      startedAt: popupDlStarted,
      completedAt: popupDlStarted,
      webContentsId: 503,
    });
    popupWindow.close();
    assert.equal(manager.listPopups(opened.tabId).length, 0, "download popup closed");
    const popupWaited = await port.waitForDownload?.(opened, { filename: "popup-export.csv", timeoutMs: 500 });
    assert.ok(popupWaited && !("kind" in popupWaited), `closed-popup download must still resolve: ${JSON.stringify(popupWaited)}`);
    assert.equal(popupWaited.value.met, true);
    assert.equal(popupWaited.value.download?.filename, "popup-export.csv");
    assert.equal(popupWaited.value.download?.bytes, 99);

    // Explicit human takeover immediately restores native Save dialog mode.
    const owners: string[] = [];
    port.subscribe((event) => { if (event.kind === "state" && event.ownerReport !== false) owners.push(event.controller); });
    await manager.setExplicitHumanTakeover(opened.tabId, true);
    assert.equal(manager.isAgentOrBackgroundWebContents(501), false, "human takeover restores Save dialog");
    assert.equal(manager.isAgentControlledWebContents(501), false, "human takeover restores browser permissions");
    assert.equal(manager.isAgentControlledWebContents(503), true, "a closed popup is unknown again");
    assert.equal(manager.isAgentControlledOrigin(null), false, "no tab is the agent's after a takeover");
    await manager.setExplicitHumanTakeover(opened.tabId, false);
    assert.equal(manager.isAgentOrBackgroundWebContents(501), true);
    assert.equal(manager.isAgentControlledWebContents(501), true);
    await flush();
    assert.deepEqual(owners, ["human", "agent"], "the host hears that the tab was handed back");

    // A page that goes away ends the hold as well, but nobody handed the tab back.
    await manager.setExplicitHumanTakeover(opened.tabId, true);
    byId.set(504, makeListenedWebContents(504).webContents);
    await manager.registerWebview(opened.tabId, 504);
    await flush();
    assert.ok(owners.length > 2 && !owners.slice(2).includes("agent"), owners.join());

    // Person tab remains dialog mode throughout.
    assert.equal(manager.isAgentOrBackgroundWebContents(502), false);
    assert.equal(manager.agentDownloadThreadId(502), null);
    port.dispose();
    await manager.destroy();
  });
});
