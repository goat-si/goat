// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { createMcpOAuthStore } from "./mcpOAuthClient.ts";

describe("MCP OAuth browser return", () => {
  it("refreshes pending status when the window regains focus", async () => {
    let state = "pending";
    const fetch = vi.fn(async () => new Response(JSON.stringify({ connections: [{ server: "example", state, scopes: [] }] }), { status: 200 }));
    const store = createMcpOAuthStore({ config: () => ({ baseUrl: "http://localhost", token: "" }), fetch, browser: () => ({ open: () => true, cancel: () => {} }) });
    const unsubscribe = store.subscribe(() => {});
    await store.refresh();
    expect(store.getSnapshot().connections.example?.state).toBe("pending");
    state = "connected";
    const before = fetch.mock.calls.length;
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(store.getSnapshot().connections.example?.state).toBe("connected"));
    // Focus while a sign-in is pending reads the status exactly once more.
    expect(fetch).toHaveBeenCalledTimes(before + 1);
    unsubscribe();
  });

  it("a refresh asked for during a read gets one more read after it, and a reopened page reads again", async () => {
    let state = "pending";
    let release!: () => void;
    let hold: Promise<void> | null = null;
    const fetch = vi.fn(async () => {
      const body = JSON.stringify({ connections: [{ server: "example", state, scopes: [] }] });
      if (hold) await hold;
      return new Response(body, { status: 200 });
    });
    const store = createMcpOAuthStore({ config: () => ({ baseUrl: "http://localhost", token: "" }), fetch, browser: () => ({ open: () => true, cancel: () => {} }) });
    const first = store.subscribe(() => {});
    await vi.waitFor(() => expect(store.getSnapshot().phase).toBe("ready"));
    hold = new Promise<void>((resolve) => { release = resolve; });
    const running = store.refresh();
    // The sign-in finishes while that read is in flight (it already captured "pending").
    state = "connected";
    const pushed = store.refresh();
    hold = null;
    release();
    await Promise.all([running, pushed]);
    expect(store.getSnapshot().connections.example?.state).toBe("connected");
    expect(fetch).toHaveBeenCalledTimes(3);
    first();
    state = "signed_out";
    const again = store.subscribe(() => {});
    await vi.waitFor(() => expect(store.getSnapshot().connections.example?.state).toBe("signed_out"));
    again();
  });
});
