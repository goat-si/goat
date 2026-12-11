// Live retro 2026-12-11 (B2-3): right after openTab + click, observe() could answer user_in_control. The guest reports
// the agent's own pointerdown, but main handled that message only after a long synchronous stretch (a fresh tab's
// first snapshot, a capture), when the 1 s echo window had already closed, so the agent's click counted as human.
// Reports carry the guest's wall time, and the echo and grace windows are judged at that moment.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { AGENT_INPUT_ECHO_TTL_MS, AGENT_INPUT_RELEASE_GRACE_MS, createGuestInput } from "./Input.ts";
import { HUMAN_INPUT_CHANNEL } from "./GuestProtocol.ts";
import { createTabStore } from "./TabLife.ts";
import { makeListenedWebContents, makeTestHostWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";

function setup() {
  const kit = makeTestPort("darwin");
  let wall = 1_700_000_000_000;
  const store = createTabStore(kit.port);
  store.set("tab_new", {
    tabId: "tab_new", webContentsId: 42, navStatus: { kind: "Success", url: "https://example.com/", title: "New" },
    canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
    audioMuted: false, audible: false, controller: "none", capturing: false, updatedAt: store.nowIso(),
  });
  const input = createGuestInput({ port: kit.port, store, wallNow: () => wall });
  const guest = makeListenedWebContents(42);
  Object.assign(guest.webContents, { hostWebContents: makeTestHostWebContents() });
  kit.setFromId(() => guest.webContents);
  const detach = input.attach("tab_new", guest.webContents as unknown as Electron.WebContents);
  const report = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL) as (event: unknown, raw: unknown) => void;
  const controllers: string[] = [];
  store.subscribe((_id, state) => controllers.push(state.controller));
  /** Main's clock and the wall clock move together; main handles nothing while it is "busy". */
  const advance = (ms: number) => { kit.clock.advance(ms); wall += ms; };
  return { input, report, controllers, advance, wallNow: () => wall, detach };
}

describe("agent input echoes judged by when the guest saw the input", () => {
  it("absorbs the agent's own click whose report main handled after the echo window closed", async () => {
    const h = setup();
    let seenAt = 0;
    await h.input.withAgentInputInjection("tab_new", async () => {
      h.advance(3);
      seenAt = h.wallNow(); // the guest's pointerdown fires; its message waits behind main's busy work
      h.advance(2);
    }, { kind: "pointer", echo: { kind: "pointer", x: 120, y: 60, button: 0 } });
    h.advance(AGENT_INPUT_ECHO_TTL_MS + 500);
    h.report({}, { kind: "pointer", x: 120, y: 60, button: 0, sentAt: seenAt });
    assert.deepEqual(h.controllers, [], "the agent's click must not hand the new tab to the person");
    h.detach();
  });

  it("still counts real human input: another spot, a click after the window, or one from before the agent's input", async () => {
    const late = setup();
    await late.input.withAgentInputInjection("tab_new", async () => late.advance(5), { kind: "pointer", echo: { kind: "pointer", x: 120, y: 60, button: 0 } });
    late.advance(AGENT_INPUT_ECHO_TTL_MS + 10);
    late.report({}, { kind: "pointer", x: 120, y: 60, button: 0, sentAt: late.wallNow() });
    assert.deepEqual(late.controllers, ["human"], "a click at the same spot after the echo window is the person's");
    late.detach();

    const elsewhere = setup();
    let seen = 0;
    await elsewhere.input.withAgentInputInjection("tab_new", async () => { seen = elsewhere.wallNow(); elsewhere.advance(5); }, { kind: "pointer", echo: { kind: "pointer", x: 120, y: 60, button: 0 } });
    elsewhere.advance(AGENT_INPUT_RELEASE_GRACE_MS + 50);
    elsewhere.report({}, { kind: "pointer", x: 400, y: 300, button: 0, sentAt: seen + 1 });
    assert.equal(elsewhere.controllers.length, 0, "a different spot inside the 150 ms pointer grace stays the agent's");
    elsewhere.report({}, { kind: "key", key: "x", code: "KeyX", sentAt: elsewhere.wallNow() });
    assert.deepEqual(elsewhere.controllers, ["human"], "a key the agent never sent is the person's");
    elsewhere.detach();

    const before = setup();
    const personClickedAt = before.wallNow();
    before.advance(400);
    await before.input.withAgentInputInjection("tab_new", async () => before.advance(5), { kind: "pointer" });
    before.report({}, { kind: "pointer", x: 10, y: 10, button: 0, sentAt: personClickedAt });
    assert.deepEqual(before.controllers, ["human"], "a press the guest saw before the agent's input began is not covered by its grace");
    before.detach();
  });

  it("keeps an expired echo matchable for reports still queued behind another late one", async () => {
    const h = setup();
    let seenA = 0;
    let seenB = 0;
    await h.input.withAgentInputInjection("tab_new", async () => { seenA = h.wallNow(); h.advance(2); }, { kind: "pointer", echo: { kind: "pointer", x: 100, y: 100, button: 0 } });
    h.advance(AGENT_INPUT_RELEASE_GRACE_MS + 150); // A's grace window is over: only its echo entry can cover A
    await h.input.withAgentInputInjection("tab_new", async () => { seenB = h.wallNow(); h.advance(2); }, { kind: "pointer", echo: { kind: "pointer", x: 300, y: 300, button: 0 } });
    h.advance(AGENT_INPUT_ECHO_TTL_MS + 800);
    // Main gets to both reports late, B first: handling B must not drop A's entry.
    h.report({}, { kind: "pointer", x: 300, y: 300, button: 0, sentAt: seenB });
    h.report({}, { kind: "pointer", x: 100, y: 100, button: 0, sentAt: seenA });
    assert.deepEqual(h.controllers, [], "both of the agent's clicks stay the agent's");
    h.detach();
  });

  it("a person's click seen before a matching remote live-view input is not taken as its echo", () => {
    const h = setup();
    const personAt = h.wallNow();
    h.advance(100);
    const settle = h.input.noteRemoteInput("tab_new", { kind: "pointer", x: 50, y: 50, button: 0 });
    settle(true);
    h.advance(100);
    h.report({}, { kind: "pointer", x: 50, y: 50, button: 0, sentAt: personAt });
    assert.deepEqual(h.controllers, ["human"]);
    h.detach();
  });
});

