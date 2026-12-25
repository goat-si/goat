// @vitest-environment jsdom
// The sign-in card of an external MCP server: which account and machine it signs in, and that it never claims success.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { closeAppConnections, getAppConnectionsState } from "../app-connections/appConnectionsOpen.ts";
import type { McpOAuthSnapshot, McpOAuthStore } from "../settings/mcp/mcpOAuthClient.ts";
import { McpSignInCard, type McpSignInCardProps } from "./McpSignInCard.tsx";
import { mcpSignInTarget } from "./dockItems.ts";
import type { Goat2DockHandoffEntry } from "./requests.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

function fakeStore() {
  let snapshot: McpOAuthSnapshot = { phase: "ready", connections: {}, busy: null, failure: null, authorization: null };
  const listeners = new Set<() => void>();
  const signIn = vi.fn(async (_server: string, _clientId?: string, _accountId?: string) => true);
  const store: McpOAuthStore = {
    subscribe: (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    getSnapshot: () => snapshot,
    refresh: async () => {},
    signIn,
    signOut: async () => true,
  };
  const set = (next: Partial<McpOAuthSnapshot>) =>
    act(() => {
      snapshot = { ...snapshot, ...next };
      for (const l of listeners) l();
    });
  return { store, signIn, set };
}

function mount(props: Partial<McpSignInCardProps> & Pick<McpSignInCardProps, "target" | "store">) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const onDismiss = vi.fn(async () => {});
  act(() => root.render(<McpSignInCard disabled={false} onDismiss={onDismiss} {...props} />));
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, onDismiss };
}

const press = async (root: HTMLElement, name: string) => {
  const button = [...root.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
  if (!button) throw new Error(`no button ${name}`);
  await act(async () => button.click());
};

describe("MCP sign-in card", () => {
  it("signs in the account the call used and names it", async () => {
    const fake = fakeStore();
    const { container } = mount({ target: { server: "linear", accountId: "work" }, store: fake.store });
    expect(container.textContent).toContain("Sign in to linear again");
    expect(container.textContent).toContain("Account: work");
    await press(container, "Sign in");
    expect(fake.signIn).toHaveBeenCalledWith("linear", undefined, "work");
  });

  it("says that the server wants more access", () => {
    const fake = fakeStore();
    const { container } = mount({ target: { server: "linear", moreAccess: true }, store: fake.store });
    expect(container.textContent).toContain("Allow more access for linear");
    expect(container.textContent).not.toContain("Account:");
  });

  it("ignores a sign-in it did not start, and offers the page when the browser did not open", async () => {
    const fake = fakeStore();
    fake.set({ authorization: { server: "linear", url: "https://auth.example/a", opened: false } });
    const { container } = mount({ target: { server: "linear" }, store: fake.store });
    expect(container.querySelector("a")).toBeNull();
    await press(container, "Sign in");
    expect(container.querySelector("a")?.getAttribute("href")).toBe("https://auth.example/a");
  });

  it("asks for a client id when the server has no automatic registration", async () => {
    const fake = fakeStore();
    const { container } = mount({ target: { server: "linear", accountId: "work" }, store: fake.store });
    await press(container, "Sign in");
    fake.set({ failure: { server: "linear", code: "registration_unavailable" } });
    const input = container.querySelector("input");
    if (!input) throw new Error("no client id field");
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, "client-1");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await press(container, "Sign in again");
    expect(fake.signIn).toHaveBeenLastCalledWith("linear", "client-1", "work");
  });

  it("opens App Connections for a Google app, where its question about the content is", async () => {
    const fake = fakeStore();
    const { container } = mount({ target: { server: "gmail" }, store: fake.store });
    await press(container, "Sign in");
    expect(fake.signIn).not.toHaveBeenCalled();
    expect(getAppConnectionsState()).toMatchObject({ open: true, appId: "gmail" });
    act(() => closeAppConnections());

    // App Connections signs in the first account only, so another one starts here until the host asks for the agreement.
    const work = mount({ target: { server: "gmail", accountId: "work" }, store: fake.store });
    await press(work.container, "Sign in");
    expect(fake.signIn).toHaveBeenCalledWith("gmail", undefined, "work");
    expect(getAppConnectionsState().open).toBe(false);
    fake.set({ failure: { server: "gmail", code: "google_ai_transfer_consent_required" } });
    await press(work.container, "Sign in again");
    expect(getAppConnectionsState()).toMatchObject({ open: true, appId: "gmail" });
    act(() => closeAppConnections());
  });

  it("dismisses without signing in", async () => {
    const fake = fakeStore();
    const { container, onDismiss } = mount({ target: { server: "linear" }, store: fake.store });
    await press(container, "Dismiss");
    expect(onDismiss).toHaveBeenCalledTimes(1);
    expect(fake.signIn).not.toHaveBeenCalled();
  });

  it("says so and stays usable when the dismissal fails", async () => {
    const { container } = mount({
      target: { server: "linear" },
      store: fakeStore().store,
      onDismiss: () => Promise.reject(new Error("offline")),
    });
    await press(container, "Dismiss");
    expect(container.querySelector("[role=alert]")).not.toBeNull();
    expect([...container.querySelectorAll("button")].every((b) => !b.disabled)).toBe(true);
  });

  it("is only for its own handoff target", () => {
    const entry = (target: Goat2DockHandoffEntry["handoff"]["target"]): Goat2DockHandoffEntry => ({
      request: { requestId: "h", runId: null, itemId: null, kind: "handoff", summary: "s", at: "2026-12-25T00:00:00.000Z" },
      handoff: { target, title: "t", location: "l" },
    });
    expect(mcpSignInTarget(entry({ kind: "mcp_sign_in", server: "linear" }))?.server).toBe("linear");
    expect(mcpSignInTarget(entry({ kind: "browser", tabId: "tab" }))).toBeNull();
    expect(mcpSignInTarget(null)).toBeNull();
  });
});
