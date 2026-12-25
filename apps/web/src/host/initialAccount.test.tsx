// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import { CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY } from "../auth/cloudAuthGateSkipFlag.ts";
import { App } from "../App.tsx";
import { BootDisconnected } from "../app/workspaceParts.tsx";
import { DEFAULT_UI, UiStore } from "../ui-state/uiState.ts";
import { startThreadPopoutOutboxAdoption } from "../desktop/threadPopoutOutbox.ts";
import { createHostFromLocation, HostProvider, useClient } from "./HostProvider.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => {
  delete window.goat2Host;
  __resetCloudAccountStoreForTests();
  localStorage.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function editor(pathname: string) {
  const config = { baseUrl: "http://localhost:1", token: "local-fixture" };
  const pending = Promise.withResolvers<Response>();
  const fetchImpl = vi.fn(() => pending.promise);
  __resetCloudAccountStoreForTests({ config, fetchImpl });
  const socket = Promise.withResolvers<() => void>();
  vi.stubGlobal("fetch", async () => Response.json({ ticket: "fixture" }));
  vi.stubGlobal("WebSocket", class {
    static OPEN = 1;
    readyState = 0;
    onopen?: () => void;
    constructor() { socket.resolve(() => { this.readyState = 1; this.onopen?.(); }); }
    send() {}
    close() { this.readyState = 3; }
  });
  window.goat2Host = { wsUrl: "ws://localhost:1/ws", token: config.token };
  const host = createHostFromLocation({ pathname, search: "" } as Location)!;
  const container = document.createElement("div");
  const root = createRoot(container);
  const mounted: string[] = [];
  function Composer() {
    const client = useClient();
    mounted.push(client.storageScope ?? "");
    return <textarea />;
  }
  act(() => root.render(<HostProvider value={host}><Composer /></HostProvider>));
  return {
    host, mounted, fetchImpl, container,
    open: async () => { const connect = await socket.promise; act(connect); },
    confirm: () => act(async () => { pending.resolve(Response.json({ authenticated: true, account: { accountId: "first" } })); await pending.promise; }),
    close() { act(() => root.unmount()); host.localSession!.getSnapshot().client.close(); },
  };
}

it("socket first cannot mount an editable draft under a temporary identity", async () => {
  const app = editor("/");
  try {
    await app.open();
    expect(app.host.client.getSnapshot().connection).toBe("open");
    expect(app.mounted).toEqual([]);
    await app.confirm();
    expect(app.container.querySelector("textarea")).not.toBeNull();
    expect(app.mounted.every((key) => key.length > 0 && !key.startsWith("volatile:"))).toBe(true);
  } finally { app.close(); }
});

it("a cold popout verifies the owner and the main window adopts its encrypted offline queue after close", async () => {
  const popout = editor("/popout/thread/t");
  try {
    expect(popout.fetchImpl).toHaveBeenCalledTimes(1);
    await popout.confirm();
    const owner = popout.host.localSession!.getSnapshot().client;
    expect(owner.storageScope).not.toMatch(/^volatile:/);
    act(() => { owner.sendMessage({ threadId: "t" }, "held in popout", "followup"); });
    expect(JSON.stringify(localStorage)).not.toContain("held in popout");
  } finally { popout.close(); }
  const main = createHostFromLocation({ pathname: "/", search: "" } as Location)!;
  const stop = startThreadPopoutOutboxAdoption(main.client, { open: vi.fn(), close: vi.fn(), dock: vi.fn(), list: async () => [] });
  try {
    await Promise.resolve();
    expect(main.client.getSnapshot().outbox.map((entry) => entry.text)).toEqual(["held in popout"]);
  } finally { stop(); main.client.close(); }
});

it("does not allow edits while the preload is still waiting for its first endpoint", async () => {
  const config = { wsUrl: "ws://localhost:2/ws", token: "fixture-ready" };
  const listeners = new Set<(value: typeof config) => void>();
  let ready = false;
  const pending = Promise.withResolvers<Response>();
  __resetCloudAccountStoreForTests({ fetchImpl: () => pending.promise });
  vi.stubGlobal("fetch", () => new Promise<Response>(() => {}));
  window.goat2Host = {
    wsUrl: null, token: null,
    getHostEndpoint: () => ready ? config : { wsUrl: null, token: null, status: "pending" },
    onHostEndpointChanged: (cb) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
  };
  const host = createHostFromLocation()!;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(<HostProvider value={host}><textarea /></HostProvider>));
    expect(container.querySelector("textarea")).toBeNull();
    act(() => { ready = true; for (const cb of [...listeners]) cb(config); });
    expect(container.querySelector("textarea")).toBeNull();
    await act(async () => { pending.resolve(Response.json({ authenticated: true, account: { accountId: "desktop" } })); });
    expect(container.querySelector("textarea")).not.toBeNull();
  } finally {
    act(() => root.unmount());
    host.localSession?.getSnapshot().client.close();
  }
});

