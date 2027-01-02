// discipline-allow: test-bloat-ratio Who gets a key, the person, an agent, the page or the menu of GOAT, is a boundary, and each case is one way across it.
// Unit tests for preview guest keyboard/IME input handling and menu-shortcut routing.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { dispatchGuestDirectInput, type DirectKeyWebContents } from "./GuestDirectKeyInput.ts";
import {
  AGENT_INPUT_ECHO_TTL_MS,
  AGENT_INPUT_RELEASE_GRACE_MS,
  agentInputOptionsForCdp,
  createGuestInput,
  HUMAN_TYPING_IDLE_MS,
  isImeComposingInput,
} from "./Input.ts";
import {
  HUMAN_INPUT_CHANNEL,
} from "./GuestProtocol.ts";
import type { AgentKeyboardShield } from "./AgentKeyboardShield.ts";
import { appPageContents } from "../appPages/appPageContents.ts";
import { debuggerThatMarksInput } from "./cdpInput.ts";
import type { PreviewForwardedShortcut } from "./previewContracts.ts";
import { createTabStore } from "./TabLife.ts";
import {
  makeListenedWebContents,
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

describe("keys sent over CDP to a page that is no webview", () => {
  it("reach the page while the keyboard shield holds back the keys of the person", () => {
    const kit = makeTestPort("linux");
    const holdsBack = { shields: () => true, agentActed: () => {}, pressLanded: () => {}, isHeldByAgent: () => true, forget: () => {}, sync: () => {} };
    const input = createGuestInput({ port: kit.port, store: createTabStore(kit.port), keyboardShield: holdsBack as unknown as AgentKeyboardShield });
    const page = makeListenedWebContents(43), contents = page.webContents as unknown as Electron.WebContents;
    input.attach("tab_popup", contents);
    const reaches = (type: string): boolean => {
      let stopped = false;
      page.listeners.get("before-input-event")!({ preventDefault: () => (stopped = true) } as never, makeKeyInput({ type: type as "keyDown", control: true }) as never);
      return !stopped;
    };
    // Electron calls the listener before sendCommand returns.
    const sendCommand = (_method: string, { type }: { readonly type: string }) => {
      if (type === "broken") throw new Error("gone");
      return Promise.resolve(reaches(type));
    };
    const debuggee = debuggerThatMarksInput({ id: 43, getType: () => "window", debugger: { sendCommand } as unknown as Electron.Debugger });
    const key = (type: string): Promise<unknown> => debuggee.sendCommand("Input.dispatchKeyEvent", { type });

    assert.equal(reaches("keyDown"), false, "a key of the person is held back");
    const [down, up] = [key("keyDown"), key("keyUp")];
    assert.equal(reaches("keyDown"), false, "also before the answer to the agent's key came");
    assert.throws(() => key("broken"));
    assert.equal(reaches("keyDown"), false);
    return Promise.all([down, up]).then((sent) => assert.deepEqual(sent, [true, true]));
  });
});

for (const platform of ["linux", "darwin"] as const) describe("the keys of a person in the page of an app on " + platform, () => {
  const MOD = { metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, modKey: true };
  const mod = platform === "darwin" ? { meta: true } : { control: true };
  const setup = (...own: PreviewForwardedShortcut[]) => {
    const kit = makeTestPort(platform), page = makeListenedWebContents(44), sent = mock.fn(), ignore = mock.fn();
    const owner = { isDestroyed: () => false, focus: mock.fn(), send: sent } as unknown as Electron.WebContents;
    const real = Object.assign(page.webContents, { isFocused: () => true, focusedFrame: {}, setIgnoreMenuShortcuts: ignore, debugger: { sendCommand: async () => ({}) }, getType: () => "window" }) as unknown as Electron.WebContents;
    const contents = appPageContents(real, { owner, url: "goat-app://notes/", title: "Notes", mask: (text) => text });
    const actions: string[] = [];
    const input = createGuestInput({ port: { ...kit.port, sendAppAction: (action) => actions.push(action) }, store: createTabStore(kit.port) });
    input.setForwardedShortcuts([{ command: "preview.focusUrl", shortcut: { ...MOD, key: "l" } }, { command: "preview.zoomIn", shortcut: { ...MOD, key: "=" } }, { command: "sidebar.toggle", shortcut: { ...MOD, key: "b" } }, ...own]);
    const isMenuOpen = () => ignore.mock.calls.at(-1)?.arguments[0] === false;
    /** Whether the page gets the key, and the menu after it, and what GOAT's window hears. */
    const press = (over: Partial<Electron.Input>, hears = input.passShortcut) => {
      let goesOn = true;
      const before = sent.mock.callCount();
      hears({ preventDefault: () => { goesOn = false; } } as Electron.Event, makeKeyInput({ code: "", ...mod, ...over }), contents);
      return { goesOn, heard: sent.mock.calls.slice(before).map((call) => call.arguments[1]) };
    };
    /** The same once the code for agents listens to the page. */
    const pressAttached = (over: Partial<Electron.Input>) => press(over, (event, pressed) => page.listeners.get("before-input-event")!(event as never, pressed as never));
    return { input, contents, press, pressAttached, isMenuOpen, actions };
  };
  const RELOADS: Array<Partial<Electron.Input>> = [{ key: "r", code: "KeyR" }, { key: "R", code: "KeyR", shift: true }, { key: "ㄱ", code: "KeyR" }];

  it("go to the app and then to GOAT's menu, except what GOAT forwards", () => {
    const { press, isMenuOpen } = setup();
    assert.deepEqual(press({ key: "x" }), { goesOn: true, heard: [] });
    assert.equal(isMenuOpen(), true);
    assert.deepEqual(press({ key: "b" }), { goesOn: false, heard: ["sidebar.toggle"] });
    assert.deepEqual(press({ key: "=" }), { goesOn: false, heard: ["in"] }, "zoom, which the menu of Linux does not hear from such a page");
    assert.deepEqual(press({ key: "l" }), { goesOn: true, heard: [] }, "the address bar of a browser tab");
  });

  it("quit, hide and minimize GOAT on a Mac before the app hears them, once, also while an agent is at work", async () => {
    const { input, contents, press, pressAttached, actions } = setup(), keys = ["q", "h", "m"], isMac = platform === "darwin";
    const all = isMac ? ["terminate:", "hide:", "performMiniaturize:"] : [];
    for (const key of keys) assert.equal(press({ key }).goesOn, !isMac);
    assert.deepEqual(actions.splice(0), all);
    const detach = input.attach("tab_app", contents);
    for (const key of keys) press({ key });
    assert.deepEqual(actions, [], "the listener of the code for agents does it");
    for (const key of keys) pressAttached({ key });
    await input.withAgentInputInjection("tab_app", async () => { for (const key of keys) pressAttached({ key }); });
    assert.deepEqual(actions.splice(0), [...all, ...all]);
    const agent = debuggerThatMarksInput({ id: 44, getType: () => "window", debugger: { sendCommand: () => Promise.resolve(pressAttached({ key: "q" })) } as unknown as Electron.Debugger });
    await agent.sendCommand("Input.dispatchKeyEvent", { type: "keyDown" });
    assert.deepEqual(actions, []);
    detach();
  });

  it("never reload, which would cost the person what is open", () => {
    const { input, contents, press, pressAttached } = setup();
    for (const key of RELOADS) assert.deepEqual(press(key), { goesOn: false, heard: [] }, JSON.stringify(key));
    assert.equal(press({ key: "p", code: "KeyR" }).goesOn, true, "a keyboard with another order of letters");
    const detach = input.attach("tab_app", contents);
    for (const key of RELOADS) assert.equal(pressAttached(key).goesOn, false, JSON.stringify(key));
    return input.withAgentInputInjection("tab_app", async () => assert.equal(pressAttached(RELOADS[0]!).goesOn, false, "while an agent is at work")).then(detach);
  });

  it("do what the person set for them, also on the key of a reload", () => {
    const { input, contents, press, pressAttached } = setup({ command: "rightPanel.toggle", shortcut: { ...MOD, key: "r", shiftKey: true } });
    assert.deepEqual(press(RELOADS[1]!), { goesOn: false, heard: ["rightPanel.toggle"] });
    input.attach("tab_app", contents);
    assert.deepEqual(pressAttached(RELOADS[1]!), { goesOn: false, heard: ["rightPanel.toggle"] });
  });

  it("pass once, and those of an agent find the menu closed", async () => {
    const { input, contents, press, pressAttached, isMenuOpen } = setup();
    const detach = input.attach("tab_app", contents);
    assert.deepEqual(press({ key: "b" }).heard, [], "the listener of that code passes it");
    assert.deepEqual(pressAttached({ key: "b" }).heard, ["sidebar.toggle"]);
    pressAttached({ key: "a", control: false, meta: false });
    assert.equal(isMenuOpen(), true);
    const agent = debuggerThatMarksInput({ id: 44, getType: () => "window", debugger: { sendCommand: () => Promise.resolve(pressAttached({ key: "q" })) } as unknown as Electron.Debugger });
    await agent.sendCommand("Input.dispatchKeyEvent", { type: "keyDown" });
    assert.equal(isMenuOpen(), false);
    detach();
    assert.deepEqual(press({ key: "b" }).heard, ["sidebar.toggle"]);
  });
});
