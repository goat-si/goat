import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { calls, flush, makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { BrowserLoginOfferBroker, type VaultLoginWriter } from "./BrowserLoginOfferBroker.ts";
import { installBrowserLoginOffers } from "./loginOfferIpc.ts";
import { loginFieldOf, mayHoldLogin } from "./loginFieldRules.ts";
import type { DesktopPreviewLoginOfferEvent } from "./previewContracts.ts";
import { createSensitiveClipboard } from "./sensitiveClipboard.ts";

// Every copy the broker makes. The received bytes are zeroed at once.
const copies: Buffer[] = [];
const alloc = Buffer.alloc;
mock.method(Buffer, "alloc", (size: number) => { copies.push(alloc(size)); return copies.at(-1)!; });
const wiped = (...more: Uint8Array[]) => [...copies, ...more].every((bytes) => bytes.every((byte) => byte === 0));
const bytes = (text: string) => Uint8Array.from(Buffer.from(text));
const PASSWORD = { type: "password", name: "password" };
const CODE = { type: "password", autocomplete: "one-time-code" };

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
      check: async () => "new", save: async ({ username, password }) => { asked.push(username + ":" + password.toString()); return "created"; },
      unlock: async () => true, ...vault,
    },
    isAgentControlled: (id) => agents.has(id), isAgentActive: () => false, emit: (event) => { events.push(event); },
    log: port.log, setTimeout: port.setTimeout, clearTimeout: port.clearTimeout,
  });
  broker.attachGuest(guest as never);
  const last = (type: string) => calls(guest.send).map((args) => args[1] as { type: string; token: string; request: number }).findLast((sent) => sent.type === type)!;
  const fromGuest = (channel: string, message: object, senderFrame: unknown = guest.mainFrame) =>
    (ipcListeners.get(channel) as (event: object, raw: object) => void)({ senderFrame }, message);
  const submit = (over: object = {}, frame?: unknown) => {
    const sent = { token: last("arm").token, origin: "https://example.com", username: bytes("ann"), password: bytes("hunter2!"), usernameField: { type: "email" }, passwordField: PASSWORD, ...over };
    fromGuest("preview:login-capture", sent, frame);
    assert.ok(sent.password.every((byte) => byte === 0));
    return copies.length;
  };
  const page = async (state: object, wait = 1_000) => {
    clock.advance(wait);
    fromGuest("preview:login-state", { request: last("probe").request, error: false, loading: false, fields: [], ...state });
    await flush();
    // A page that looks signed in is asked once more.
    if (Object.keys(state).length === 0) await page({ error: false }, 2_000);
  };
  const fire = (event: string, ...args: unknown[]) => (listeners.get(event) as (...all: unknown[]) => void)({}, ...args);
  return { broker, guest, last, events, asked, agents, logs, clock, submit, page, fire };
};

it("offers a login that worked without its password, saves it once and wipes it", async () => {
  const h = setup();
  h.submit();
  await h.page({ error: false });
  h.fire("did-stop-loading");
  await h.page({ error: false }, 300);
  await h.page({ fields: [PASSWORD] }, 1_700);
  await h.page({ error: false }, 2_000);
  assert.deepEqual(h.events, [], "signed in, a form drawn late, then once more signed in");
  await h.page({ fields: [PASSWORD] }, 2_000);
  await h.page({}, 2_000);
  const [offer] = h.broker.list();
  assert.deepEqual({ ...offer, offerId: "" }, { offerId: "", webContentsId: 9, origin: "https://example.com", username: "ann", update: false, state: "offered" });
  const saves = await Promise.all([h.broker.respond(offer!.offerId, { action: "save", username: "ann", updateShownFor: null }), h.broker.respond(offer!.offerId, { action: "save", username: "ann", updateShownFor: null })]);
  assert.deepEqual([saves, h.asked, h.broker.list(), wiped()], [["created", "busy"], ["ann:hunter2!"], [], true]);
  assert.equal(JSON.stringify([h.events, h.logs]).includes("hunter2"), false);
});