it("starts B's own read while A's background refresh is still in flight", async () => {
  const { refreshCloudAccountStatus, useCloudAccountStore } = await import("../auth/cloudAccountClient.ts");
  function Observer() { useCloudAccountStore(); return null; }
  let endpoint = { wsUrl: "ws://localhost:3/ws", token: "fixture-a" };
  const listeners = new Set<(value: typeof endpoint) => void>();
  const a = Promise.withResolvers<Response>();
  const b = Promise.withResolvers<Response>();
  const status = (accountId: string) => Response.json({ authenticated: true, account: { accountId } });
  const fetchImpl = vi.fn<typeof fetch>().mockResolvedValueOnce(status("a")).mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
  __resetCloudAccountStoreForTests({ fetchImpl });
  vi.stubGlobal("fetch", () => new Promise<Response>(() => {}));
  window.goat2Host = {
    ...endpoint, getHostEndpoint: () => endpoint,
    onHostEndpointChanged(cb) { listeners.add(cb); return () => { listeners.delete(cb); }; },
  };
  const host = createHostFromLocation()!;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<><Observer /><HostProvider value={host}><textarea /></HostProvider></>));
    expect(container.querySelector("textarea")).not.toBeNull();
    const refresh = refreshCloudAccountStatus({ silent: true });
    act(() => {
      endpoint = { wsUrl: "ws://localhost:4/ws", token: "fixture-b" };
      for (const cb of [...listeners]) cb(endpoint);
    });
    expect(container.querySelector("textarea")).toBeNull();
    expect(fetchImpl).toHaveBeenCalledTimes(3);
    await act(async () => { b.resolve(status("b")); });
    const owner = host.localSession!.getSnapshot().client;
    expect(owner.storageScope).not.toMatch(/^volatile:/);
    expect(container.querySelector("textarea")).not.toBeNull();
    await act(async () => { a.resolve(status("a")); await refresh; });
    expect(host.localSession!.getSnapshot().client).toBe(owner);
  } finally {
    act(() => root.unmount());
    host.localSession?.getSnapshot().client.close();
  }
});

type Endpoint = { wsUrl: string; token: string };
const penDown = () => Response.json({ error: "pen_unavailable", message: "Pen is not running." }, { status: 503 });
const signedOut = () => Response.json({ authenticated: false, authGateRequired: true, status: "anonymous", loginUrl: "https://auth.trygoat.ai", providers: { google: "enabled", github: "disabled" }, account: null, earlyAccess: null });

