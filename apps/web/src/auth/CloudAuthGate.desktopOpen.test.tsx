// @vitest-environment jsdom
// Desktop app sign-in when the OS browser does not open (shell.openExternal refused): the gate must say so and offer the
// link, and never retry through window.open.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { __resetCloudAccountStoreForTests, buildFakeAccountSnapshot } from "./cloudAccountClient.ts";
import { CloudAuthGate } from "./CloudAuthGate.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  __resetCloudAccountStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  __resetCloudAccountStoreForTests();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountGate(): { readonly container: HTMLDivElement } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<CloudAuthGate />);
  });
  return { container };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
}

/** Lets the mocked host answers and the bridge promise settle: microtasks only, no clock. */
async function flushSignInWork(): Promise<void> {
  for (let i = 0; i < 50; i += 1) await Promise.resolve();
}

describe("desktop app: the OS browser does not open", () => {
  const DIRECT_URL =
    "https://auth.trygoat.ai/v1/oauth/google/start?code=OPEN-FAIL&callback=http%3A%2F%2F127.0.0.1%3A4193%2Fapi%2Faccount%2Foauth%2Fcallback&state=s";

  function startDesktopSignIn(bridgeOpen: (url: string) => Promise<boolean>) {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/login") {
        return jsonResponse({
          provider: "google",
          deviceCode: "dev_open_fail",
          userCode: "OPEN-FAIL",
          verificationUri: "https://auth.trygoat.ai/device?code=OPEN-FAIL",
          directOAuthUrl: DIRECT_URL,
          expiresAtMs: Date.now() + 600_000,
          intervalSec: 5,
        });
      }
      if (pathname === "/api/account/login/complete") return jsonResponse({ error: "authorization_pending" }, 428);
      return jsonResponse({
        authenticated: false,
        authGateRequired: true,
        status: "anonymous",
        loginUrl: "https://auth.trygoat.ai",
        providers: { google: "enabled", github: "disabled" },
        account: null,
        earlyAccess: null,
      });
    });
    __resetCloudAccountStoreForTests({
      snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null },
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal: vi.fn(bridgeOpen) };
    return mountGate();
  }

  it("says the browser did not open and offers the sign-in link to copy, without a second launch", async () => {
    const bridgeOpen = vi.fn(async () => false);
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { container } = startDesktopSignIn(bridgeOpen);

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-auth-gate-google]")?.click();
      await flushSignInWork();
    });

    expect(bridgeOpen).toHaveBeenCalledTimes(1);
    expect(bridgeOpen).toHaveBeenCalledWith(DIRECT_URL);
    // A refused OS launch must not be retried through window.open: on the desktop app that lands on the same
    // failing OS opener, and when the first launch did open a tab, a second one breaks it.
    expect(windowOpen).not.toHaveBeenCalled();
    const alert = container.querySelector("[data-auth-gate-popup-blocked]");
    expect(alert?.textContent).toBe("GOAT 2 couldn't open your browser. Copy the sign-in link and open it in your browser.");

    const copy = container.querySelector<HTMLButtonElement>("[data-auth-gate-copy-link]");
    expect(copy?.textContent).toContain("Copy sign-in link");
    await act(async () => {
      copy?.click();
      await flushSignInWork();
    });
    expect(writeText).toHaveBeenCalledWith(DIRECT_URL);

    // Trying again through the button goes through the OS opener once more and keeps saying so when it fails.
    await act(async () => {
      container.querySelector<HTMLAnchorElement>("[data-auth-gate-open-browser]")?.click();
      await flushSignInWork();
    });
    expect(bridgeOpen).toHaveBeenCalledTimes(2);
    expect(windowOpen).not.toHaveBeenCalled();
    expect(container.querySelector("[data-auth-gate-popup-blocked]")).not.toBeNull();
  });

  it("allows copying the pending link even when the desktop opener reports success", async () => {
    const bridgeOpen = vi.fn(async () => true);
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = startDesktopSignIn(bridgeOpen);

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-auth-gate-google]")?.click();
      await flushSignInWork();
    });

    expect(bridgeOpen).toHaveBeenCalledTimes(1);
    expect(windowOpen).not.toHaveBeenCalled();
    expect(container.querySelector("[data-auth-gate-direct-wait]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-popup-blocked]")).toBeNull();
    expect(container.querySelector("[data-auth-gate-copy-link]")).not.toBeNull();
  });

  it("treats a bridge that throws like one that refused", async () => {
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = startDesktopSignIn(async () => {
      throw new Error("IPC channel closed");
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-auth-gate-google]")?.click();
      await flushSignInWork();
    });

    expect(windowOpen).not.toHaveBeenCalled();
    expect(container.querySelector("[data-auth-gate-popup-blocked]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-copy-link]")).not.toBeNull();
  });
});
