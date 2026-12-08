// Unit tests for preview guest keyboard/IME input handling and menu-shortcut routing.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { dispatchGuestDirectInput, type DirectKeyWebContents } from "./GuestDirectKeyInput.ts";
import {
  AGENT_INPUT_ECHO_TTL_MS,
  AGENT_INPUT_RELEASE_GRACE_MS,
  agentInputOptionsForCdp,
  createGuestInput,
  HUMAN_INPUT_IDLE_MS,
  HUMAN_TYPING_IDLE_MS,
  isImeComposingInput,
} from "./Input.ts";
import {
  HUMAN_INPUT_CHANNEL,
  PAGE_UNHANDLED_SHORTCUT_CHANNEL,
} from "./GuestProtocol.ts";
import { createTabStore } from "./TabLife.ts";
import {
  calls,
  makeListenedWebContents,
  makeTestHostWebContents,
  makeTestPort,
} from "../test-fixtures/previewTestkit.ts";

const makeKeyInput = (over: Partial<Electron.Input> & { readonly keyCode?: number } = {}): Electron.Input =>
  ({
    type: "keyDown",
    key: "a",
    code: "KeyA",
    isAutoRepeat: false,
    isComposing: false,
    shift: false,
    control: false,
    alt: false,
    meta: false,
    location: 0,
    modifiers: [],
    ...over,
  }) as Electron.Input;

describe("isImeComposingInput", () => {
  it("detects composing flags, Process, Dead, and keyCode 229", () => {
    assert.equal(isImeComposingInput(makeKeyInput({ isComposing: true })), true);
    assert.equal(isImeComposingInput(makeKeyInput({ key: "Process" })), true);
    assert.equal(isImeComposingInput(makeKeyInput({ key: "Dead" })), true);
    assert.equal(isImeComposingInput(makeKeyInput({ keyCode: 229 })), true);
    assert.equal(isImeComposingInput(makeKeyInput({ key: "a", code: "KeyA" })), false);
    assert.equal(isImeComposingInput(makeKeyInput({ key: "v", code: "KeyV", meta: true })), false);
  });
});