it("wipes every login that failed, was agent work, expired or came from the wrong place", async () => {
  const ends: Record<string, (h: ReturnType<typeof setup>) => unknown> = {
    "wrong password": (h) => h.page({ fields: [PASSWORD], error: true }),
    "error without a form": async (h) => { for (const wait of [1_000, 2_000]) await h.page({ error: true }, wait); assert.equal(h.events.length, 0); h.broker.dispose(); },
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
  for (const wait of [1_000, 2_000]) await h.page({ request: 0 }, wait);
  assert.equal(h.events.length, 0);
  await h.page({}, 8_000);
  const { offerId } = h.broker.list()[0]!;
  assert.equal(await h.broker.respond(offerId, { action: "save", username: "ann", updateShownFor: null }), "failed");
  assert.deepEqual(h.logs, ["login offer offerId=" + offerId + " canonicalOrigin=https://example.com errorCode=save_failed"]);
  const before = copies.length;
  assert.equal(h.submit({ token }), before, "a token of the page before works once");
  open = false;
  changed();
  assert.deepEqual([h.broker.list(), h.last("disarm").type, h.submit(), wiped()], [[], "disarm", before, true]);
});

it("answers the main window only, asks for Touch ID where the Mac has it, and stays silent for agents and foreign pages", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const install = (writer: VaultLoginWriter | null, over: object = {}) => {
    const handlers = new Map<string, (event: object, payload?: unknown) => unknown>();
    const copied: string[] = [];
    const { ipcListeners, webContents } = makeListenedWebContents(9);
    const guest = Object.assign(webContents, { session: { isPersistent: () => true } });
    const main = { isDestroyed: () => false, getURL: () => "app", send: mock.fn() };
    let onTab: (tabId: string, state: object) => void = () => undefined;
    const manager = { mainWindowContents: () => main, subscribeStateChanges: (listener: typeof onTab) => { onTab = listener; }, isAgentControlledWebContents: () => false };
    installBrowserLoginOffers({
      ipcMain: { handle: (channel: string, handler: never) => handlers.set(channel, handler) }, app: { on: () => undefined }, manager, writer, platform: "darwin", createClipboardItem: (item: object) => item,
      clipboard: { write: async ([item]: Array<Record<string, string>>) => { copied.push(item!["text/plain"]!); }, readText: async () => "", clear: () => undefined },
      trustedInvoke: () => true, isAppUrl: () => true, contentsOf: () => guest, log: () => undefined,
      touchId: { canPromptTouchID: () => true, promptTouchID: async () => { throw new Error("cancelled"); } }, ...over,
    } as never).attachGuest(9);
    const signIn = async () => {
      const message = (channel: string, raw: object) => (ipcListeners.get(channel) as (event: object, raw: object) => void)({ senderFrame: guest.mainFrame }, raw);
      const { token } = calls(guest.send)[0]![1] as { token: string };
      message("preview:login-capture", { token, origin: "https://example.com", username: bytes("ann"), password: bytes("hunter2!"), usernameField: { type: "email" }, passwordField: PASSWORD });
      for (const wait of [1_000, 2_000]) {
        t.mock.timers.tick(wait);
        message("preview:login-state", { request: (calls(guest.send).at(-1)![1] as { request: number }).request, error: false, loading: false, fields: [] });
      }
      await flush();
      return calls(main.send).length;
    };
    const ask = (channel: string, payload: unknown, sender: object = main) => handlers.get("goat2:login-offer-" + channel)!({ sender }, payload);
    return { guest, ask, signIn, main, copied, onTab: (state: object) => onTab("tab", state) };
  };
  const writer: VaultLoginWriter = { available: () => true, onAvailabilityChange: () => () => undefined, check: async () => "new", save: async () => "created", unlock: async () => true };
  assert.equal(calls(install(null).guest.send).length, 0, "no writer, no page is armed");
  const dismiss = { offerId: "x", response: { action: "dismiss" } };
  const { ask, signIn, main, copied, onTab } = install(writer);
  assert.throws(() => ask("respond", dismiss, {}), /refused/u);
  assert.throws(() => install(writer, { trustedInvoke: () => false }).ask("respond", dismiss), /refused/u);
  assert.throws(() => ask("unlock", " "), /refused/u);
  assert.deepEqual([await ask("unlock", "save a login"), await install(writer, { platform: "linux" }).ask("unlock", "save a login")], ["cancelled", "unlocked"]);
  onTab({ webContentsId: 9, controller: "none" });
  assert.equal(await signIn(), 1);
  const [offer] = await ask("list", undefined) as Array<{ offerId: string; tabId: string }>;
  assert.deepEqual([offer!.tabId, (calls(main.send)[0]![1] as { offer: object }).offer], ["tab", offer]);
  assert.deepEqual([await ask("copy-password", offer!.offerId, {}), await ask("copy-password", "x"), copied], [false, false, []]);
  assert.deepEqual([await ask("copy-password", offer!.offerId), copied], [true, ["hunter2!"]]);
  assert.equal(await install(writer, { isAppUrl: () => false }).signIn(), 0);
  const driven = install(writer);
  driven.onTab({ webContentsId: 9, controller: "none", agentActive: true });
  assert.equal(await driven.signIn(), 0);
});