/** A desktop window whose host answers its account reads with `answer`; `push` is the preload's endpoint change. */
async function desktopWindow(answer: (read: number, url: string, token: string) => Response | Promise<Response>, options: { chosenLocal: boolean; app?: boolean; olderPreload?: boolean }) {
  vi.useFakeTimers();
  if (options.chosenLocal) localStorage.setItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY, "1");
  const reads: string[] = [];
  const fetchImpl = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
    const token = String((init?.headers as Record<string, string>).Authorization);
    reads.push(String(url) + " " + token);
    return answer(reads.length, String(url), token);
  });
  __resetCloudAccountStoreForTests({ fetchImpl: fetchImpl as unknown as typeof fetch });
  vi.stubGlobal("fetch", () => new Promise<Response>(() => {}));
  const reload = vi.fn();
  const real = window.location;
  vi.stubGlobal("location", { href: real.href, origin: real.origin, protocol: real.protocol, host: real.host, hostname: real.hostname, port: real.port, pathname: "/", search: "", hash: "", assign: () => {}, replace: () => {}, reload });
  if (typeof window.matchMedia !== "function") vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, onchange: null, addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {}, dispatchEvent: () => true }));
  let endpoint: Endpoint = { wsUrl: "ws://localhost:5/ws", token: "first" };
  const listeners = new Set<(value: Endpoint) => void>();
  window.goat2Host = options.olderPreload ? { ...endpoint } : {
    ...endpoint, getHostEndpoint: () => endpoint,
    onHostEndpointChanged(cb) { listeners.add(cb); return () => { listeners.delete(cb); }; },
  };
  const host = createHostFromLocation()!;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const ui = new UiStore({ ...DEFAULT_UI, mode: "threads" }, null);
  await act(async () => root.render(<HostProvider value={host} offline={<BootDisconnected />}>{options.app ? <App ui={ui} scene={null} /> : <textarea />}</HostProvider>));
  return {
    reads, reload,
    inside: () => container.querySelector(options.app ? "[data-shell-workspace]" : "textarea") !== null,
    /** The person can use the workspace: it is drawn and no sign-in gate holds it. */
    pastTheGate: () => container.querySelector("[data-shell-workspace]:not([inert])") !== null,
    gate: () => container.querySelector("[data-cloud-auth-gate]"),
    /** The gate is a chunk of its own, so its arrival takes real time. */
    async gateShown() { vi.useRealTimers(); await vi.waitFor(() => expect(container.querySelector("[data-cloud-auth-gate]")).not.toBeNull(), { timeout: 10_000 }); },
    wait: (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); }),
    retry: () => act(async () => { container.querySelector<HTMLButtonElement>("[data-boot-retry]")!.click(); }),
    push: (next: Endpoint) => act(async () => { endpoint = next; for (const cb of [...listeners]) cb(next); }),
    close() { act(() => root.unmount()); host.localSession?.getSnapshot().client.close(); container.remove(); },
  };
}

it("lets a person who chose to go on locally in at once while Pen is not running, and reads the account behind it", async () => {
  const page = await desktopWindow((read) => read < 3 ? penDown() : signedOut(), { chosenLocal: true, app: true });
  try {
    await page.wait(0);
    expect(page.pastTheGate()).toBe(true);
    expect(page.reads).toHaveLength(1);
    await page.wait(5_000);
    expect(page.reads).toHaveLength(3);
    expect(page.pastTheGate()).toBe(true);
    expect(page.gate()).toBeNull();
  } finally { page.close(); }
});

it("does not make a person who chose to go on locally wait for a Pen that does not answer", async () => {
  const page = await desktopWindow(() => new Promise<Response>(() => {}), { chosenLocal: true });
  try {
    await page.wait(1_000);
    expect(page.inside()).toBe(true);
  } finally { page.close(); }
});

it("never lets a signed-out person who did not choose local use past the gate, however long Pen is down or often they retry", async () => {
  const page = await desktopWindow(() => penDown(), { chosenLocal: false, app: true });
  try {
    for (let second = 0; second < 60; second++) {
      expect(page.pastTheGate(), second + " s").toBe(false);
      if (second % 4 === 3 && !page.inside()) await page.retry();
      await page.wait(1_000);
    }
    expect(page.pastTheGate()).toBe(false);
    await page.gateShown();
    expect(page.pastTheGate()).toBe(false);
  } finally { page.close(); }
});

it("puts the gate before a signed-out person who did not choose local use, as soon as Pen answers", async () => {
  const page = await desktopWindow((read) => read === 1 ? penDown() : signedOut(), { chosenLocal: false, app: true });
  try {
    expect(page.inside()).toBe(false);
    await page.wait(2_000);
    await page.wait(50);
    expect(page.pastTheGate()).toBe(false);
    await page.gateShown();
    expect(page.pastTheGate()).toBe(false);
  } finally { page.close(); }
});

it("asks again at once and in place on the desktop, without starting the whole wait again", async () => {
  const page = await desktopWindow(() => penDown(), { chosenLocal: false });
  try {
    await page.wait(15_000);
    const before = page.reads.length;
    await page.retry();
    expect(page.reload).not.toHaveBeenCalled();
    expect(page.reads).toHaveLength(before + 1);
    expect(page.inside()).toBe(false);
    // Untouched, the wait ends after 2 + 3 + 5 + 8 + 10 = 28 s; a retry never makes it longer.
    await page.wait(13_000);
    expect(page.inside()).toBe(true);
  } finally { page.close(); }
});

