// Security/sandbox guards for external pages when Chromium's sandbox is off.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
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
    request: (url: string, over: { resourceType?: string; webContentsId?: number } = {}) =>
      new Promise<boolean>((resolve) => {
        listener!({ id: ++id, url, resourceType: "mainFrame", webContentsId: 7, ...over } as never, (response) => resolve(response.cancel !== true));
      }),
  };
}

function setup(over: Partial<UnsandboxedPageGateDeps> & { allowed?: boolean } = {}) {
  let allowed = over.allowed === true;
  const questions: PromiseWithResolvers<boolean>[] = [];
  const guest = Object.assign(new EventEmitter(), { isDestroyed: () => false });
  const gate = createUnsandboxedPageGate({
    monitor: { externalPagesAllowed: async () => allowed, allowExternalPages: async () => { allowed = true; } },
    confirm: () => { const q = Promise.withResolvers<boolean>(); questions.push(q); return q.promise; },
    guest: (webContentsId) => (webContentsId === 7 ? guest : undefined),
    notice: () => undefined,
    log: () => undefined,
    ...over,
  });
  return { gate, questions, guest, stored: () => allowed };
}

const settle = () => new Promise<void>((resolve) => { setImmediate(resolve); });

describe("external pages without Chromium's sandbox", () => {
  it("allows local origins without asking, holds external pages/subFrames/objects until consented, and refuses on Cancel/error", async () => {
    const { gate, questions, guest, stored } = setup();
    const { session, request, cleared } = fakeSession();
    const failures: unknown[][] = [];
    guest.on("did-fail-load", (_e, ...rest) => failures.push(rest));
    await gate.guardSession(session);
    assert.deepEqual(cleared, [{ storages: ["serviceworkers"] }]);

    for (const url of ["http://localhost:5173/", "http://127.0.0.1:3000/x", "http://[::1]:8080/", "https://app.localhost/", "goat2-local-preview://a/b"]) {
      assert.equal(await request(url), true, url);
    }
    assert.equal(questions.length, 0);

    const page = request("https://example.com/a");
    const sub = request("https://ads.example/frame", { resourceType: "subFrame" });
    await settle();
    assert.equal(questions.length, 1);
    questions[0]!.resolve(false);
    assert.equal(await page, false);
    assert.equal(await sub, false);
    assert.equal(stored(), false);
    guest.emit("did-stop-loading");
    await settle();
    assert.deepEqual(failures, [[-20, SANDBOX_OFF_ERROR, "https://example.com/a", true]]);
    // Refuses again until person explicitly navigates.
    assert.equal(await request("https://example.com/a"), false);
    assert.equal(questions.length, 1);

    gate.personNavigated();
    const again = request("https://example.com/a");
    await settle();
    questions[1]!.resolve(true);
    assert.equal(await again, true);
    assert.equal(stored(), true);

    const failConfirm = setup({ confirm: () => Promise.reject(new Error("no display")) });
    const s2 = fakeSession();
    await failConfirm.gate.guardSession(s2.session);
    assert.equal(await s2.request("https://example.com/"), false);
  });

  it("enforces agent egress before prompting and re-checks DNS after consent", async () => {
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
    address = "10.0.0.6";
    questions[0]!.resolve(true);
    assert.equal(await page, false);
    address = "93.184.216.34";
    assert.equal(await request("https://example.com/next"), true);
  });
});