describe("createGuestInput IME protection and shortcut caching", () => {
  it("never calls setIgnoreMenuShortcuts or forwards shortcuts during IME composition", () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    const input = createGuestInput({ port: kit.port, store });
    const host = makeTestHostWebContents();
    const guest = makeListenedWebContents(42);
    Object.assign(guest.webContents, { hostWebContents: host });
    kit.setFromId(() => guest.webContents);

    input.setForwardedShortcuts([
      {
        command: "view.reopenClosed",
        shortcut: { key: "t", metaKey: false, ctrlKey: false, shiftKey: true, altKey: false, modKey: true },
      },
    ]);

    const detach = input.attach("tab_ime", guest.webContents as unknown as Electron.WebContents);
    // Attach sets ignoreMenuShortcuts=true once.
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[true]]);
    guest.webContents.setIgnoreMenuShortcuts.mock.resetCalls();

    const beforeInput = guest.listeners.get("before-input-event");
    assert.ok(beforeInput, "before-input-event listener must be registered");

    const guardedComposingEvents: Electron.Input[] = [
      makeKeyInput({ key: "d", code: "KeyD", isComposing: true }),
      makeKeyInput({ key: "Process", code: "KeyK", isComposing: false }),
      makeKeyInput({ key: "s", code: "KeyS", isComposing: false, keyCode: 229 }),
      makeKeyInput({ key: "Dead", code: "Backquote", isComposing: false }),
    ];

    for (const keyEvent of guardedComposingEvents) {
      const preventDefault = mock.fn();
      beforeInput({ preventDefault } as never, keyEvent as never);
      assert.equal(preventDefault.mock.callCount(), 0);
    }

    assert.equal(guest.webContents.setIgnoreMenuShortcuts.mock.callCount(), 0);
    assert.equal(host.send.mock.callCount(), 0);
    assert.equal(guest.webContents.reload.mock.callCount(), 0);

    // Direct syncMenuShortcuts (used by popup windows) also skips unmodified IME composition events.
    for (const keyEvent of guardedComposingEvents) {
      input.syncMenuShortcuts(guest.webContents as unknown as Electron.WebContents, keyEvent);
    }
    assert.equal(guest.webContents.setIgnoreMenuShortcuts.mock.callCount(), 0);

    // Forwarded Cmd/Ctrl app shortcuts, preview Cmd+R refresh, and Cmd+V menu-shortcut sync survive Korean/CJK IME composition.
    const forwardedComposingEvents: Electron.Input[] = [
      makeKeyInput({ key: "T", code: "KeyT", meta: true, shift: true, isComposing: true }),
      makeKeyInput({ key: "Process", code: "KeyT", meta: true, shift: true, keyCode: 229 }),
    ];
    for (const keyEvent of forwardedComposingEvents) {
      const preventDefault = mock.fn();
      beforeInput({ preventDefault } as never, keyEvent as never);
      assert.equal(preventDefault.mock.callCount(), 1);
    }
    assert.equal(host.send.mock.callCount(), 2);

    const refreshPrevent = mock.fn();
    beforeInput(
      { preventDefault: refreshPrevent } as never,
      makeKeyInput({ key: "r", code: "KeyR", meta: true, isComposing: true }) as never,
    );
    assert.equal(refreshPrevent.mock.callCount(), 1);
    assert.equal(guest.webContents.reload.mock.callCount(), 1);

    input.syncMenuShortcuts(
      guest.webContents as unknown as Electron.WebContents,
      makeKeyInput({ key: "v", code: "KeyV", meta: true, isComposing: true }),
    );
    assert.equal(guest.webContents.setIgnoreMenuShortcuts.mock.callCount(), 1);

    detach();
  });

  it("caches setIgnoreMenuShortcuts per WebContents to avoid redundant native calls", () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    const input = createGuestInput({ port: kit.port, store });
    const guest = makeListenedWebContents(42);
    kit.setFromId(() => guest.webContents);

    const detach = input.attach("tab_cache", guest.webContents as unknown as Electron.WebContents);
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[true]]);
    guest.webContents.setIgnoreMenuShortcuts.mock.resetCalls();

    const beforeInput = guest.listeners.get("before-input-event");
    assert.ok(beforeInput);

    // Repeated ordinary typing keys do not invoke setIgnoreMenuShortcuts again.
    for (const key of ["h", "e", "l", "l", "o"]) {
      beforeInput({ preventDefault: mock.fn() } as never, makeKeyInput({ key, code: `Key${key.toUpperCase()}` }) as never);
    }
    assert.equal(guest.webContents.setIgnoreMenuShortcuts.mock.callCount(), 0);

    // Editing shortcut toggles false once; consecutive editing shortcuts do not re-call.
    beforeInput({ preventDefault: mock.fn() } as never, makeKeyInput({ key: "v", code: "KeyV", meta: true }) as never);
    beforeInput({ preventDefault: mock.fn() } as never, makeKeyInput({ key: "c", code: "KeyC", meta: true }) as never);
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[false]]);

    // Returning to a regular key toggles back to true once.
    beforeInput({ preventDefault: mock.fn() } as never, makeKeyInput({ key: "a", code: "KeyA" }) as never);
    beforeInput({ preventDefault: mock.fn() } as never, makeKeyInput({ key: "b", code: "KeyB" }) as never);
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[false], [true]]);

    // Blurring after an editing shortcut restores ignoreMenuShortcuts=true once.
    beforeInput({ preventDefault: mock.fn() } as never, makeKeyInput({ key: "v", code: "KeyV", meta: true }) as never);
    guest.webContents.setIgnoreMenuShortcuts.mock.resetCalls();
    const onBlur = guest.listeners.get("blur");
    assert.ok(onBlur, "blur listener must be registered");
    onBlur();
    onBlur();
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[true]]);

    detach();
    // Re-attaching after detach resets the cache and initializes ignoreMenuShortcuts=true again.
    guest.webContents.setIgnoreMenuShortcuts.mock.resetCalls();
    const detachAgain = input.attach("tab_cache", guest.webContents as unknown as Electron.WebContents);
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[true]]);
    detachAgain();
  });

  it("ignores IME composing payloads on unhandledShortcut and humanInput IPC channels", () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    store.set("tab_ipc", {
      tabId: "tab_ipc",
      webContentsId: 42,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Example" },
      canGoBack: false,
      canGoForward: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      capturing: false,
      updatedAt: store.nowIso(),
    });
    const input = createGuestInput({ port: kit.port, store });
    const host = makeTestHostWebContents();
    const guest = makeListenedWebContents(42);
    Object.assign(guest.webContents, { hostWebContents: host });
    kit.setFromId(() => guest.webContents);

    input.setForwardedShortcuts([
      {
        command: "preview.zoomIn",
        shortcut: { key: "=", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, modKey: true },
      },
    ]);

    const detach = input.attach("tab_ipc", guest.webContents as unknown as Electron.WebContents);

    const unhandled = guest.ipcListeners.get(PAGE_UNHANDLED_SHORTCUT_CHANNEL);
    assert.ok(unhandled);
    const sender = { senderFrame: guest.webContents.mainFrame };
    for (const badPayload of [
      { key: "Process", code: "Equal", ctrlKey: false, metaKey: true, altKey: false, shiftKey: false },
      { key: "Dead", code: "Equal", ctrlKey: false, metaKey: true, altKey: false, shiftKey: false },
      { key: "=", code: "Equal", ctrlKey: false, metaKey: true, altKey: false, shiftKey: false, isComposing: true },
      { key: "=", code: "Equal", ctrlKey: false, metaKey: true, altKey: false, shiftKey: false, keyCode: 229 },
    ]) {
      unhandled(sender as never, badPayload as never);
    }
    assert.equal(host.send.mock.callCount(), 0);

    // Non-composing page-first shortcut still forwards cleanly.
    unhandled(sender as never, {
      key: "=",
      code: "Equal",
      ctrlKey: false,
      metaKey: true,
      altKey: false,
      shiftKey: false,
    } as never);
    assert.deepEqual(calls(host.send), [["desktop:menu-action", "preview.zoomIn"]]);

    // Composing payloads on HUMAN_INPUT_CHANNEL do not flip controller to "human".
    const humanInput = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
    assert.ok(humanInput);
    const controllers: string[] = [];
    store.subscribe((_tabId, state) => controllers.push(state.controller));

    humanInput({} as never, { kind: "key", key: "Process", code: "KeyD" } as never);
    humanInput({} as never, { kind: "key", key: "Dead", code: "Backquote" } as never);
    humanInput({} as never, { kind: "key", key: "a", code: "KeyA", isComposing: true } as never);
    humanInput({} as never, { kind: "key", key: "a", code: "KeyA", keyCode: 229 } as never);
    assert.deepEqual(controllers, []);

    // Explicit composition keepalive signals keep controller="human" across long (3000ms)
    // CJK compositions without re-emitting redundant state changes once already "human".
    humanInput({} as never, { kind: "composition" } as never);
    assert.deepEqual(controllers, ["human"]);
    kit.clock.advance(500);
    humanInput({} as never, { kind: "composition" } as never);
    kit.clock.advance(1_000);
    assert.equal(store.get().get("tab_ipc")?.controller, "human");
    assert.deepEqual(controllers, ["human"]);
    kit.clock.advance(HUMAN_TYPING_IDLE_MS);
    assert.equal(store.get().get("tab_ipc")?.controller, "none");
    assert.deepEqual(controllers, ["human", "none"]);

    // Non-composing key signal cleanly transitions ownership to "human" and times out to "none" after 3000ms typing idle.
    controllers.length = 0;
    humanInput({} as never, { kind: "key", key: "a", code: "KeyA" } as never);
    assert.deepEqual(controllers, ["human"]);
    kit.clock.advance(HUMAN_INPUT_IDLE_MS);
    assert.equal(store.get().get("tab_ipc")?.controller, "human");
    kit.clock.advance(HUMAN_TYPING_IDLE_MS - HUMAN_INPUT_IDLE_MS);
    assert.deepEqual(controllers, ["human", "none"]);

    detach();
  });

  it("absorbs noted remote CDP pointer/key echoes while letting real local input flip controller to human", () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    store.set("tab_remote_echo", {
      tabId: "tab_remote_echo",
      webContentsId: 42,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Example" },
      canGoBack: false,
      canGoForward: false,
      zoomFactor: 1.25,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      capturing: false,
      updatedAt: store.nowIso(),
    });
    const input = createGuestInput({ port: kit.port, store });
    const guest = makeListenedWebContents(42);
    guest.webContents.getZoomFactor = mock.fn(() => 1.25);
    kit.setFromId(() => guest.webContents);

    const detach = input.attach("tab_remote_echo", guest.webContents as unknown as Electron.WebContents);
    const humanInput = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
    assert.ok(humanInput);
    const controllers: string[] = [];
    store.subscribe((_tabId, state) => controllers.push(state.controller));

    // Matching remote pointer echo (even arriving 40ms later or zoom-scaled) does NOT flip controller.
    const settlePointer = input.noteRemoteInput("tab_remote_echo", { kind: "pointer", x: 250, y: 125, button: 0 });
    // P2-1: Even if the guest takes >300ms to process a heavy click before session.send settles,
    // the in-flight echo stays valid until settled + 250ms post-settle TTL.
    kit.clock.advance(400);
    settlePointer(true);
    kit.clock.advance(40);
    humanInput({} as never, { kind: "pointer", x: 200, y: 100, button: 0 } as never);
    assert.deepEqual(controllers, []);

    // Matching remote key echo is consumed once; a subsequent real local keypress flips controller.
    const settleKey = input.noteRemoteInput("tab_remote_echo", { kind: "key", key: "Enter", code: "Enter" });
    settleKey(true);
    kit.clock.advance(20);
    humanInput({} as never, { kind: "key", key: "Enter", code: "Enter" } as never);
    assert.deepEqual(controllers, []);

    // Failed CDP dispatch (`settle(false)`) removes the pending echo immediately so local input is never swallowed.
    const settleFailed = input.noteRemoteInput("tab_remote_echo", { kind: "pointer", x: 150, y: 150, button: 0 });
    settleFailed(false);
    humanInput({} as never, { kind: "pointer", x: 150, y: 150, button: 0 } as never);
    assert.deepEqual(controllers, ["human"]);
    kit.clock.advance(750);
    assert.deepEqual(controllers, ["human", "none"]);

    // Non-matching local click (different coords) immediately flips controller to "human" even while remote is in flight.
    controllers.length = 0;
    const settleInFlight = input.noteRemoteInput("tab_remote_echo", { kind: "pointer", x: 100, y: 100, button: 0 });
    humanInput({} as never, { kind: "pointer", x: 400, y: 400, button: 0 } as never);
    settleInFlight(true);
    assert.deepEqual(controllers, ["human"]);
    kit.clock.advance(750);
    assert.deepEqual(controllers, ["human", "none"]);

    // Expired remote echo (>250ms post-settle TTL) does NOT swallow a later local click at the same spot.
    controllers.length = 0;
    const settleExpired = input.noteRemoteInput("tab_remote_echo", { kind: "pointer", x: 100, y: 100, button: 0 });
    settleExpired(true);
    kit.clock.advance(260);
    humanInput({} as never, { kind: "pointer", x: 100, y: 100, button: 0 } as never);
    assert.deepEqual(controllers, ["human"]);

    detach();
  });

  it("BD-208: withAgentInputInjection suppresses in-flight & post-release HUMAN_INPUT_CHANNEL echoes and shortcuts without swallowing real human input", async () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    store.set("tab_agent", {
      tabId: "tab_agent",
      webContentsId: 42,
      navStatus: { kind: "Success", url: "https://www.naver.com/", title: "NAVER" },
      canGoBack: false,
      canGoForward: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      capturing: false,
      updatedAt: store.nowIso(),
    });
    const input = createGuestInput({ port: kit.port, store });
    const host = makeTestHostWebContents();
    const guest = makeListenedWebContents(42);
    Object.assign(guest.webContents, { hostWebContents: host });
    kit.setFromId(() => guest.webContents);

    const detach = input.attach("tab_agent", guest.webContents as unknown as Electron.WebContents);
    const humanInput = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
    const beforeInput = guest.listeners.get("before-input-event");
    assert.ok(humanInput);
    assert.ok(beforeInput);

    const controllers: string[] = [];
    store.subscribe((_tabId, state) => controllers.push(state.controller));

    // 1. In-flight CDP pointer click firing trusted pointerdown + refresh chord during agent injection is suppressed.
    await input.withAgentInputInjection(
      "tab_agent",
      async () => {
        assert.equal(input.isAgentInjectingInput("tab_agent"), true);
        humanInput({} as never, { kind: "pointer", x: 120, y: 60, button: 0 } as never);
        const preventDefault = mock.fn();
        beforeInput({ preventDefault } as never, makeKeyInput({ key: "r", code: "KeyR", meta: true }) as never);
        assert.equal(preventDefault.mock.callCount(), 0, "agent key must bypass before-input-event shortcut interception");
      },
      { kind: "pointer", echo: { kind: "pointer", x: 120, y: 60, button: 0 } },
    );
    assert.equal(input.isAgentInjectingInput("tab_agent"), false);
    assert.deepEqual(controllers, []);

    // 2. Async IPC echo arriving 20ms after CDP send resolves (inside 150ms grace window) is ALSO suppressed.
    kit.clock.advance(20);
    humanInput({} as never, { kind: "pointer", x: 120, y: 60, button: 0 } as never);
    assert.deepEqual(controllers, []);

    // 3. After grace window expires (>150ms), a single pointer click flips controller to "human" and marks incidental.
    kit.clock.advance(AGENT_INPUT_RELEASE_GRACE_MS);
    humanInput({} as never, { kind: "pointer", x: 300, y: 200, button: 0 } as never);
    assert.deepEqual(controllers, ["human"]);
    assert.equal(input.isIncidentalHumanInput("tab_agent"), true);

    // Follow-up keyboard input during the episode extends idle to 3000ms (HUMAN_TYPING_IDLE_MS)
    // while preserving collaborative auto-resume (no forced hand-back unless explicit Take over is invoked).
    humanInput({} as never, { kind: "key", key: "p", code: "KeyP" } as never);
    assert.equal(input.isIncidentalHumanInput("tab_agent"), true);

    // Still human after 750ms; returns to "none" after 3000ms typing idle.
    kit.clock.advance(HUMAN_INPUT_IDLE_MS);
    assert.equal(store.get().get("tab_agent")?.controller, "human");
    kit.clock.advance(HUMAN_TYPING_IDLE_MS - HUMAN_INPUT_IDLE_MS);
    assert.deepEqual(controllers, ["human", "none"]);
    assert.equal(input.isIncidentalHumanInput("tab_agent"), false);

    // 4. Failed agent injection does NOT open a grace window.
    controllers.length = 0;
    await assert.rejects(
      input.withAgentInputInjection(
        "tab_agent",
        async () => {
          throw new Error("cdp failed");
        },
        { kind: "pointer", echo: { kind: "pointer", x: 50, y: 50, button: 0 } },
      ),
    );
    humanInput({} as never, { kind: "pointer", x: 50, y: 50, button: 0 } as never);
    assert.deepEqual(controllers, ["human"]);

    // 5. Explicit Take over immediately marks controller="human", clears incidental flag, and stays sticky
    // indefinitely until explicitly released via setExplicitHumanTakeover(tabId, false).
    input.setExplicitHumanTakeover("tab_agent", true);
    assert.equal(input.isIncidentalHumanInput("tab_agent"), false);
    assert.equal(input.isExplicitHumanTakeover("tab_agent"), true);
    kit.clock.advance(HUMAN_TYPING_IDLE_MS * 3);
    assert.equal(store.get().get("tab_agent")?.controller, "human");
    input.setExplicitHumanTakeover("tab_agent", false);
    assert.equal(input.isExplicitHumanTakeover("tab_agent"), false);
    assert.equal(store.get().get("tab_agent")?.controller, "none");

    detach();
  });
});

