// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createHostFromLocation } from "./HostProvider.tsx";
import { hostAuthToken, hostHttpBase, resetCapturedHostAuthTokenForTest } from "./hostHttpBase.ts";

class FakeSocket {
  static instances: FakeSocket[] = [];
  readonly url: string;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  constructor(url: string) {
    this.url = url;
    FakeSocket.instances.push(this);
  }
  close() {}
  send() {}
}

describe("Web URL token capture and history scrub", () => {
  beforeEach(() => {
    delete window.goat2Host;
    resetCapturedHostAuthTokenForTest();
    window.history.replaceState({ route: "boot" }, "", "/");
    FakeSocket.instances = [];
  });

  afterEach(() => {
    delete window.goat2Host;
    resetCapturedHostAuthTokenForTest();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    window.history.replaceState(null, "", "/");
  });

  it("captures ?token= on boot, scrubs it via history.replaceState while keeping host/view/hash, and survives repeated reads and remounts", () => {
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ ticket: "single-use-ticket" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    vi.stubGlobal("fetch", fetchMock);
    vi.stubGlobal("WebSocket", FakeSocket);

    window.history.replaceState(
      { route: "chat-tab" },
      "",
      "/workspace?host=http%3A%2F%2F127.0.0.1%3A4000&token=secret-tok&view=chat#section-1",
    );
    const replaceSpy = vi.spyOn(window.history, "replaceState");

    const first = createHostFromLocation()!;
    expect(replaceSpy).toHaveBeenCalledTimes(1);
    expect(window.history.state).toEqual({ route: "chat-tab" });

    // Token is gone from window.location while host, view, pathname, and hash remain intact.
    const remainingParams = new URLSearchParams(window.location.search);
    expect(remainingParams.get("token")).toBeNull();
    expect(remainingParams.get("host")).toBe("http://127.0.0.1:4000");
    expect(remainingParams.get("view")).toBe("chat");
    expect(window.location.pathname).toBe("/workspace");
    expect(window.location.hash).toBe("#section-1");
    expect(window.location.href).not.toContain("secret-tok");

    // Repeated reads and StrictMode double-mounts still receive the captured token from memory.
    expect(hostHttpBase()).toBe("http://127.0.0.1:4000");
    expect(hostAuthToken()).toBe("secret-tok");
    expect(hostAuthToken()).toBe("secret-tok");

    const second = createHostFromLocation()!;
    expect(replaceSpy).toHaveBeenCalledTimes(1);
    expect(hostAuthToken()).toBe("secret-tok");

    first.client.close();
    second.client.close();
  });

  it("captures #token= from URL fragment and scrubs it while preserving non-token hash and query params", () => {
    window.history.replaceState(
      { panel: "open" },
      "",
      "/app?host=ws%3A%2F%2F127.0.0.1%3A4000%2Fws&view=chat#token=frag-secret-tok&tab=files",
    );

    expect(hostAuthToken()).toBe("frag-secret-tok");
    expect(window.location.hash).toBe("#tab=files");
    expect(window.location.href).not.toContain("frag-secret-tok");
    expect(new URLSearchParams(window.location.search).get("host")).toBe("ws://127.0.0.1:4000/ws");
    expect(new URLSearchParams(window.location.search).get("view")).toBe("chat");

    // Subsequent reads return the captured fragment token after scrub.
    expect(hostAuthToken()).toBe("frag-secret-tok");
  });

  it("prefers #token= over ?token= when both are present and scrubs both", () => {
    window.history.replaceState(
      null,
      "",
      "/?host=http%3A%2F%2F127.0.0.1%3A4000&token=query-tok#token=frag-tok",
    );

    expect(hostAuthToken()).toBe("frag-tok");
    expect(window.location.search).toBe("?host=http%3A%2F%2F127.0.0.1%3A4000");
    expect(window.location.hash).toBe("");
    expect(window.location.href).not.toContain("query-tok");
    expect(window.location.href).not.toContain("frag-tok");
  });

  it("passes captured token to WebSocketTransport POST /auth/ws-ticket Authorization header on repeated createHostFromLocation calls", async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ ticket: "ticket-1" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    vi.stubGlobal("fetch", fetchMock);
    vi.stubGlobal("WebSocket", FakeSocket);

    window.history.replaceState(
      null,
      "",
      "/?host=ws%3A%2F%2F127.0.0.1%3A4000%2Fws&token=ws-boot-tok&view=chat",
    );

    const h1 = createHostFromLocation()!;
    const h2 = createHostFromLocation()!;

    expect(window.location.href).not.toContain("ws-boot-tok");
    expect(fetchMock).toHaveBeenCalledTimes(2);
    for (const [, init] of fetchMock.mock.calls) {
      expect((init as RequestInit).headers).toEqual({ Authorization: "Bearer ws-boot-tok" });
    }

    h1.client.close();
    h2.client.close();
  });

  it("preserves base64 padding in #token= and leaves non-token URLs untouched without spurious replaceState", () => {
    window.history.replaceState(null, "", "/thread/1?host=http%3A%2F%2F127.0.0.1%3A4000&view=chat#section-1");
    const replaceSpy = vi.spyOn(window.history, "replaceState");

    expect(hostAuthToken()).toBeNull();
    expect(replaceSpy).not.toHaveBeenCalled();
    expect(window.location.hash).toBe("#section-1");

    window.history.replaceState(null, "", "/thread/1?host=http%3A%2F%2F127.0.0.1%3A4000#section-1&token=YWJjZA==");
    replaceSpy.mockClear();

    expect(hostAuthToken()).toBe("YWJjZA==");
    expect(replaceSpy).toHaveBeenCalledTimes(1);
    expect(window.location.hash).toBe("#section-1");
    expect(window.location.href).not.toContain("YWJjZA==");
  });

  it("keeps synthetic Location objects isolated from window.location cache and history", () => {
    window.history.replaceState(null, "", "/?host=http%3A%2F%2F127.0.0.1%3A4000&token=win-tok");
    expect(hostAuthToken()).toBe("win-tok");

    const replaceSpy = vi.spyOn(window.history, "replaceState");
    expect(hostAuthToken({ search: "?host=http://127.0.0.1:4000" } as Location)).toBeNull();
    expect(hostAuthToken({ search: "", hash: "#token=synthetic-tok" } as Location)).toBe("synthetic-tok");
    expect(replaceSpy).not.toHaveBeenCalled();
    expect(hostAuthToken()).toBe("win-tok");
  });

  it("uses preload window.goat2Host token while still scrubbing stray ?token= from window.location", () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:4000/ws", token: "preload-tok" };
    window.history.replaceState(null, "", "/?token=stray-url-tok&view=chat");

    expect(hostAuthToken()).toBe("preload-tok");
    expect(window.location.search).toBe("?view=chat");
    expect(window.location.href).not.toContain("stray-url-tok");
  });
});