it("waits for a one-time code, gives up when the page leaves the site, and uses the name of the step before", async () => {
  const h = setup();
  h.submit({ password: bytes("") });
  h.submit({ username: bytes(""), usernameField: null });
  for (const wait of [1_000, 2_000]) await h.page({ fields: [CODE] }, wait);
  h.fire("did-navigate", "https://example.com/done", 200);
  h.fire("did-stop-loading");
  assert.equal(h.events.length, 0);
  await h.page({});
  assert.deepEqual(h.broker.list().map(({ username }) => username), ["ann"]);
  h.submit({ username: bytes(""), usernameField: null });
  await h.page({});
  assert.equal(h.broker.list()[0]!.username, "", "the name was used");
  h.submit();
  await h.page({ fields: [CODE], error: true });
  assert.equal(wiped(), false);
  h.fire("did-navigate", "https://elsewhere.test/", 200);
  assert.ok(wiped());
  h.submit({ password: bytes("") });
  h.submit({ username: bytes("eve"), usernameField: { type: "text", label: "Card number or username" } });
  for (const fields of [Array(101).fill({ type: "text" }), [null], "none"].flatMap((bad) => [bad, bad])) await h.page({ fields }, 8_000);
  assert.deepEqual(h.events.filter(({ type }) => type === "offer").length, 2, "fields main cannot read hold the offer");
  await h.page({}, 8_000);
  assert.equal(h.broker.list()[0]!.username, "", "ann belongs to the step before");
  h.submit();
  await h.page({ fields: [{ type: "tel", name: "otc", maxLength: 6 }] });
  const before = copies.length;
  h.submit({ password: bytes("482913"), passwordField: CODE });
  assert.equal(wiped(), false, "a code changes nothing");
  assert.equal(h.submit({ password: bytes("corrected") }), before);
  assert.ok(wiped(), "two passwords, and no way to tell which one worked");
  h.submit({ password: bytes("") });
  h.submit({ username: bytes(""), usernameField: null });
  h.submit({ username: bytes("bob"), password: bytes("") });
  await h.page({});
  h.submit({ username: bytes(""), usernameField: null });
  await h.page({});
  assert.equal(h.broker.list()[0]!.username, "bob", "an offer for ann leaves the name bob just gave");
  const after = copies.length;
  for (const passwordField of [CODE, { type: "password", label: "CVC" }, { type: "tel", maxLength: 6 }, null]) assert.equal(h.submit({ passwordField }), after);
});

it("tells a login password from codes, PINs, card fields and search boxes", () => {
  const may = (hints: object) => mayHoldLogin(loginFieldOf(hints)!);
  const login = [PASSWORD, { name: "userPassword" }, { label: "비밀번호" }, { label: "パスワード" }, { name: "pwd", id: "login_pw" }, { autocomplete: "username", label: "Email" }, { label: "Shipping" }, { name: "password1", maxLength: 64 }, { id: "login", label: "Code utilisateur" }, { name: "userPw" }, { name: "memberPass" }];
  const other = [..."otp1 otpcode userOTPField otc smsCode loginCode twoFactorCode verifyCode mpin pin1".split(" ").map((name) => ({ name })), ...["Enter the code", "6-digit code", "Enter the 6-digit code", "2FA code", "이체비밀번호", "Access code", "Enter\n the  code"].map((label) => ({ label })), ...["code", "PINcode", "CVVcode", "txtCVVno"].map((id) => ({ id })), { label: "출금 비밀번호" }, { type: "password", label: "Code *" }, { name: "authenticatorCode" }, { type: "password", maxLength: 4 }, { name: "otp_code" }, { id: "securityCode" }, { label: "간편 비밀번호 6자리" }, { label: "결제비밀번호" }, { label: "PIN" }, { label: "인증번호" }, { name: "cardNumber" },
    { autocomplete: "section-a cc-csc" }, { label: "주민등록번호" }, { type: "search" }, { label: "검색" }, { inputMode: "numeric", maxLength: 6 }];
  assert.deepEqual([login.filter((hints) => !may(hints)), other.filter(may)], [[], []]);
});

