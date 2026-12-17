// @vitest-environment jsdom
// The rail, pins and layout a person set stay through a desktop host restart (the host issues a new UI token per server
// start, and may move port) and an app update (a cold load), and never cross a sign-out or an account change.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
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

function open(m: Modules, endpoint: DesktopHostEndpoint, account: string) {
  m.identity.confirmHostAccount(httpOf(endpoint), account);
  const host = m.provider.createHostFromLocation({ search: "", pathname: "/" } as Location)!;
  const session = host.localSession!;
  const stop = session.subscribe(() => {});
  const client = () => session.getSnapshot().client;
  return { client, store: () => m.ui.sessionUiStore(client(), {}, null), close: () => { stop(); client().close(); host.client.close(); } };
}

afterEach(() => {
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
      expect(Object.keys(localStorage).filter((key) => key.startsWith("goat2.ui.")).length).toBe(2);
      m.identity.confirmHostAccount(httpOf(endpoint), "owner");
      expect(kept(session.store().get())).toEqual({ railPrefs: undefined, railBots: [], pinned: [] });
    } finally {
      session.close();
    }
  });

  it("adopts the owner's state from its current per-run key and drops orphaned per-run keys", async () => {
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
      expect(Object.keys(localStorage).filter((key) => key.startsWith("goat2.ui.v2.") || key === "goat2.ui.v1")).toEqual([]);
    } finally {
      session.close();
    }
  });

  it("hands the pre-#6023 shared settings to the first verified owner only, without its navigation", async () => {
    localStorage.setItem("goat2.ui.v1", JSON.stringify({ ...prefs, sidebarOpen: false, threadId: "t-shared", mode: "threads" }));
    const m = await renderer();
    const endpoint = run(4100, "shared-fixture");
    desktopHost(endpoint);
    const session = open(m, endpoint, "owner");
    try {
      const state = session.store().get();
      expect(kept(state)).toEqual(prefs);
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
});
