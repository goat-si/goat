// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { createMcpOAuthStore } from "./mcpOAuthClient.ts";

describe("MCP OAuth browser return", () => {
  it("refreshes pending status when the window regains focus", async () => {
    let state = "pending";
    const fetch = vi.fn(async () => new Response(JSON.stringify({ connections: [{ server: "example", state, scopes: [] }] }), { status: 200 }));
    const store = createMcpOAuthStore({ config: () => ({ baseUrl: "http://localhost", token: "" }), fetch, openUrl: () => {} });
    const unsubscribe = store.subscribe(() => {});
    await store.refresh();
    expect(store.getSnapshot().connections.example?.state).toBe("pending");
    state = "connected";
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(store.getSnapshot().connections.example?.state).toBe("connected"));
    expect(fetch).toHaveBeenCalledTimes(2);
    unsubscribe();
  });
});