it("unlocks only after the person confirmed, and saves what waited", async () => {
  let locked = true;
  let unlocks = 0;
  const h = setup({ save: async () => (locked ? "locked" : "created"), unlock: async () => { unlocks += 1; locked = false; return true; } });
  h.submit();
  await h.page({});
  const { offerId } = h.broker.list()[0]!;
  await h.broker.respond(offerId, { action: "save", username: "ann", updateShownFor: null });
  assert.deepEqual([await h.broker.unlock(async () => false), unlocks, h.broker.list()[0]!.state], ["cancelled", 0, "locked"]);
  assert.deepEqual([await h.broker.unlock(async () => true), unlocks, h.broker.list(), wiped()], ["unlocked", 1, [], true]);
  const replaced: boolean[] = [];
  const known = setup({ check: async () => "changed", save: async (_login, replace) => { replaced.push(replace); return "locked"; } });
  known.submit();
  await known.page({});
  for (const updateShownFor of [null, "ann"]) {
    await known.broker.respond(known.broker.list()[0]!.offerId, { action: "save", username: "ann", updateShownFor });
    await known.broker.unlock(async () => true);
  }
  assert.deepEqual(replaced, [false, false, true, true], "unlocking adds no consent");
});

it("empties the clipboard after 30 seconds only while it still holds the password", async () => {
  const { port, clock } = makeTestPort();
  let held = "";
  const clipboard = { write: async ([item]: object[]) => { held = (item as Record<string, string>)["text/plain"]!; }, readText: async () => held, clear: () => { held = ""; } };
  const sensitive = createSensitiveClipboard({ platform: "darwin", clipboard, createItem: (items: object) => items, setTimeout: port.setTimeout, clearTimeout: port.clearTimeout } as never);
  for (const [later, left] of [["", ""], ["something else", "something else"]] as const) {
    assert.ok(await sensitive.copy(Buffer.from("hunter2!")));
    assert.equal(held, "hunter2!");
    if (later) held = later;
    clock.advance(30_000);
    await flush();
    assert.equal(held, left);
  }
  await sensitive.copy(Buffer.from("first"));
  clock.advance(29_000);
  await Promise.all([sensitive.copy(Buffer.from("second")), clock.advance(1_000)]);
  await flush();
  assert.equal(held, "second", "the timer of the first copy leaves the second");
  await Promise.all([sensitive.copy(Buffer.from("third")), sensitive.clear()]);
  assert.equal(held, "", "a quit clears a copy that is still being written");
  clipboard.readText = async () => { throw new Error("busy"); };
  await sensitive.copy(Buffer.from("fourth"));
  await sensitive.clear();
  assert.equal(held, "");
  const { write } = clipboard;
  clipboard.write = async () => { throw new Error("busy"); };
  assert.equal(await sensitive.copy(Buffer.from("fifth")), false);
  clipboard.readText = () => new Promise(() => undefined);
  let land = () => {};
  clipboard.write = (items) => { void write(items); return new Promise((resolve) => { land = resolve; }); };
  const stuck = sensitive.copy(Buffer.from("sixth"));
  await flush();
  clock.advance(5_000);
  assert.deepEqual([await stuck, held], [false, "sixth"]);
  clock.advance(30_000);
  await flush();
  clock.advance(5_000);
  await flush();
  assert.equal(held, "", "a call that hangs does not hold back the clear");
  clipboard.readText = async () => held;
  clipboard.write = write;
  await sensitive.copy(Buffer.from("seventh"));
  held = "sixth";
  land();
  await flush();
  assert.equal(held, "", "a write that lands after its clear is cleared at once");
});