describe("agent key typing echoes through direct widget input", () => {
  const TAB = "tab_agent_typing";
  // The main process can handle the guest's keydown IPC well after the injection settled
  // (for example while it is busy capturing the page right after the agent typed).
  const LATE_ECHO_MS = 400;

  const setup = () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    store.set(TAB, {
      tabId: TAB,
      webContentsId: 42,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Example" },
      canGoBack: false,
      canGoForward: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "none",
      capturing: false,
      updatedAt: store.nowIso(),
    });
    const input = createGuestInput({ port: kit.port, store });
    const guest = makeListenedWebContents(42);
    kit.setFromId(() => guest.webContents);
    const detach = input.attach(TAB, guest.webContents as unknown as Electron.WebContents);
    const humanInput = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
    assert.ok(humanInput);
    const controllers: string[] = [];
    store.subscribe((_tabId, state) => controllers.push(state.controller));

    const sentEvents: Electron.InputEvent[] = [];
    const directGuest: DirectKeyWebContents = {
      getType: () => "webview",
      isDestroyed: () => false,
      isFocused: () => false,
      focusedFrame: null,
      sendInputEvent: (event: Electron.InputEvent) => {
        sentEvents.push(event);
      },
      insertText: async () => undefined,
      selectAll: mock.fn(),
      undo: mock.fn(),
      redo: mock.fn(),
      delete: mock.fn(),
    };
    const sendCdp = async () => ({ result: { value: true } });
    const agentCdp = async (method: string, params: Record<string, unknown>): Promise<void> => {
      const options = agentInputOptionsForCdp(method, params);
      assert.ok(options);
      const delivered = await input.withAgentInputInjection(
        TAB,
        () => dispatchGuestDirectInput(directGuest, sendCdp, method, params),
        options,
      );
      assert.equal(delivered, true);
    };
    const agentTypes = async (keys: ReadonlyArray<{ key: string; code: string; text: string }>): Promise<void> => {
      for (const { key, code, text } of keys) {
        await agentCdp("Input.dispatchKeyEvent", { type: "keyDown", key, code, text });
        await agentCdp("Input.dispatchKeyEvent", { type: "keyUp", key, code });
      }
    };
    const guestKeydown = (key: string, code: string): void => {
      humanInput({} as never, { kind: "key", key, code } as never);
    };
    return { kit, store, input, detach, controllers, sentEvents, agentTypes, guestKeydown };
  };

  const TYPED = [
    { key: "h", code: "KeyH", text: "h" },
    { key: "i", code: "KeyI", text: "i" },
    { key: "Enter", code: "Enter", text: "\r" },
  ];

  it("absorbs the agent's own keydown echoes that arrive after the release grace window", async () => {
    const { kit, input, detach, controllers, sentEvents, agentTypes, guestKeydown } = setup();

    // A burst longer than the old 16-entry echo queue, all of whose echoes are still pending.
    const burst = [
      ...Array.from("the quick brown fox", (ch) =>
        ch === " " ? { key: " ", code: "Space", text: " " } : { key: ch, code: `Key${ch.toUpperCase()}`, text: ch },
      ),
      ...TYPED,
    ];
    await agentTypes(burst);
    assert.equal(sentEvents.filter((event) => event.type === "rawKeyDown").length, burst.length);
    assert.equal(input.isAgentInjectingInput(TAB), false);

    assert.ok(LATE_ECHO_MS > AGENT_INPUT_RELEASE_GRACE_MS && LATE_ECHO_MS < AGENT_INPUT_ECHO_TTL_MS);
    kit.clock.advance(LATE_ECHO_MS);
    for (const { key, code } of burst) guestKeydown(key, code);

    assert.deepEqual(controllers, [], "agent keydown echoes must not hand the tab to the person");
    assert.equal(input.isIncidentalHumanInput(TAB), false);
    detach();
  });

  it("still hands the tab to the person for real keystrokes during and after agent typing", async () => {
    const { kit, store, input, detach, controllers, agentTypes, guestKeydown } = setup();

    await agentTypes(TYPED);
    kit.clock.advance(LATE_ECHO_MS);
    // A key the agent never injected counts as human even while agent echoes are still pending.
    guestKeydown("x", "KeyX");
    assert.deepEqual(controllers, ["human"]);
    assert.equal(input.isIncidentalHumanInput(TAB), true);
    kit.clock.advance(HUMAN_TYPING_IDLE_MS);
    assert.deepEqual(controllers, ["human", "none"]);

    // Each pending echo is consumed once: the agent's "h" echo is absorbed, the person's next "h" is not.
    controllers.length = 0;
    await agentTypes([TYPED[0]!]);
    kit.clock.advance(LATE_ECHO_MS);
    guestKeydown("h", "KeyH");
    assert.deepEqual(controllers, []);
    guestKeydown("h", "KeyH");
    assert.deepEqual(controllers, ["human"]);
    kit.clock.advance(HUMAN_TYPING_IDLE_MS);
    assert.equal(store.get().get(TAB)?.controller, "none");

    // An echo that never arrived stops swallowing the matching key once the echo TTL has passed.
    controllers.length = 0;
    await agentTypes([TYPED[1]!]);
    kit.clock.advance(AGENT_INPUT_ECHO_TTL_MS);
    guestKeydown("i", "KeyI");
    assert.deepEqual(controllers, ["human"]);
    detach();
  });
});
