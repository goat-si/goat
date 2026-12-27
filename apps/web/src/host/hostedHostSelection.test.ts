// @vitest-environment jsdom
// The hosted origin's boot (#7115): the sign-in code leaves the address before anything loads, and the page gets its one
// session controller, never the demo host.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const chunk = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock("../hosted/hostedChunks.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../hosted/hostedChunks.ts")>()),
  loadHostedSessionClient: chunk.load,
}));
vi.mock("./demoHost.ts", () => { throw new Error("the hosted origin must not load the demo host"); });

import { __resetHostedAuthStoreForTests, getHostedAuthSnapshot } from "../hosted/hostedAuth.ts";
import { hostedHttp, isHostedWeb, setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { captureLocationAuthToken, hostAuthToken, hostHttpBase, resetCapturedHostAuthTokenForTest } from "./hostHttpBase.ts";
import { createHostFromLocation, loadHostFromLocation } from "./HostProvider.tsx";

const hosted = (hash = "", search = "") =>
  ({ hostname: "app.trygoat.ai", pathname: "/", search, hash }) as unknown as Location;

beforeEach(() => {
  delete window.goat2Host;
  resetCapturedHostAuthTokenForTest();
  __resetHostedAuthStoreForTests();
  chunk.load.mockReset().mockImplementation(() => import("../hosted/hostedSessionClient.ts"));
});
afterEach(() => {
  delete window.goat2Host;
  resetCapturedHostAuthTokenForTest();
  setHostedHttpSource(null);
  vi.restoreAllMocks();
});

describe("a hosted origin's host", () => {
  it("is loaded, not created in place", () => {
    expect(createHostFromLocation(hosted())).toBeNull();
    expect(chunk.load).not.toHaveBeenCalled();
  });

  it("ignores ?host=, ?token=, and #token= on hosted origins before creating any local session", () => {
    const poisoned = hosted("#token=evil-frag", "?host=wss%3A%2F%2Fattacker.example%2Fws&token=evil-query");
    expect(createHostFromLocation(poisoned)).toBeNull();
    expect(hostHttpBase(poisoned)).toBeNull();
    expect(hostAuthToken(poisoned)).toBeNull();
    expect(captureLocationAuthToken(poisoned)).toBeNull();
  });

  it("scrubs the sign-in code in the same task, before the session chunk arrives", async () => {
    let arrive!: () => void;
    chunk.load.mockImplementation(async () => {
      await new Promise<void>((resolve) => { arrive = resolve; });
      return import("../hosted/hostedSessionClient.ts");
    });
    const replaceState = vi.spyOn(window.history, "replaceState");
    const pending = loadHostFromLocation(hosted("#web_auth=" + "a".repeat(43)));
    expect(replaceState).toHaveBeenCalledWith(null, "", "/");
    // Hosted from the first task on: a theme painted now must not ask this origin for the host's files.
    expect(isHostedWeb()).toBe(true);
    expect(hostedHttp()).toBeNull();
    // No marker from this tab: the code is refused at once, whatever loads later.
    expect(getHostedAuthSnapshot().status).toBe("unauthenticated");
    arrive();
    const host = await pending;
    expect(host.hostedSession?.getSnapshot().client).toBe(host.client);
    expect(isHostedWeb()).toBe(true);
    host.hostedSession?.dispose();
  });

  it("rejects when the session chunk does not load", async () => {
    chunk.load.mockRejectedValue(new Error("chunk missing"));
    await expect(loadHostFromLocation(hosted())).rejects.toThrow("chunk missing");
    // The page tries again in place (main.tsx).
    chunk.load.mockImplementation(() => import("../hosted/hostedSessionClient.ts"));
    const host = await loadHostFromLocation(hosted());
    expect(host.hostedSession).toBeDefined();
    host.hostedSession?.dispose();
  });
});
