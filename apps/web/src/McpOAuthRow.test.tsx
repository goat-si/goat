import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { McpOAuthRow } from "./McpOAuthRow.tsx";
import type { McpOAuthSnapshot, McpOAuthStore } from "./settings/mcp/mcpOAuthClient.ts";

function storeWith(snapshot: McpOAuthSnapshot): McpOAuthStore {
  return {
    subscribe: () => () => {},
    getSnapshot: () => snapshot,
    refresh: async () => {},
    signIn: async () => false,
    signOut: async () => false,
  };
}

describe("McpOAuthRow", () => {
  it("says why another machine's sign-in was refused when too many wait for the browser", () => {
    const store = storeWith({
      phase: "ready",
      connections: { linear: { server: "linear", state: "signed_out", scopes: [] } },
      busy: null,
      failure: { server: "linear", code: "too_many_sign_ins" },
    });
    const html = renderToStaticMarkup(<McpOAuthRow server="linear" store={store} machine={{ nodeId: "node-2", name: "Mac B" }} />);
    expect(html).toContain('role="alert"');
    expect(html).toContain("Too many sign-ins are waiting for the browser. Finish one or wait a few minutes, then try again.");
    expect(html).not.toContain("Sign-in failed. Try again.");
  });
});
