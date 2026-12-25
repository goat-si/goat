// @vitest-environment jsdom
// Someone who chose to use the desktop app without signing in keeps what they typed in a place of its own. It opens only
// on the host's own answer that nobody is signed in, together with that choice, and never mixes with an account.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EDITOR_THREAD, openEditor, renderer, RestartableHost, type AccountAnswer, type Renderer } from "../test/restartableHost.tsx";

vi.setConfig({ testTimeout: 30_000 });

const CHOICE = "goat2.authGate.skippedLocal";
let host: RestartableHost;
const open: Array<{ close(): void }> = [];

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  host = new RestartableHost();
  host.account = null;
});
afterEach(() => {
  for (const window_ of open.splice(0)) window_.close();
  delete window.goat2Host;
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const editor = (m: Renderer, options?: Parameters<typeof openEditor>[3]) => openEditor(m, host, open, options);
/** The person chooses to go on without signing in. */
const choose = async (m: Renderer, app: { pass(ms?: number): Promise<void> }) => {
  act(() => { m.account.skipCloudAuthGateLocally(); });
  await app.pass();
};
/** The host says who is signed in now, as after a sign-in or sign-out done here. */
const answer = async (m: Renderer, app: { pass(ms?: number): Promise<void> }, account: string | null) => {
  host.account = account;
  const status = account === null ? { authenticated: false } : { authenticated: true, account: { accountId: account } };
  act(() => { m.account.applyCloudAccountStatusUpdate(m.account.parseCloudAccountStatus(status)!); });
  await app.pass(1_000);
};
/** A started app of someone who chose local use. */
async function localUse() {
  host.start();
  const m = await renderer();
  const app = await editor(m, { children: <m.pending.OwnerPendingNotice /> });
  await choose(m, app);
  return { m, app };
}
const quit = (app: { close(): void }) => { app.close(); host.stop(); };

describe("text of someone who uses the desktop app without signing in", () => {
  it("stays through closing the window, a reload, a quit, an update and a host restart", async () => {
    const { app } = await localUse();
    app.type("signed-out text");
    host.stop();
    host.start();
    await app.pass(2_000);
    expect(app.field()?.value).toBe("signed-out text");
    app.close();
    // A reload: the same host goes on.
    const reloaded = await editor(await renderer());
    expect(reloaded.field()?.value).toBe("signed-out text");
    quit(reloaded);
    host.start();
    expect((await editor(await renderer())).field()?.value).toBe("signed-out text");
  });

  it("keeps the open thread and place in the app as well", async () => {
    const { m, app } = await localUse();
    const place = async (of: { client(): Parameters<typeof import("../ui-state/sessionUiStore.ts")["sessionUiStore"]>[0] }) =>
      (await import("../ui-state/sessionUiStore.ts")).sessionUiStore(of.client(), {}, null);
    (await place(app)).set({ mode: "threads", threadId: EDITOR_THREAD });
    host.stop();
    host.start();
    await app.pass(2_000);
    expect((await place(app)).get()).toMatchObject({ mode: "threads", threadId: EDITOR_THREAD });
    // Not in an account's window, nor the account's there afterwards.
    await answer(m, app, "someone");
    expect((await place(app)).get().threadId).not.toBe(EDITOR_THREAD);
    (await place(app)).set({ mode: "threads", threadId: "t-account" });
    await answer(m, app, null);
    expect((await place(app)).get().threadId).toBeNull();
    await choose(m, app);
    expect((await place(app)).get().threadId).toBe(EDITOR_THREAD);
  });

  it("keeps a half-written answer and the message set aside for it", async () => {
    const { app } = await localUse();
    const docks = await import("../dock/keptDocks.ts");
    const own = docks.dockKeys(app.client(), [undefined, EDITOR_THREAD]);
    docks.keepDock(own.key, { drafts: { "req-1": { cache: { customAnswer: "the staging cache" } } }, indexes: {}, message: "set aside", shownMode: "q" }, own.draftKey, null);
    quit(app);
    host.start();
    const next = await editor(await renderer());
    const later = await import("../dock/keptDocks.ts");
    const again = later.dockKeys(next.client(), [undefined, EDITOR_THREAD]);
    expect(later.keptDock(again.key, again.draftKey)).toMatchObject({ drafts: { "req-1": { cache: { customAnswer: "the staging cache" } } }, message: "set aside" });
  });

  it("sends the messages of a popout and the main window once each after a restart", async () => {
    const { m, app } = await localUse();
    const popout = await editor(m, { path: "/popout/thread/" + EDITOR_THREAD });
    host.stop();
    await app.pass();
    await popout.send("from the popout");
    await app.send("from the main window");
    host.start();
    await app.pass(3_000);
    expect(host.inputs.map((input) => input.text).sort()).toEqual(["from the main window", "from the popout"]);
    await app.pass(30_000);
    expect(host.inputs).toHaveLength(2);
  });

  it("sends what waited for the host once, in order, after a restart, and only when the host has answered", async () => {
    const { app } = await localUse();
    host.stop();
    await app.pass();
    await app.send("first");
    await app.send("second");
    host.account = "starting";
    host.start();
    await app.pass(60_000);
    expect(host.inputs).toEqual([]);
    expect(app.container.textContent).toContain("nobody is signed in");
    expect(app.container.textContent).not.toContain("account");
    host.account = null;
    await app.pass(15_000);
    expect(host.inputs.map((input) => input.text)).toEqual(["first", "second"]);
    await app.pass(60_000);
    expect(host.inputs).toHaveLength(2);
  });

  it("never mixes with an account, and is there again after signing out", async () => {
    const { m, app } = await localUse();
    app.type("signed-out text");
    host.stop();
    await app.pass();
    await app.send("waited signed out");
    host.account = "owner";
    host.start();
    await app.pass(2_000);
    expect(app.field()?.value).toBe("");
    expect(app.waiting()).toEqual([]);
    app.type("the account's text");
    await answer(m, app, null);
    // Signed out, and nothing chosen yet.
    expect(app.field()?.value).toBe("");
    await choose(m, app);
    expect(app.field()?.value).toBe("signed-out text");
    expect(app.waiting()).toEqual([]);
    quit(app);
    host.start();
    const next = await editor(await renderer());
    expect(next.field()?.value).toBe("signed-out text");
    expect(host.inputs).toEqual([]);
  });

  it("shows an account's text to nobody who chose local use after that account signed out", async () => {
    host.account = "owner";
    host.start();
    const m = await renderer();
    const app = await editor(m);
    app.type("the account's text");
    await answer(m, app, null);
    await choose(m, app);
    expect(app.field()?.value).toBe("");
    app.type("signed-out text");
    await answer(m, app, "owner");
    expect(app.field()?.value).toBe("");
  });

  it.each<[string, AccountAnswer]>([["503 while Pen starts", "starting"], ["a network error", "network-error"], ["no answer at all", "never"], ["a refused device", "refused"]])(
    "does not open for %s, and takes what was typed meanwhile once the host says that nobody is signed in", async (_name, silence) => {
      const { app } = await localUse();
      app.type("signed-out text");
      quit(app);
      host.account = silence;
      host.start();
      const next = await editor(await renderer());
      await next.pass(40_000);
      if (silence === "never") { expect(next.field()?.value ?? "").toBe(""); return; }
      expect(next.field()?.value).toBe("");
      if (silence === "refused") return;
      next.type("typed meanwhile");
      host.account = null;
      await next.pass(15_000);
      expect(next.field()?.value).toBe("signed-out text\n\ntyped meanwhile");
    });

  it("does not open without the choice, and takes what is in the window when the person chooses", async () => {
    const { app } = await localUse();
    app.type("signed-out text");
    quit(app);
    localStorage.removeItem(CHOICE);
    host.start();
    const m = await renderer();
    const next = await editor(m);
    expect(next.field()?.value).toBe("");
    next.type("typed signed out");
    await choose(m, next);
    expect(next.field()?.value).toBe("signed-out text\n\ntyped signed out");
  });

  it("does not open on an old process's answer when the choice comes after a host restart", async () => {
    const { app } = await localUse();
    app.type("signed-out text");
    quit(app);
    localStorage.removeItem(CHOICE);
    host.start();
    const m = await renderer();
    const next = await editor(m);
    host.stop();
    host.account = "starting";
    host.start();
    await next.pass(1_000);
    await choose(m, next);
    await next.pass(40_000);
    expect(next.field()?.value).toBe("");
    host.account = null;
    await next.pass(15_000);
    await act(async () => { await m.account.refreshCloudAccountStatus({ silent: true, immediate: true }); });
    await next.pass(1_000);
    expect(next.field()?.value).toBe("signed-out text");
  });

  it("stays in the window while a sign-in is only started, and gives way when the account is confirmed", async () => {
    const { m, app } = await localUse();
    app.type("signed-out text");
    const session = app.client().rendererSession;
    host.login = { deviceCode: "d", userCode: "U", verificationUri: "https://example.test", provider: "google", intervalSec: 5, expiresAtMs: Date.now() + 600_000 };
    await act(async () => { await m.account.beginCloudSignIn("google"); });
    // The host still says that nobody is signed in, while the person is at the provider's page.
    await act(async () => { await m.account.refreshCloudAccountStatus({ silent: true, immediate: true }); });
    await app.pass(1_000);
    expect(app.client().rendererSession).toBe(session);
    expect(app.field()?.value).toBe("signed-out text");
    await answer(m, app, "owner");
    expect(app.field()?.value).toBe("");
  });

  it("goes on when the host restarts while a sign-in is only started", async () => {
    const { m, app } = await localUse();
    app.type("signed-out text");
    host.login = { deviceCode: "d", userCode: "U", verificationUri: "https://example.test", provider: "google", intervalSec: 5, expiresAtMs: Date.now() + 600_000 };
    await act(async () => { await m.account.beginCloudSignIn("google"); });
    host.stop();
    await app.pass();
    await app.send("waited for the host");
    host.start();
    await app.pass(3_000);
    expect(app.field()?.value).toBe("signed-out text");
    expect(host.inputs.map((input) => input.text)).toEqual(["waited for the host"]);
    host.stop();
    host.account = "owner";
    await app.pass();
    await app.send("waited again");
    host.start();
    await app.pass(3_000);
    expect(app.field()?.value).toBe("");
    expect(host.inputs).toHaveLength(1);
  });

  it("does not open again by the choice alone once the host refused the token", async () => {
    const { m, app } = await localUse();
    app.type("signed-out text");
    host.login = { deviceCode: "d", userCode: "U", verificationUri: "https://example.test", provider: "google", intervalSec: 5, expiresAtMs: Date.now() + 600_000 };
    await act(async () => { await m.account.beginCloudSignIn("google"); });
    host.refuseToken();
    await app.pass(1_000);
    expect(app.field()?.value).toBe("");
    act(() => { m.account.skipCloudAuthGateLocally(); });
    expect(m.identity.hostAccountSuspected()).toBe(true);
    expect(app.field()?.value).toBe("");
    await app.pass(40_000);
    expect(app.client().getSnapshot().accessRefused).toBe("authentication");
    expect(app.field()?.value).toBe("");
    // The same process takes the token again and says itself that nobody is signed in.
    host.acceptAgain();
    await act(async () => { await m.account.refreshCloudAccountStatus({ silent: true, immediate: true }); });
    await app.pass(10_000);
    expect(app.field()?.value).toBe("signed-out text");
  });

  it("leaves an account's fence for the next signed-out answer, as without local use", async () => {
    host.account = "owner";
    host.start();
    const m = await renderer();
    const app = await editor(m);
    await answer(m, app, null);
    await choose(m, app);
    // Another window signs the account in, types and closes. The host is signed out where this window does not hear it.
    const other = await renderer();
    const config = { baseUrl: "http://127.0.0.1:4101", token: "run-4101" };
    const scope = (of: Renderer) => of.identity.hostUiScope(true, "ws://127.0.0.1:4101/ws", config.token);
    other.identity.confirmHostAccount(config, "owner");
    const earlier = scope(other);
    expect(earlier).not.toBeNull();
    app.type("signed-out text");
    await answer(m, app, null);
    expect(app.field()?.value).toBe("signed-out text");
    await answer(m, app, "owner");
    expect(scope(m)).not.toBeNull();
    expect(scope(m)).not.toBe(earlier);
  });

  it("is not there for a ?host= page", async () => {
    host.start();
    delete window.goat2Host;
    const path = "/?host=ws://127.0.0.1:5100/ws&token=page-a";
    const m = await renderer();
    const page = await editor(m, { path });
    page.type("typed on a page");
    const session = page.client().rendererSession;
    await choose(m, page);
    // The choice changes nothing there: the same workspace goes on with what was typed.
    expect(page.client().rendererSession).toBe(session);
    expect(page.field()?.value).toBe("typed on a page");
    expect(page.field()?.getAttribute("data-scope")).toMatch(/^volatile:/);
    page.close();
    expect((await editor(await renderer(), { path })).field()?.value).toBe("");
  });

  it("is kept from a window of this app when another one signs in and out", async () => {
    const { m, app } = await localUse();
    app.type("signed-out text");
    // The other window's sign-out moves the accounts' generation.
    localStorage.setItem("goat2.session-generation.v1", "another");
    act(() => { window.dispatchEvent(new StorageEvent("storage", { key: "goat2.session-generation.v1", newValue: "another" })); });
    await app.pass(1_000);
    expect(app.field()?.value).toBe("signed-out text");
    expect(m.identity.hostAccountSuspected()).toBe(false);
  });
});
