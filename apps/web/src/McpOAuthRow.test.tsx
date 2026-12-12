// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { McpOAuthRow } from "./McpOAuthRow.tsx";
import { V1I18n } from "./i18n.tsx";
import { setWebLocaleForTest } from "./i18n/index.ts";
import type { McpOAuthSnapshot, McpOAuthStore } from "./settings/mcp/mcpOAuthClient.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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
  let container: HTMLDivElement;

  beforeEach(() => {
    setWebLocaleForTest("en");
    container = document.createElement("div");
    document.body.appendChild(container);
  });

  afterEach(() => {
    setWebLocaleForTest(null);
    container.remove();
  });

  it("says why another machine's sign-in was refused when too many wait for the browser", async () => {
    const store = storeWith({
      phase: "ready",
      connections: { linear: { server: "linear", state: "signed_out", scopes: [] } },
      busy: null,
      failure: { server: "linear", code: "too_many_sign_ins" },
      authorization: null,
    });
    const root = createRoot(container);
    await act(async () => {
      root.render(
        createElement(V1I18n, null, createElement(McpOAuthRow, { server: "linear", store, machine: { nodeId: "node-2", name: "Mac B" } })),
      );
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "Too many sign-ins are waiting for the browser. Finish one or wait a few minutes, then try again.",
    );
    await act(async () => {
      root.unmount();
    });
  });
});

