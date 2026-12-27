// @vitest-environment jsdom
// The rail, pins and layout a person set stay through a desktop host restart (the host issues a new UI token per server
// start, and may move port) and an app update (a cold load), and never cross a sign-out or an account change.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountCodec.ts";
import type { UiState } from "./uiState.ts";

type Modules = {
  provider: typeof import("../host/HostProvider.tsx");
  identity: typeof import("../host/hostIdentity.ts");
  ui: typeof import("./sessionUiStore.ts");
};

/** A fresh module graph is a fresh renderer: an app restart or update keeps only localStorage. */
async function renderer(): Promise<Modules> {
  vi.resetModules();
  return {
    provider: await import("../host/HostProvider.tsx"),
    identity: await import("../host/hostIdentity.ts"),
    ui: await import("./sessionUiStore.ts"),
  };
}

/** A desktop preload whose host can restart with a new token and port. */
function desktopHost(first: DesktopHostEndpoint) {
  let endpoint = first;
  const listeners = new Set<(next: DesktopHostEndpoint) => void>();
  window.goat2Host = {
    wsUrl: first.wsUrl, token: first.token,
    getHostEndpoint: () => endpoint,
    onHostEndpointChanged: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
  };
  return {
    restart(next: DesktopHostEndpoint) {
      endpoint = next;
      for (const listener of [...listeners]) listener(next);
    },
  };
}

const run = (port: number, token: string): DesktopHostEndpoint => ({ wsUrl: `ws://127.0.0.1:${port}/ws`, token, status: "ready" });
const httpOf = (endpoint: DesktopHostEndpoint) => ({ baseUrl: endpoint.wsUrl!.replace("ws://", "http://").replace("/ws", ""), token: endpoint.token! });

const prefs: Partial<UiState> = {
  railPrefs: { order: ["memory", "decisions"], shown: ["scheduled"], hidden: ["usage", "terminals"] },
  railBots: ["scout"],
  pinned: ["main", "scout"],
};
const kept = (state: UiState) => ({ railPrefs: state.railPrefs, railBots: state.railBots, pinned: state.pinned });

/** The host's own account answer "nobody is signed in", as the account store hands it over. */
function signedOut(m: Modules, config: { baseUrl: string; token: string }) {
  const snapshot = (data: unknown) => ({ fakeMode: null, data }) as unknown as CloudAccountStoreSnapshot;
  m.identity.syncHostAccount(snapshot(null), snapshot({ authenticated: false }), () => config);
}

function open(m: Modules, endpoint: DesktopHostEndpoint, account: string, search = "") {
  m.identity.confirmHostAccount(httpOf(endpoint), account);
  const host = m.provider.createHostFromLocation({ search, pathname: "/" } as Location)!;
  const session = host.localSession!;
  const stop = session.subscribe(() => {});
  const client = () => session.getSnapshot().client;
  return { client, store: () => m.ui.sessionUiStore(client(), {}, null), close: () => { stop(); client().close(); host.client.close(); } };
}

afterEach(() => {
  window.dispatchEvent(new Event("pagehide"));
  delete window.goat2Host;
  localStorage.clear();
});