it("does not count a retry as one of the wait's own attempts, however often the person clicks", async () => {
  const page = await desktopWindow(() => penDown(), { chosenLocal: false, app: true });
  try {
    await page.wait(15_000);
    for (let click = 0; click < 6; click++) await page.retry();
    await page.wait(12_000);
    expect(page.gate()).toBeNull();
    expect(page.inside()).toBe(false);
    await page.wait(1_000);
    expect(page.inside()).toBe(true);
  } finally { page.close(); }
});

it("keeps the wait's own end when the question of a click never comes back", async () => {
  let clicked = false;
  const page = await desktopWindow(() => {
    if (!clicked) return penDown();
    clicked = false;
    return new Promise<Response>(() => {});
  }, { chosenLocal: false });
  try {
    await page.wait(12_000);
    clicked = true;
    await page.retry();
    await page.wait(15_000);
    expect(page.inside()).toBe(false);
    await page.wait(1_000);
    expect(page.inside()).toBe(true);
  } finally { page.close(); }
});

it("takes the answer of the wait's own slow question although the person clicked meanwhile", async () => {
  const slow = Promise.withResolvers<Response>();
  const page = await desktopWindow((read) => read === 1 ? slow.promise : new Promise<Response>(() => {}), { chosenLocal: false });
  try {
    await page.wait(1_000);
    await page.retry();
    await act(async () => { slow.resolve(signedOut()); });
    expect(page.inside()).toBe(true);
  } finally { page.close(); }
});

it("goes on after a click when the wait's own question never comes back", async () => {
  const page = await desktopWindow((read) => read === 1 ? new Promise<Response>(() => {}) : penDown(), { chosenLocal: false });
  try {
    await page.wait(1_000);
    await page.retry();
    await page.wait(28_000);
    expect(page.inside()).toBe(true);
  } finally { page.close(); }
});

it("goes on at once when a retry gets the answer, and asks no more", async () => {
  let up = false;
  const page = await desktopWindow(() => up ? signedOut() : penDown(), { chosenLocal: false });
  try {
    await page.wait(12_000);
    up = true;
    await page.retry();
    expect(page.inside()).toBe(true);
    const reads = page.reads.length;
    await page.wait(20_000);
    expect(page.reads).toHaveLength(reads);
  } finally { page.close(); }
});

it.each([
  ["keeps a person who chose local use inside", true],
  ["keeps the app closed for a person who never chose it", false],
])("%s when a sign-in starts while the first read is open", async (_name, chosenLocal) => {
  const login = { provider: "google", deviceCode: "d", userCode: "U", verificationUri: "https://example.test", intervalSec: 5, expiresAtMs: Date.now() + 600_000 };
  const page = await desktopWindow((_read, url) => url.endsWith("/status") ? penDown() : Response.json(login), { chosenLocal, app: !chosenLocal });
  // Behind the app's own sign-in gate nobody who did not choose local use gets in, also after the wait.
  const inside = () => chosenLocal ? page.inside() : page.pastTheGate();
  try {
    await page.wait(1_000);
    expect(inside()).toBe(chosenLocal);
    const { beginCloudSignIn } = await import("../auth/cloudAccountClient.ts");
    await act(async () => { await beginCloudSignIn("google"); });
    expect(localStorage.getItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY)).toBeNull();
    for (let second = 0; second < 20; second++) {
      expect(inside(), second + " s").toBe(chosenLocal);
      await page.wait(1_000);
    }
  } finally { page.close(); }
});

it("retries against the port and token of a host that was started again", async () => {
  const page = await desktopWindow(() => penDown(), { chosenLocal: false });
  try {
    await page.wait(1_000);
    await page.push({ wsUrl: "ws://localhost:6/ws", token: "second" });
    await page.retry();
    expect(page.reload).not.toHaveBeenCalled();
    expect(page.reads.at(-1)).toBe("http://localhost:6/api/account/status Bearer second");
    expect(page.reads.filter((read) => read.includes("second"))).toHaveLength(2);
  } finally { page.close(); }
});

it("still reloads with an older desktop preload, which tells the page of a new port or token only on a load", async () => {
  const page = await desktopWindow(() => penDown(), { chosenLocal: false, olderPreload: true });
  try {
    await page.retry();
    expect(page.reload).toHaveBeenCalledTimes(1);
    expect(page.reads).toHaveLength(1);
  } finally { page.close(); }
});
