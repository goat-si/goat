// @vitest-environment jsdom
// #5572: when the browser does not open an MCP server's sign-in page, the row says so and offers the page's link (a
// link the person clicks opens where scripted tabs are blocked; the desktop app hands it to the OS browser) and a copy.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { V1I18n } from "./i18n.tsx";
import { McpOAuthRow } from "./McpOAuthRow.tsx";
import { createMcpOAuthStore, type McpOAuthStore } from "./settings/mcp/mcpOAuthClient.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AUTH = "https://auth.example.com/authorize?client_id=c&state=s";
const cleanups: Array<() => void> = [];

beforeEach(() => setWebLocaleForTest("en"));

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
}

function storeWhoseBrowser(opens: boolean): McpOAuthStore {
  let state = "signed_out";
  return createMcpOAuthStore({
    config: () => ({ baseUrl: "http://127.0.0.1:4100", token: "ui-token" }),
    fetch: async (input) => {
      if (new URL(String(input)).pathname.endsWith("/login")) {
        state = "pending";
        return json({ server: "linear", authorizationUrl: AUTH, expiresAtMs: Date.now() + 60_000 });
      }
      return json({ connections: [{ server: "linear", state, scopes: [] }] });
    },
    browser: () => ({ open: () => opens, cancel: () => {} }),
    pollMs: 60_000,
  });
}

async function settle(): Promise<void> {
  for (let i = 0; i < 50; i += 1) await act(async () => Promise.resolve());
}

async function mountAndSignIn(store: McpOAuthStore): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() =>
    root.render(
      <V1I18n>
        <McpOAuthRow server="linear" store={store} />
      </V1I18n>,
    ),
  );
  await settle();
  const signIn = [...container.querySelectorAll("button")].find((b) => b.textContent === "Sign in");
  expect(signIn, "the Sign in button").toBeDefined();
  act(() => signIn?.click());
  await settle();
  return container;
}

describe("MCP OAuth row when the browser does not open the sign-in page", () => {
  it("says so, links to the page and copies its address", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const container = await mountAndSignIn(storeWhoseBrowser(false));
    const alert = container.querySelector("[data-mcp-oauth-browser-failed]");
    expect(alert?.textContent).toContain("The browser did not open the sign-in page.");
    const link = alert?.querySelector("a");
    expect(link?.getAttribute("href")).toBe(AUTH);
    expect(link?.getAttribute("target")).toBe("_blank");
    expect(link?.getAttribute("rel")).toContain("noopener");
    expect(link?.textContent).toBe("Open sign-in page");
    const copy = [...(alert?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Copy link");
    act(() => copy?.click());
    await settle();
    expect(writeText).toHaveBeenCalledWith(AUTH);
    expect(alert?.textContent).toContain("Copied");
  });

  it("says when the address was not copied, and shows Copied only for a moment", async () => {
    Reflect.deleteProperty(navigator, "clipboard");
    const container = await mountAndSignIn(storeWhoseBrowser(false));
    const copy = () => [...container.querySelectorAll("button")].find((b) => b.textContent === "Copy link");
    const failed = () => container.querySelector("[data-mcp-oauth-copy-failed]");
    act(() => copy()?.click());
    await settle();
    expect(failed()?.getAttribute("role")).toBe("alert");
    expect(failed()?.closest("[data-mcp-oauth-browser-failed]"), "alerts are not nested").toBeNull();

    // A slow refusal of the first click must not undo the second click's success.
    let refuse: (reason: Error) => void = () => {};
    const writeText = vi.fn(async () => {}).mockImplementationOnce(() => new Promise<void>((_, reject) => { refuse = reject; }));
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      act(() => copy()?.click());
      expect(failed(), "a new try takes the last failure down").toBeNull();
      act(() => copy()?.click());
      await settle();
      refuse(new Error("denied"));
      await settle();
      expect(failed()).toBeNull();
      expect(container.textContent).toContain("Copied");
      act(() => { vi.advanceTimersByTime(2_000); });
      expect(container.textContent).not.toContain("Copied");
      expect(copy()).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("the desktop app hands the link to the OS browser", async () => {
    const openExternal = vi.fn(async () => true);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal };
    const container = await mountAndSignIn(storeWhoseBrowser(false));
    const link = container.querySelector<HTMLAnchorElement>("[data-mcp-oauth-browser-failed] a");
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    act(() => {
      link?.dispatchEvent(click);
    });
    expect(click.defaultPrevented).toBe(true);
    expect(openExternal).toHaveBeenCalledWith(AUTH);
  });

  it("adds nothing while the page opened and the sign-in waits", async () => {
    const container = await mountAndSignIn(storeWhoseBrowser(true));
    expect(container.textContent).toContain("Finish signing in in your browser.");
    expect(container.querySelector("[data-mcp-oauth-browser-failed]")).toBeNull();
  });
});
