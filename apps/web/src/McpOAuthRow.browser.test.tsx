// #5572: the MCP OAuth row when the browser did not open the sign-in page, in light and dark with the app's tokens.
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1I18n } from "./i18n.tsx";
import { McpOAuthRow } from "./McpOAuthRow";
import { createMcpOAuthStore } from "./settings/mcp/mcpOAuthClient";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AUTH = "https://auth.example.com/authorize?client_id=goat&state=s";

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
}

for (const theme of ["light", "dark"] as const) {
  it(theme + ": the browser did not open the sign-in page", async () => {
    await page.viewport(900, 360);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    let state = "signed_out";
    const store = createMcpOAuthStore({
      config: () => ({ baseUrl: "http://127.0.0.1:4100", token: "ui-token" }),
      fetch: async (input) => {
        if (new URL(String(input)).pathname.endsWith("/login")) {
          state = "pending";
          return json({ server: "linear", authorizationUrl: AUTH, expiresAtMs: Date.now() + 60_000 });
        }
        return json({ connections: [{ server: "linear", state, scopes: [] }] });
      },
      browser: () => ({ open: () => false, cancel: () => {} }),
      pollMs: 60_000,
    });
    const host = document.createElement("div");
    // The Settings pages render inside [data-v1], where the lifted Tailwind styles apply.
    host.setAttribute("data-v1", "");
    host.style.cssText = "width:720px;padding:24px;background:var(--goat2-canvas)";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () =>
        root.render(
          <V1I18n>
            <McpOAuthRow server="linear" store={store} />
          </V1I18n>,
        ),
      );
      await expect.poll(() => host.textContent).toContain("Sign in");
      await act(async () => {
        await store.signIn("linear");
      });
      await expect.poll(() => host.querySelector("[data-mcp-oauth-browser-failed] a")?.getAttribute("href")).toBe(AUTH);
      expect(host.textContent).toContain("Finish signing in in your browser.");
      expect(host.textContent).toContain("Copy link");
      await page.screenshot({ element: host, path: "../../../.vitest/mcp-oauth-browser-failed-" + theme + ".png" });
    } finally {
      act(() => root.unmount());
      host.remove();
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
    }
  });
}
