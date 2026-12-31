import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { calls, flush, makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { BrowserLoginOfferBroker, type VaultLoginWriter } from "./BrowserLoginOfferBroker.ts";
import { installBrowserLoginOffers } from "./loginOfferIpc.ts";
import type { DesktopPreviewLoginOfferEvent } from "./previewContracts.ts";

// Every copy the broker makes. The received bytes are zeroed at once.
const copies: Buffer[] = [];
const alloc = Buffer.alloc;
mock.method(Buffer, "alloc", (size: number) => { copies.push(alloc(size)); return copies.at(-1)!; });
const wiped = (...more: Uint8Array[]) => [...copies, ...more].every((bytes) => bytes.every((byte) => byte === 0));
const bytes = (text: string) => Uint8Array.from(Buffer.from(text));

const setup = (vault: Partial<VaultLoginWriter> = {}, persistent = true) => {
  copies.length = 0;
  const { port, clock, logs } = makeTestPort();
  const { listeners, ipcListeners, webContents } = makeListenedWebContents(9);
  const guest = Object.assign(webContents, { session: { isPersistent: () => persistent } });
  const events: DesktopPreviewLoginOfferEvent[] = [];
  const asked: string[] = [];
  const agents = new Set<number>();
  const broker = new BrowserLoginOfferBroker({
    writer: {
      available: () => true, onAvailabilityChange: () => () => undefined,
      check: async () => "new", save: async ({ username, password }) => { asked.push(username + ":" + password.toString()); return "created"; }, ...vault,
    },
    isAgentControlled: (id) => agents.has(id), isAgentActive: () => false, emit: (event) => { events.push(event); },
    log: port.log, setTimeout: port.setTimeout, clearTimeout: port.clearTimeout,
  });
  broker.attachGuest(guest as never);
  const last = (type: string) => calls(guest.send).map((args) => args[1] as { type: string; token: string; request: number }).findLast((sent) => sent.type === type)!;
  const fromGuest = (channel: string, message: object, senderFrame: unknown = guest.mainFrame) =>
    (ipcListeners.get(channel) as (event: object, raw: object) => void)({ senderFrame }, message);
  const submit = (over: object = {}, frame?: unknown) => {
    const password = bytes("hunter2!");
    fromGuest("preview:login-capture", { token: last("arm").token, origin: "https://example.com", username: bytes("ann"), password, ...over }, frame);
    assert.ok(password.every((byte) => byte === 0));
    return copies.length;
  };
  const page = async (state: object, wait = 1_000) => {
    clock.advance(wait);
    fromGuest("preview:login-state", { request: last("probe").request, passwordVisible: false, error: false, loading: false, ...state });
    await flush();
  };
  const fire = (event: string, ...args: unknown[]) => (listeners.get(event) as (...all: unknown[]) => void)({}, ...args);
  return { broker, guest, last, events, asked, agents, logs, clock, submit, page, fire };
};

it("offers a login that worked without its password, saves it once and wipes it", async () => {
  const h = setup();
  h.submit();
  await h.page({ passwordVisible: true });
  assert.deepEqual(h.events, []);
  await h.page({}, 2_000);
  const [offer] = h.broker.list();
  assert.deepEqual({ ...offer, offerId: "" }, { offerId: "", webContentsId: 9, origin: "https://example.com", username: "ann", update: false, state: "offered" });
  const saves = await Promise.all([h.broker.respond(offer!.offerId, { action: "save", username: "ann", updateShownFor: null }), h.broker.respond(offer!.offerId, { action: "save", username: "ann", updateShownFor: null })]);
  assert.deepEqual([saves, h.asked, h.broker.list(), wiped()], [["created", "busy"], ["ann:hunter2!"], [], true]);
  assert.equal(JSON.stringify([h.events, h.logs]).includes("hunter2"), false);
});

it("wipes every login that failed, was agent work, expired or came from the wrong place", async () => {
  const ends: Record<string, (h: ReturnType<typeof setup>) => unknown> = {
    "wrong password": (h) => h.page({ passwordVisible: true, error: true }),
    "error without a form": async (h) => { await h.page({ error: true }); assert.equal(h.events.length, 0); h.broker.dispose(); },
    "network error": (h) => h.fire("did-fail-load", -105, "", "", true),
    "HTTP error": (h) => h.fire("did-navigate", "https://example.com/", 401),
    "agent input": (h) => h.broker.noteAgent(9),
    "form still there": (h) => h.clock.advance(60_000),
    "offer ignored": async (h) => { await h.page({}); h.clock.advance(5 * 60_000); },
    crash: (h) => h.fire("render-process-gone"),
    closed: (h) => h.fire("destroyed"),
    quit: (h) => h.broker.dispose(),
  };
  for (const [name, end] of Object.entries(ends)) {
    const h = setup();
    assert.equal(h.submit(), 1);
    assert.equal(wiped(), false, name);
    await end(h);
    assert.deepEqual([wiped(), h.broker.list()], [true, []], name);
  }
  const h = setup();
  assert.deepEqual([h.submit({ token: "x" }), h.submit({ origin: "https://evil.test" }), h.submit({}, {})], [0, 0, 0]);
  h.broker.noteAgent(9);
  const { token } = h.last("arm");
  h.fire("did-navigate", "https://example.com/", 200);
  assert.equal(h.submit({ token }), 0, "a page an agent touched");
  h.fire("dom-ready");
  h.agents.add(9);
  assert.equal(h.submit(), 0);
  assert.equal(calls(setup({}, false).guest.send).length, 0, "a private session");
});

it("asks before it replaces a password, keeps a login for a locked Vault and never repeats a known one", async () => {
  const passwords = new Map([["bob", "older"]]);
  let locked = true;
  let known: "same" | "changed" | null = "same";
  const h = setup({
    check: async () => { if (known === null) throw new Error("resource_exhausted"); return known; },
    save: async ({ username, password }, replace) => {
      if (locked) return "locked";
      if (passwords.has(username) && !replace) return "exists";
      passwords.set(username, password.toString());
      return "updated";
    },
  });
  h.submit();
  await h.page({});
  assert.equal(h.events.length, 0);
  known = null;
  h.submit();
  await h.page({});
  const { offerId, update } = h.broker.list()[0]!;
  const save = (username = "ann", updateShownFor: string | null = null) => h.broker.respond(offerId, { action: "save", username, updateShownFor });
  assert.deepEqual([update, await save()], [false, "locked"]);
  locked = false;
  assert.deepEqual([await save("bob", "bob"), h.broker.list()[0]!.update, passwords.get("bob")], ["confirm-update", true, "older"]);
  passwords.set("ann", "from another tab");
  assert.deepEqual([await save("ann"), await save("ann"), await save("bob", "ann"), await save("bob", "ann"), await save("bob", "bob")],
    ["confirm-update", "confirm-update", "confirm-update", "confirm-update", "updated"]);
  assert.deepEqual([...passwords], [["bob", "hunter2!"], ["ann", "from another tab"]]);
  known = "changed";
  h.submit();
  await h.page({});
  assert.equal(h.broker.list()[0]!.update, true);
});

it("takes one late sign-in of the page before, ignores old answers and survives a failed save and a lost Vault", async () => {
  let open = true;
  let changed = () => {};
  const h = setup({ available: () => open, onAvailabilityChange: (listener) => { changed = listener; return () => undefined; }, save: async () => { throw new Error("hunter2!"); } });
  const { token } = h.last("arm");
  h.fire("dom-ready");
  h.submit({ token });
  await h.page({ request: 0 });
  assert.equal(h.events.length, 0);
  h.clock.advance(2_000);
  await h.page({}, 0);
  const { offerId } = h.broker.list()[0]!;
  assert.equal(await h.broker.respond(offerId, { action: "save", username: "ann", updateShownFor: null }), "failed");
  assert.deepEqual(h.logs, ["login offer offerId=" + offerId + " canonicalOrigin=https://example.com errorCode=save_failed"]);
  const before = copies.length;
  assert.equal(h.submit({ token }), before, "a token of the page before works once");
  open = false;
  changed();
  assert.deepEqual([h.broker.list(), h.last("disarm").type, h.submit(), wiped()], [[], "disarm", before, true]);
});

it("answers the main window only, and arms no page without a writer", () => {
  const handlers = new Map<string, (event: object, payload?: unknown) => unknown>();
  let trusted = true;
  const main = {};
  const { webContents } = makeListenedWebContents(9);
  const manager = { mainWindowContents: () => main, subscribeStateChanges: () => () => undefined, isAgentControlledWebContents: () => false };
  const offers = installBrowserLoginOffers({ ipcMain: { handle: (channel: string, handler: never) => handlers.set(channel, handler) }, app: { once: () => undefined }, manager, trustedInvoke: () => trusted, isAppUrl: () => true, contentsOf: () => webContents, writer: null, log: () => undefined } as never);
  offers.attachGuest(9);
  assert.equal(calls(webContents.send).length, 0);
  const ask = (sender: object) => handlers.get("goat2:login-offer-respond")!({ sender }, { offerId: "x", response: { action: "dismiss" } });
  assert.throws(() => ask({}), /refused/u);
  trusted = false;
  assert.throws(() => ask(main), /refused/u);
});
