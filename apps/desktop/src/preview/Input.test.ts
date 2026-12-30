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
