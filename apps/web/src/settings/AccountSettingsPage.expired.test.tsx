// @vitest-environment jsdom
// Settings > Account after the device code expired (#5612): the sheet, its restart and the live store behind it.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetCloudAccountStoreForTests, buildFakeAccountSnapshot } from "../auth/cloudAccountClient.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AccountSettingsMain, type AccountSettingsPageProps } from "./AccountSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  localStorage.clear();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountAccount(props: AccountSettingsPageProps = {}): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: AccountSettingsPageProps) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<AccountSettingsMain {...props} />);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(<AccountSettingsMain {...next} />);
      });
    },
  };
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("Settings > Account when the device code expires (#5612)", () => {
  it("shows Code expired instead of Signing in and restarts sign-in from the sheet", async () => {
    const onStartSignIn = vi.fn();
    const onCancelSignIn = vi.fn();
    const flow = { mode: "device_code" as const, userCode: "GOAT-4821", verificationUrl: "https://example.com/device", expiresAt: "in 8 minutes" };
    const { container, rerender } = mountAccount({ session: { status: "signing_in", flow }, onStartSignIn, onCancelSignIn });
    expect(container.textContent).toContain("Signing in…");
    expect(container.querySelector("[data-account-restart-sign-in]")).toBeNull();

    rerender({ session: { status: "signing_in", flow: { ...flow, expired: true } }, onStartSignIn, onCancelSignIn });
    expect(container.textContent).not.toContain("Signing in…");
    expect(container.querySelector("[data-account-profile-card]")?.textContent).toContain("Code expired");
    expect(container.querySelector("[data-account-device-code]")).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")?.click());
    await flush();
    expect(onStartSignIn).toHaveBeenCalledTimes(1);
  });
});

describe("Settings > Account restarts an expired code through the live store (#5612, C-gate)", () => {
  const jsonResponse = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  const anonymousStatus = { authenticated: false, authGateRequired: true, status: "anonymous", loginUrl: "https://auth.trygoat.ai", providers: { google: "enabled", github: "enabled" }, account: null, earlyAccess: null };
  const expiredGithub = { provider: "github" as const, deviceCode: "dev_old", userCode: "OLD1-CODE", verificationUri: "https://auth.trygoat.ai/device?code=OLD1-CODE", expiresAtMs: Date.now() - 60_000, intervalSec: 5 };
  const loginBodies: unknown[] = [];

  function liveStore(login: () => Response) {
    loginBodies.length = 0;
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/login") {
        loginBodies.push(JSON.parse(String(init?.body ?? "{}")));
        return login();
      }
      if (pathname === "/api/account/login/complete") return jsonResponse({ error: "authorization_pending" }, 428);
      return jsonResponse(anonymousStatus);
    });
    __resetCloudAccountStoreForTests({
      snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null, pendingLogin: expiredGithub, loginExpired: true },
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });
  }
  async function settle() {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the mocked fetch's answer reaches React, no fake child
    });
  }

  afterEach(() => {
    __resetCloudAccountStoreForTests({ config: null });
  });

  it("asks for a new code from the provider the expired one was for", async () => {
    liveStore(() => jsonResponse({ provider: "github", deviceCode: "dev_new", userCode: "NEW2-CODE", verificationUri: "https://auth.trygoat.ai/device?code=NEW2-CODE", expiresAtMs: Date.now() + 600_000, intervalSec: 5 }));
    vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    expect(container.querySelector("[data-account-code-expired]")).not.toBeNull();
    act(() => container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")!.click());
    await settle();
    expect(loginBodies).toEqual([expect.objectContaining({ provider: "github" })]);
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("NEW2-CODE");
    expect(container.querySelector("[data-account-code-expired]")).toBeNull();
  });

  it("keeps the expired state and says why when the new code cannot start", async () => {
    liveStore(() => jsonResponse({ error: "rate_limited", message: "Too many sign-in attempts. Try again in 42 seconds." }, 429));
    vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")!.click());
    await settle();
    expect(loginBodies).toHaveLength(1);
    expect(container.querySelector("[data-account-code-expired]"), "the dead code came back as Signing in").not.toBeNull();
    expect(container.querySelector("[data-account-device-code]")).toBeNull();
    expect(container.textContent).toContain("Too many sign-in attempts. Try again in 42 seconds.");
    expect(container.querySelector("[data-account-restart-sign-in]")).not.toBeNull();
  });
});
