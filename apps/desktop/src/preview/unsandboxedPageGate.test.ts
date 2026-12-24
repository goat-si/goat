import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { attachAgentEgressGuard, type GuardableSession } from "./automation/egressGuard.ts";
import { createUnsandboxedPageGate, SANDBOX_OFF_ERROR, type UnsandboxedPageGateDeps } from "./unsandboxedPageGate.ts";

type Listener = (details: Electron.OnBeforeRequestListenerDetails, callback: (response: Electron.CallbackResponse) => void) => void;

function fakeSession() {
  let listener: Listener | undefined;
  const cleared: unknown[] = [];
  const session = {
    webRequest: { onBeforeRequest: (next: Listener | null) => { listener = next ?? undefined; } },
    clearStorageData: async (options: unknown) => { cleared.push(options); },
  };
  let id = 0;
  return {
    session: session as unknown as GuardableSession & { clearStorageData(options: { storages: ["serviceworkers"] }): Promise<void> },
    cleared,
    listening: () => listener !== undefined,
    request: (url: string, over: { resourceType?: string; webContentsId?: number } = {}) =>
      new Promise<boolean>((resolve) => {
        assert.ok(listener, "no request listener");
        listener({ id: ++id, url, resourceType: "mainFrame", webContentsId: 7, ...over } as never, (response) => resolve(response.cancel !== true));
      }),
  };
}

function setup(over: Partial<UnsandboxedPageGateDeps> & { allowed?: boolean } = {}) {
  let allowed = over.allowed === true;
  const questions: PromiseWithResolvers<boolean>[] = [];
  const notices: Array<readonly [number, string]> = [];
  const lines: string[] = [];
  const guest = Object.assign(new EventEmitter(), { isDestroyed: () => false });
  const gate = createUnsandboxedPageGate({
    monitor: { externalPagesAllowed: async () => allowed, allowExternalPages: async () => { allowed = true; } },
    confirm: () => { const question = Promise.withResolvers<boolean>(); questions.push(question); return question.promise; },
    guest: (webContentsId) => (webContentsId === 7 ? guest : undefined),
    notice: (webContentsId, state) => { notices.push([webContentsId, state]); },
    log: (line) => { lines.push(line); },
    ...over,
  });
  return { gate, questions, notices, lines, guest, stored: () => allowed };
}

/** Lets every settled promise run its continuations. */
const settle = () => new Promise<void>((resolve) => { setImmediate(resolve); });

it("uses the failure name the web app explains", () => {
  const web = readFileSync(new URL("../../../web/src/browser/PreviewUnreachable.tsx", import.meta.url), "utf8");
  assert.match(web, new RegExp('SANDBOX_OFF_ERROR = "' + SANDBOX_OFF_ERROR + '"', "u"));
});