describe("session UI store across host restarts and account boundaries", () => {
  it("keeps rail prefs, rail bots and pins when the running app's host restarts with a new token and port", async () => {
    const m = await renderer();
    const desktop = desktopHost(run(4100, "run-1-fixture"));
    const session = open(m, run(4100, "run-1-fixture"), "owner");
    try {
      expect(session.client().storageScope).not.toMatch(/^volatile:/);
      session.store().set(prefs);
      const before = session.client();
      desktop.restart(run(4200, "run-2-fixture"));
      // The new credential is not trusted until the host answers for the same account.
      expect(session.client()).not.toBe(before);
      expect(session.client().storageScope).toMatch(/^volatile:/);
      m.identity.confirmHostAccount(httpOf(run(4200, "run-2-fixture")), "owner");
      expect(session.client().storageScope).not.toMatch(/^volatile:/);
      expect(kept(session.store().get())).toEqual(prefs);
    } finally {
      session.close();
    }
  });

  it("keeps them through an app restart or update (a cold renderer) whose host has a new token", async () => {
    const first = await renderer();
    desktopHost(run(4100, "before-update-fixture"));
    const before = open(first, run(4100, "before-update-fixture"), "owner");
    before.store().set(prefs);
    window.dispatchEvent(new Event("pagehide"));
    before.close();

    const next = await renderer();
    desktopHost(run(4100, "after-update-fixture"));
    const after = open(next, run(4100, "after-update-fixture"), "owner");
    try {
      expect(kept(after.store().get())).toEqual(prefs);
    } finally {
      after.close();
    }
  });

  it("leaves another browser tab's owner on another host alone when this tab gets a signed-out answer", async () => {
    const endpointA = run(4100, "tab-a-fixture");
    const tabA = await renderer();
    const a = open(tabA, endpointA, "owner", `?host=${endpointA.wsUrl}&token=${endpointA.token}`);
    try {
      a.store().set(prefs);
      const generation = localStorage.getItem("goat2.session-generation.v1");
      const scopeA = tabA.identity.hostUiScope(false, endpointA.wsUrl, endpointA.token);
      expect(scopeA).not.toBeNull();
      // A second tab opens host B, whose account answer is "signed out".
      const tabB = await renderer();
      signedOut(tabB, httpOf(run(4200, "tab-b-fixture")));
      expect(localStorage.getItem("goat2.session-generation.v1")).toBe(generation);
      expect(tabA.identity.hostUiScope(false, endpointA.wsUrl, endpointA.token)).toBe(scopeA);
      expect(kept(a.store().get())).toEqual(prefs);
    } finally {
      a.close();
    }
  });

  it("does not bring them back after a signed-out answer to a cold renderer, even for the same account", async () => {
    const first = await renderer();
    desktopHost(run(4100, "before-sign-out-fixture"));
    const before = open(first, run(4100, "before-sign-out-fixture"), "owner");
    before.store().set(prefs);
    window.dispatchEvent(new Event("pagehide"));
    before.close();

    // The person signed out while the app was closed: the next renderer's first answer is "signed out".
    const next = await renderer();
    const endpoint = run(4100, "after-sign-out-fixture");
    desktopHost(endpoint);
    signedOut(next, httpOf(endpoint));
    const after = open(next, endpoint, "owner");
    try {
      expect(after.client().storageScope).not.toMatch(/^volatile:/);
      expect(kept(after.store().get())).toEqual({ railPrefs: undefined, railBots: [], pinned: [] });
    } finally {
      after.close();
    }
  });

  it("isolates another account and a sign-out on the same endpoint", async () => {
    const m = await renderer();
    const endpoint = run(4100, "account-fixture");
    desktopHost(endpoint);
    const session = open(m, endpoint, "owner");
    try {
      session.store().set(prefs);
      m.identity.confirmHostAccount(httpOf(endpoint), "someone-else");
      expect(kept(session.store().get())).toEqual({ railPrefs: undefined, railBots: [], pinned: [] });
      m.identity.confirmHostAccount(httpOf(endpoint), "owner");
      session.store().set(prefs);
      m.identity.invalidateAccount();
      expect(session.client().storageScope).toMatch(/^volatile:/);
      // A volatile owner keeps nothing.
      session.store().set(prefs);
      window.dispatchEvent(new Event("pagehide"));
      expect(Object.keys(localStorage).filter((key) => key.startsWith("goat2.ui.")).length).toBe(2);
      m.identity.confirmHostAccount(httpOf(endpoint), "owner");
      expect(kept(session.store().get())).toEqual({ railPrefs: undefined, railBots: [], pinned: [] });
    } finally {
      session.close();
    }
  });

  it("adopts the owner's state from its current per-run key and removes only that key", async () => {
    const m = await renderer();
    const endpoint = run(4100, "per-run-fixture");
    desktopHost(endpoint);
    const session = open(m, endpoint, "owner");
    try {
      localStorage.setItem(`goat2.ui.v2.${session.client().storageScope}`, JSON.stringify({ ...prefs, threadId: "t-1" }));
      localStorage.setItem("goat2.ui.v2.orphan-from-an-earlier-host-run", JSON.stringify({ pinned: ["stale"] }));
      localStorage.setItem("goat2.ui.v1", JSON.stringify({ pinned: ["shared"] }));
      const state = session.store().get();
      expect(kept(state)).toEqual(prefs);
      expect(state.threadId).toBe("t-1");
      expect(Object.keys(localStorage).filter((key) => key.startsWith("goat2.ui.v2.") || key === "goat2.ui.v1"))
        .toEqual(["goat2.ui.v2.orphan-from-an-earlier-host-run"]);
    } finally {
      session.close();
    }
  });

  it("hands only account-free layout from the pre-#6023 shared key, once, to the first verified owner", async () => {
    localStorage.setItem("goat2.ui.v1", JSON.stringify({ ...prefs, sidebarOpen: false, threadId: "t-shared", mode: "threads" }));
    const m = await renderer();
    const endpoint = run(4100, "shared-fixture");
    desktopHost(endpoint);
    const session = open(m, endpoint, "owner");
    try {
      const state = session.store().get();
      // The shared key names no owner: its rail destinations and pane layout go, its pins and rail bots do not.
      expect(kept(state)).toEqual({ railPrefs: prefs.railPrefs, railBots: [], pinned: [] });
      expect(state.sidebarOpen).toBe(false);
      expect(state.threadId).toBeNull();
      expect(state.mode).toBe("bots");
      expect(localStorage.getItem("goat2.ui.v1")).toBeNull();
      m.identity.confirmHostAccount(httpOf(endpoint), "someone-else");
      expect(kept(session.store().get())).toEqual({ railPrefs: undefined, railBots: [], pinned: [] });
    } finally {
      session.close();
    }
  });

  it("fences cards, the outbox and the per-run UI key too when the cold signed-out host kept its credential", async () => {
    const endpoint = run(4100, "kept-credential-fixture");
    const first = await renderer();
    desktopHost(endpoint);
    const before = open(first, endpoint, "owner");
    const priorScope = before.client().storageScope!;
    localStorage.setItem(`goat2.ui.v2.${priorScope}`, JSON.stringify(prefs));
    before.close();

    const next = await renderer();
    desktopHost(endpoint);
    signedOut(next, httpOf(endpoint));
    const after = open(next, endpoint, "owner");
    try {
      expect(after.client().storageScope).not.toMatch(/^volatile:/);
      expect(after.client().storageScope).not.toBe(priorScope);
      expect(kept(after.store().get())).toEqual({ railPrefs: undefined, railBots: [], pinned: [] });
    } finally {
      after.close();
    }
  });

  it("ends a window's owner when another window fences the same host", async () => {
    const endpoint = run(4100, "fence-event-fixture");
    const windowA = await renderer();
    desktopHost(endpoint);
    const a = open(windowA, endpoint, "owner");
    try {
      const windowB = await renderer();
      signedOut(windowB, httpOf(endpoint));
      const fence = Object.keys(localStorage).find((key) => key.startsWith("goat2.ui-fence.v1."))!;
      expect(fence).toBeDefined();
      window.dispatchEvent(new StorageEvent("storage", { key: fence, newValue: localStorage.getItem(fence) }));
      expect(a.client().storageScope).toMatch(/^volatile:/);
    } finally {
      a.close();
    }
  });

  it("keeps nothing when the fence cannot be written", async () => {
    const endpoint = run(4100, "quota-fixture");
    const m = await renderer();
    desktopHost(endpoint);
    const write = Storage.prototype.setItem;
    const refuse = vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, key: string, value: string) {
      if (key.startsWith("goat2.ui-fence.v1.")) throw new DOMException("full", "QuotaExceededError");
      write.call(this, key, value);
    });
    try {
      signedOut(m, httpOf(endpoint));
    } finally {
      refuse.mockRestore();
    }
    const session = open(m, endpoint, "owner");
    try {
      expect(session.client().storageScope).toMatch(/^volatile:/);
    } finally {
      session.close();
    }
  });

  it("fences nothing for a refused or missing credential (a reloaded ?host= page whose token was scrubbed)", async () => {
    const endpoint = run(4100, "refused-fixture");
    const tabA = await renderer();
    const a = open(tabA, endpoint, "owner", `?host=${endpoint.wsUrl}&token=${endpoint.token}`);
    try {
      a.store().set(prefs);
      const scope = a.client().storageScope;
      const tabB = await renderer();
      // The account store's 401/403 path, and an answer read without any credential.
      tabB.identity.confirmHostAccount(httpOf(endpoint), null);
      signedOut(tabB, { baseUrl: httpOf(endpoint).baseUrl, token: "" });
      expect(Object.keys(localStorage).filter((key) => key.startsWith("goat2.ui-fence.v1."))).toEqual([]);
      expect(tabA.identity.hostStorageScope(false, endpoint.wsUrl, endpoint.token)).toBe(scope);
      expect(kept(a.store().get())).toEqual(prefs);
    } finally {
      a.close();
    }
  });
});