describe("external pages without Chromium's sandbox", () => {
  it("opens local pages and page parts without a question", async () => {
    const { gate, questions } = setup();
    const { session, request } = fakeSession();
    await gate.guardSession(session);
    for (const url of ["http://localhost:5173/", "http://127.0.0.1:3000/x", "http://[::1]:8080/", "https://app.localhost/", "goat2-local-preview://a/b"]) {
      assert.equal(await request(url), true, url);
    }
    assert.equal(await request("https://cdn.example/app.js", { resourceType: "script" }), true);
    assert.equal(questions.length, 0);
  });

  it("holds every external page until one question is answered, then stops asking", async () => {
    const { gate, questions, stored } = setup();
    const { session, request } = fakeSession();
    await gate.guardSession(session);
    let open = 0;
    const pages = ["https://example.com/", "http://192.168.1.4/", "https://localhost.example.com/"].map((url) =>
      request(url).then((ok) => { open += ok ? 1 : 0; }));
    await settle();
    assert.equal(questions.length, 1);
    assert.equal(open, 0, "a page opened before the answer");
    questions[0]!.resolve(true);
    await Promise.all(pages);
    assert.equal(open, 3);
    assert.equal(stored(), true);
    assert.equal(await request("https://example.org/"), true);
    assert.equal(questions.length, 1);
  });

  it("refuses the page on Cancel, says why in the tab, and asks again next time", async () => {
    const { gate, questions, guest, stored } = setup();
    const { session, request } = fakeSession();
    const failures: unknown[][] = [];
    guest.on("did-fail-load", (_event, ...rest) => failures.push(rest));
    await gate.guardSession(session);
    const page = request("https://example.com/a");
    await settle();
    questions[0]!.resolve(false);
    assert.equal(await page, false);
    assert.equal(stored(), false);
    assert.deepEqual(failures, [], "the failure must follow the end of the load");
    guest.emit("did-stop-loading");
    await settle();
    assert.deepEqual(failures, [[-20, SANDBOX_OFF_ERROR, "https://example.com/a", true]]);
    // The page itself, or an agent, tries again: refused without another dialog, until the person asks for a page.
    assert.equal(await request("https://example.com/a"), false);
    assert.equal(questions.length, 1);
    gate.personNavigated();
    const again = request("https://example.com/a");
    await settle();
    assert.equal(questions.length, 2);
    questions[1]!.resolve(true);
    assert.equal(await again, true);
  });

  it("does not mark a tab failed when it went somewhere else while the question was open", async () => {
    const { gate, questions, guest } = setup();
    const { session, request } = fakeSession();
    let failures = 0;
    guest.on("did-fail-load", () => { failures += 1; });
    await gate.guardSession(session);
    const page = request("https://example.com/");
    await settle();
    assert.equal(await request("http://localhost:5173/"), true);
    questions[0]!.resolve(false);
    assert.equal(await page, false);
    guest.emit("did-stop-loading");
    await settle();
    assert.equal(failures, 0);
  });

  // Electron calls a document in <object> or <embed> "object", and keeps that name for later navigation inside it.
  for (const resourceType of ["subFrame", "object"]) it("asks before an external " + resourceType + " on a local page, and leaves that page alone on Cancel", async () => {
    const { gate, questions, guest, notices } = setup();
    const { session, request } = fakeSession();
    let failures = 0;
    guest.on("did-fail-load", () => { failures += 1; });
    await gate.guardSession(session);
    assert.equal(await request("http://localhost:5173/"), true);
    const frame = request("https://ads.example/frame", { resourceType });
    await settle();
    assert.equal(questions.length, 1);
    questions[0]!.resolve(false);
    assert.equal(await frame, false);
    guest.emit("did-stop-loading");
    await settle();
    assert.equal(failures, 0);
    assert.deepEqual(notices, [[7, "waiting"], [7, "refused"]]);
  });

  it("does not mark the page that stayed when the held load was stopped before the answer", async () => {
    const { gate, questions, guest, notices } = setup();
    const { session, request } = fakeSession();
    let failures = 0;
    guest.on("did-fail-load", () => { failures += 1; });
    await gate.guardSession(session);
    const page = request("https://example.com/");
    await settle();
    guest.emit("did-stop-loading");
    questions[0]!.resolve(false);
    assert.equal(await page, false);
    // Something else on the page that stayed finishes loading.
    guest.emit("did-stop-loading");
    await settle();
    assert.equal(failures, 0);
    assert.deepEqual(notices, [[7, "waiting"]]);
    assert.equal(guest.listenerCount("did-stop-loading"), 0);
  });

  it("reports the failure after the tab's own listeners saw the load end", async () => {
    const { gate, questions, guest } = setup();
    const { session, request } = fakeSession();
    await gate.guardSession(session);
    const page = request("https://example.com/");
    await settle();
    const order: string[] = [];
    guest.on("did-stop-loading", () => order.push("tab"));
    guest.on("did-fail-load", () => order.push("failed"));
    questions[0]!.resolve(false);
    await page;
    guest.emit("did-stop-loading");
    await settle();
    assert.deepEqual(order, ["tab", "failed"]);
  });

  it("refuses when the question cannot be shown", async () => {
    const { gate, lines } = setup({ confirm: () => Promise.reject(new Error("no display")) });
    const { session, request } = fakeSession();
    await gate.guardSession(session);
    assert.equal(await request("https://example.com/"), false);
    assert.ok(lines.some((line) => /no display/u.test(line)));
  });

  it("tells the tab's agent that the page waits, also when the guest registers later, and that it was refused", async () => {
    const { gate, questions, notices } = setup();
    const { session, request } = fakeSession();
    await gate.guardSession(session);
    gate.guestRegistered(7);
    assert.deepEqual(notices, []);
    const page = request("https://example.com/");
    await settle();
    gate.guestRegistered(7);
    assert.deepEqual(notices, [[7, "waiting"], [7, "waiting"]]);
    questions[0]!.resolve(false);
    await page;
    assert.deepEqual(notices.at(-1), [7, "refused"]);
    gate.guestRegistered(7);
    assert.equal(notices.length, 3);
  });

  it("clears service workers, which answer pages past the request check, only while the answer is missing", async () => {
    const asking = fakeSession();
    await setup().gate.guardSession(asking.session);
    assert.deepEqual(asking.cleared, [{ storages: ["serviceworkers"] }]);
    const allowed = fakeSession();
    await setup({ allowed: true }).gate.guardSession(allowed.session);
    assert.deepEqual(allowed.cleared, []);
  });

  it("keeps the agent egress check: a blocked address never asks, an allowed one does", async () => {
    const { gate, questions } = setup();
    const { session, request } = fakeSession();
    await gate.guardSession(session);
    let address = "93.184.216.34";
    const agentGuest = Object.assign(new EventEmitter(), { id: 7, session, isDestroyed: () => false, getURL: () => "https://example.com/" });
    attachAgentEgressGuard(agentGuest as never, {
      isAgent: () => true,
      lookup: async (host: string) => [{ address: host === "lan.example" ? "10.0.0.5" : address, family: 4 }],
    });
    assert.equal(await request("http://lan.example/"), false);
    assert.equal(questions.length, 0);
    const page = request("https://example.com/next");
    while (questions.length === 0) await settle();
    // The name moves to a private address while the dialog is open: the answer does not carry the page past the agent check.
    address = "10.0.0.6";
    questions[0]!.resolve(true);
    assert.equal(await page, false);
    address = "93.184.216.34";
    assert.equal(await request("https://example.com/next"), true);
    assert.equal(questions.length, 1);
  });
});
