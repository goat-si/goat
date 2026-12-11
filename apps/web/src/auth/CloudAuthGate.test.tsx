// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openExternalUrl } from "../surfaces.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  __resetCloudAccountStoreForTests,
  beginCloudSignIn,
  buildFakeAccountSnapshot,
  cancelCloudSignIn,
  getCloudAccountHttpBridge,
  refreshCloudAccountStatus,
  signOutCloudAccount,
  CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY,
  completeCloudAccountLogin,
  fetchCloudAccountStatus,
  isAuthGateFakeScene,
  logoutCloudAccount,
  parseCloudAccountStatus,
  redeemCloudInviteCode,
  redeemCloudLoginHandoff,
  startCloudAccountLogin,
  toAccountSessionState,
  toEarlyAccessSummary,
  type CloudAccountStoreSnapshot,
} from "./cloudAccountClient.ts";
import { CloudAuthGate, type CloudAuthGateProps } from "./CloudAuthGate.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  window.localStorage.removeItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY);
  __resetCloudAccountStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  window.localStorage.removeItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY);
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  __resetCloudAccountStoreForTests();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountGate(props: CloudAuthGateProps = {}): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: CloudAuthGateProps) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<CloudAuthGate {...props} />);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(<CloudAuthGate {...next} />);
      });
    },
  };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("cloudAccountClient contract parsing & HTTP client", () => {
  it("recognizes all 4 deterministic fake scenes and enforces allowProxy=false", () => {
    expect(isAuthGateFakeScene("auth-gate")).toBe(true);
    expect(isAuthGateFakeScene("auth-gate-device")).toBe(true);
    expect(isAuthGateFakeScene("auth-gate-waitlist")).toBe(true);
    expect(isAuthGateFakeScene("fleet-unified")).toBe(true);
    expect(isAuthGateFakeScene("fleet")).toBe(false);
    expect(isAuthGateFakeScene(null)).toBe(false);

    const parsed = parseCloudAccountStatus({
      authenticated: true,
      authGateRequired: false,
      status: "signed_in",
      loginUrl: "https://auth.trygoat.ai",
      providers: { google: "enabled", github: "disabled" },
      account: {
        accountId: "acct_123",
        email: "owner@example.com",
        displayName: "Fleet Owner",
        provider: "google",
      },
      earlyAccess: {
        status: "earlyAccess",
        relayAllowed: true,
        tier: "pro",
        hostsUsed: 2,
        maxHosts: 15,
        phonesUsed: 1,
        maxPhones: 5,
        allowProxy: true, // must be forced false client-side too
        monthlyCapBytes: 1_000_000_000,
      },
    });
    expect(parsed).not.toBeNull();
    expect(parsed?.authenticated).toBe(true);
    expect(parsed?.earlyAccess?.allowProxy).toBe(false);
    expect(parsed?.providers).toEqual({ google: "enabled", github: "disabled" });
  });

  it("maps CloudAccountStoreSnapshot cleanly to AccountSessionState and EarlyAccessSummary", () => {
    const unified = buildFakeAccountSnapshot("fleet-unified");
    const session = toAccountSessionState(unified);
    expect(session?.status).toBe("signed_in");
    if (session?.status === "signed_in") {
      expect(session.profile.email).toBe("jun@lidgeai.com");
      expect(session.profile.plan?.name).toBe("Ultra");
    }
    const ea = toEarlyAccessSummary(unified.data?.earlyAccess ?? null);
    expect(ea?.tier).toBe("ultra");
    expect(ea?.relayAllowed).toBe(true);
    expect(ea?.allowProxy).toBe(false);
  });

  it("calls /api/account/{status,login,login/complete,redeem,logout} with Authorization header", async () => {
    const calls: Array<{ url: string; method: string; auth: string | null; body: string | null }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      const headers = new Headers(init?.headers);
      calls.push({
        url,
        method: init?.method ?? "GET",
        auth: headers.get("Authorization"),
        body: typeof init?.body === "string" ? init.body : null,
      });
      if (url.endsWith("/api/account/status")) {
        return jsonResponse({
          authenticated: false,
          authGateRequired: true,
          status: "anonymous",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: null,
          earlyAccess: null,
        });
      }
      if (url.endsWith("/api/account/login")) {
        return jsonResponse({
          provider: "google",
          deviceCode: "dev_abc",
          userCode: "WXYZ-1234",
          verificationUri: "https://auth.trygoat.ai/device",
          directOAuthUrl:
            "https://auth.trygoat.ai/v1/oauth/google/start?code=WXYZ-1234&callback=http%3A%2F%2F127.0.0.1%3A4193%2Fapi%2Faccount%2Foauth%2Fcallback",
          expiresAtMs: Date.now() + 600_000,
          intervalSec: 5,
        });
      }
      if (url.endsWith("/api/account/login/handoff")) {
        return jsonResponse({
          authenticated: true,
          authGateRequired: false,
          status: "signed_in",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: {
            accountId: "acct_1",
            email: "jun@trygoat.ai",
            displayName: "Jun",
            provider: "google",
          },
          earlyAccess: {
            status: "earlyAccess",
            relayAllowed: true,
            tier: "ultra",
            hostsUsed: 1,
            maxHosts: 100,
            phonesUsed: 0,
            maxPhones: null,
            allowProxy: false,
            monthlyCapBytes: null,
          },
        });
      }
      if (url.endsWith("/api/account/login/complete")) {
        return jsonResponse({
          authenticated: true,
          authGateRequired: false,
          status: "signed_in",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: {
            accountId: "acct_1",
            email: "jun@trygoat.ai",
            displayName: "Jun",
            provider: "google",
          },
          earlyAccess: {
            status: "waitlist",
            relayAllowed: false,
            tier: "waitlist",
            hostsUsed: 0,
            maxHosts: 0,
            phonesUsed: 0,
            maxPhones: 0,
            allowProxy: false,
            monthlyCapBytes: 0,
          },
        });
      }
      if (url.endsWith("/api/account/redeem")) {
        return jsonResponse({
          earlyAccess: {
            status: "earlyAccess",
            relayAllowed: true,
            tier: "pro",
            hostsUsed: 1,
            maxHosts: 15,
            phonesUsed: 0,
            maxPhones: 5,
            allowProxy: false,
            monthlyCapBytes: 1_000_000_000,
          },
          message: "Redeemed",
        });
      }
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

    const cfg = { baseUrl: "http://127.0.0.1:4193", token: "secret-tok" };
    const status = await fetchCloudAccountStatus(cfg, fetchMock);
    expect(status.authGateRequired).toBe(true);

    const login = await startCloudAccountLogin(cfg, "google", undefined, fetchMock);
    expect(login.userCode).toBe("WXYZ-1234");
    expect(login.directOAuthUrl).toContain("/v1/oauth/google/start");
    const loginCall = calls.find((c) => new URL(c.url).pathname === "/api/account/login");
    expect(JSON.parse(loginCall?.body ?? "{}")).toMatchObject({
      provider: "google",
      localCallbackOrigin: "http://127.0.0.1:4193",
    });

    const handoff = await redeemCloudLoginHandoff(
      cfg,
      { handoffCode: "HND-1234-ABCD", deviceCode: "dev_abc" },
      fetchMock,
    );
    expect(handoff?.authenticated).toBe(true);

    const completed = await completeCloudAccountLogin(
      cfg,
      { provider: "google", deviceCode: "dev_abc" },
      fetchMock,
    );
    expect(completed?.authenticated).toBe(true);

    const redeemed = await redeemCloudInviteCode(cfg, "GOAT-ABCD-1234", undefined, fetchMock);
    expect(redeemed.earlyAccess?.tier).toBe("pro");
    expect(redeemed.earlyAccess?.allowProxy).toBe(false);

    const loggedOut = await logoutCloudAccount(cfg, fetchMock);
    expect(loggedOut.authenticated).toBe(false);

    expect(calls.every((c) => c.auth === "Bearer secret-tok")).toBe(true);
    expect(calls.map((c) => `${c.method} ${new URL(c.url).pathname}`)).toEqual([
      "GET /api/account/status",
      "POST /api/account/login",
      "POST /api/account/login/handoff",
      "POST /api/account/login/complete",
      "POST /api/account/redeem",
      "POST /api/account/logout",
    ]);
  });
});

describe("CloudAuthGate component", () => {
  it("renders unauthenticated sign-in gate with Google primary and GitHub disabled caption", () => {
    const snap = buildFakeAccountSnapshot("auth-gate");
    const { container } = mountGate({ snapshotOverride: snap });

    expect(container.querySelector("[data-cloud-auth-gate]")).not.toBeNull();
    expect(container.textContent).toContain("Sign in to GOAT 2");
    const googleBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-google]");
    const githubBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-github]");
    expect(googleBtn).not.toBeNull();
    expect(googleBtn?.disabled).toBe(false);
    expect(githubBtn).not.toBeNull();
    expect(githubBtn?.disabled).toBe(true);
    expect(container.textContent).toContain("GitHub sign-in is not enabled on this server yet.");
  });

  it("renders calm 1-click direct Google waiting state, collapsible reverse-paste fallback, and expired regeneration state", () => {
    const opened: string[] = [];
    const deviceSnap = buildFakeAccountSnapshot("auth-gate-device");
    const { container, rerender } = mountGate({
      snapshotOverride: deviceSnap,
      onOpenExternalUrl: (url) => opened.push(url),
    });

    expect(container.querySelector("[data-goat-emblem]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-direct-wait]")).not.toBeNull();
    expect(container.textContent).toContain("Finish signing in with Google in your browser");
    // No giant TV-remote code when directOAuthUrl is active
    expect(container.querySelector("[data-auth-gate-user-code]")).toBeNull();
    expect(container.querySelector('[role="timer"]')?.textContent).toContain("Expires in");

    const openBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-open-browser]");
    expect(openBtn).not.toBeNull();
    act(() => {
      openBtn?.click();
    });
    expect(opened).toEqual([deviceSnap.pendingLogin?.directOAuthUrl]);

    // Collapsible reverse-paste fallback is collapsed by default and expands cleanly
    expect(container.querySelector("[data-auth-gate-handoff-panel]")).toBeNull();
    const toggleBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-handoff-toggle]");
    expect(toggleBtn).not.toBeNull();
    act(() => {
      toggleBtn?.click();
    });
    expect(container.querySelector("[data-auth-gate-handoff-panel]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-handoff-input]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-handoff-submit]")).not.toBeNull();

    // Expired state shows regeneration affordance cleanly
    const expiredSnap: CloudAccountStoreSnapshot = {
      ...deviceSnap,
      loginExpired: true,
    };
    rerender({ snapshotOverride: expiredSnap });
    expect(container.textContent).toContain("Code expired");
    expect(container.querySelector("[data-auth-gate-regenerate]")).not.toBeNull();
  });

  it("renders legacy inline device code view when host does not provide directOAuthUrl", () => {
    const opened: string[] = [];
    const base = buildFakeAccountSnapshot("auth-gate-device");
    const legacySnap: CloudAccountStoreSnapshot = {
      ...base,
      pendingLogin: base.pendingLogin
        ? {
            ...base.pendingLogin,
            directOAuthUrl: null,
          }
        : null,
    };
    const { container } = mountGate({
      snapshotOverride: legacySnap,
      onOpenExternalUrl: (url) => opened.push(url),
    });

    expect(container.querySelector("[data-auth-gate-user-code]")?.textContent).toBe("8HZE-9X0V");
    const openBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-open-browser]");
    act(() => {
      openBtn?.click();
    });
    expect(opened).toEqual(["https://auth.trygoat.ai/device?code=8HZE-9X0V"]);
  });

  it("redeems a pasted browser handoff code via POST /api/account/login/handoff and unlocks", async () => {
    const handoffBodies: unknown[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      const pathname = new URL(url).pathname;
      if (pathname === "/api/account/login/handoff") {
        handoffBodies.push(JSON.parse(String(init?.body ?? "{}")));
        return jsonResponse({
          authenticated: true,
          authGateRequired: false,
          status: "signed_in",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: {
            accountId: "acct_handoff_1",
            email: "jun@lidgeai.com",
            displayName: "Jun",
            provider: "google",
          },
          earlyAccess: {
            status: "earlyAccess",
            relayAllowed: true,
            tier: "ultra",
            hostsUsed: 1,
            maxHosts: 100,
            phonesUsed: 0,
            maxPhones: null,
            allowProxy: false,
            monthlyCapBytes: null,
          },
        });
      }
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

    const deviceLive: CloudAccountStoreSnapshot = {
      ...buildFakeAccountSnapshot("auth-gate-device"),
      fakeMode: null,
    };
    __resetCloudAccountStoreForTests({
      snapshot: deviceLive,
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });

    const { container } = mountGate();
    const toggleBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-handoff-toggle]");
    act(() => {
      toggleBtn?.click();
    });
    const input = container.querySelector<HTMLInputElement>("[data-auth-gate-handoff-input]");
    const form = container.querySelector<HTMLFormElement>("[data-auth-gate-handoff-panel]");
    act(() => {
      if (input) {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
        setter?.call(input, "g2h_9999_handoff_ok");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    await act(async () => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(handoffBodies).toEqual([{ handoffCode: "g2h_9999_handoff_ok", deviceCode: "demo_device_code_001" }]);
    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();
  });

  it("renders waitlist invite redemption gate and preserves input on invalid format", () => {
    const waitlistSnap = buildFakeAccountSnapshot("auth-gate-waitlist");
    const { container } = mountGate({ snapshotOverride: waitlistSnap });

    expect(container.textContent).toContain("Early access required");
    const input = container.querySelector<HTMLInputElement>("[data-auth-gate-invite-input]");
    const form = container.querySelector<HTMLFormElement>("form");
    expect(input).not.toBeNull();
    expect(form).not.toBeNull();

    // Submit invalid format -> preserves value and shows validation alert
    act(() => {
      if (input) {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
        setter?.call(input, "BAD-CODE");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    act(() => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(input?.value).toBe("BAD-CODE");
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
  });

  it("derives the unlocked tier badge dynamically (e.g. Free or Ultra) instead of hardcoding Pro", async () => {
    const waitlistSnap = buildFakeAccountSnapshot("auth-gate-waitlist");
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.endsWith("/api/account/status")) {
        return jsonResponse(waitlistSnap.data);
      }
      return jsonResponse({
        earlyAccess: {
          status: "earlyAccess",
          relayAllowed: true,
          tier: "ultra",
          hostsUsed: 1,
          maxHosts: 50,
          phonesUsed: 0,
          maxPhones: 10,
          allowProxy: false,
          monthlyCapBytes: 1_000_000_000,
        },
        message: "Ultra unlocked",
      });
    });
    __resetCloudAccountStoreForTests({
      snapshot: { ...waitlistSnap, fakeMode: null },
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });
    const onUnlocked = vi.fn();
    const { container } = mountGate({ forceVisible: true, onUnlocked });

    const input = container.querySelector<HTMLInputElement>("[data-auth-gate-invite-input]");
    const form = container.querySelector<HTMLFormElement>("form");
    act(() => {
      if (input) {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
        setter?.call(input, "GOAT-ULTR-9999");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    await act(async () => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      await Promise.resolve();
    });

    expect(container.textContent).toContain("Ultra");
    expect(container.textContent).not.toContain("Pro");
    const continueBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-continue]");
    expect(continueBtn).not.toBeNull();
    act(() => {
      continueBtn?.click();
    });
    expect(onUnlocked).toHaveBeenCalledTimes(1);
  });

  it("renders offline/host-error recovery panel with retry and host details disclosure", () => {
    const errorSnap: CloudAccountStoreSnapshot = {
      phase: "error",
      data: null,
      error: "Connection refused on 127.0.0.1:4193",
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs: Date.now(),
      fakeMode: null,
    };
    const { container } = mountGate({ snapshotOverride: errorSnap, forceVisible: true });

    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-retry]")).not.toBeNull();
    const detailsBtn = container.querySelector<HTMLButtonElement>('button[aria-expanded]');
    expect(detailsBtn).not.toBeNull();
    expect(container.textContent).not.toContain("Connection refused");
    act(() => {
      detailsBtn?.click();
    });
    expect(container.textContent).toContain("Connection refused");
  });

  it("renders nothing when already authenticated with an active non-waitlist tier", () => {
    const readySnap = buildFakeAccountSnapshot("fleet-unified");
    const { container } = mountGate({ snapshotOverride: readySnap });
    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();
    expect(container.innerHTML).toBe("");
  });

  it("localizes cleanly in Korean with zero em-dashes", () => {
    setWebLocaleForTest("ko");
    const snap = buildFakeAccountSnapshot("auth-gate");
    const { container } = mountGate({ snapshotOverride: snap });
    expect(container.textContent).toContain("GOAT 2에 로그인");
    expect(container.textContent).toContain("Google로 계속");
    expect(container.textContent).not.toContain("—");
  });

  it("traps keyboard focus inside CloudAuthGate on Tab and Shift+Tab (V-1)", () => {
    const snap = buildFakeAccountSnapshot("auth-gate-device");
    const { container } = mountGate({ snapshotOverride: snap });
    const dialog = container.querySelector<HTMLDivElement>("[data-cloud-auth-gate]");
    expect(dialog).not.toBeNull();
    expect(dialog?.contains(document.activeElement)).toBe(true);

    // The open-sign-in control is a link (it opens where scripted tabs are blocked), so links count as focusable.
    const buttons = Array.from(dialog?.querySelectorAll<HTMLElement>("button:not([disabled]), a[href]") ?? []);
    expect(buttons.length).toBeGreaterThanOrEqual(2);
    const first = buttons[0];
    const last = buttons[buttons.length - 1];
    expect(first).toBeDefined();
    expect(last).toBeDefined();

    // Pressing Tab on last focusable wraps to first
    act(() => {
      last?.focus();
      dialog?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(first);

    // Pressing Shift+Tab on first focusable wraps to last
    act(() => {
      first?.focus();
      dialog?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(last);
  });

  it("routes openExternalUrl through window.goat2Desktop.openExternal before window.open fallback", async () => {
    const bridgeOpen = vi.fn(async () => true);
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal: bridgeOpen };

    await openExternalUrl("https://auth.trygoat.ai/device?code=8HZE-9X0V");
    expect(bridgeOpen).toHaveBeenCalledWith("https://auth.trygoat.ai/device?code=8HZE-9X0V");
    expect(windowOpen).not.toHaveBeenCalled();

    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    await openExternalUrl("https://auth.trygoat.ai/device?code=8HZE-9X0V");
    expect(windowOpen).toHaveBeenCalledWith(
      "https://auth.trygoat.ai/device?code=8HZE-9X0V",
      "_blank",
      "noopener,noreferrer",
    );
  });

  it("auto-opens the default browser on Google click, fires login/complete immediately at 0ms, and auto-unlocks on window focus without refresh", async () => {
    let signedIn = false;
    const calledPaths: string[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input.toString();
      const pathname = new URL(url).pathname;
      calledPaths.push(pathname);
      if (pathname === "/api/account/login") {
        return jsonResponse({
          provider: "google",
          deviceCode: "dev_instant_1",
          userCode: "AUTO-9999",
          verificationUri: "https://auth.trygoat.ai/device?code=AUTO-9999",
          directOAuthUrl:
            "https://auth.trygoat.ai/v1/oauth/google/start?code=AUTO-9999&callback=http%3A%2F%2F127.0.0.1%3A4193%2Fapi%2Faccount%2Foauth%2Fcallback",
          expiresAtMs: Date.now() + 600_000,
          intervalSec: 5,
        });
      }
      if (pathname === "/api/account/login/complete") {
        return jsonResponse({ error: "authorization_pending" }, 428);
      }
      if (pathname === "/api/account/status") {
        if (signedIn) {
          return jsonResponse({
            authenticated: true,
            authGateRequired: false,
            status: "signed_in",
            loginUrl: "https://auth.trygoat.ai",
            providers: { google: "enabled", github: "disabled" },
            account: {
              accountId: "acct_owner_1",
              email: "jun@lidgeai.com",
              displayName: "Jun",
              provider: "google",
            },
            earlyAccess: {
              status: "earlyAccess",
              relayAllowed: true,
              tier: "ultra",
              hostsUsed: 1,
              maxHosts: 100,
              phonesUsed: 0,
              maxPhones: null,
              allowProxy: false,
              monthlyCapBytes: null,
            },
          });
        }
        return jsonResponse({
          authenticated: false,
          authGateRequired: true,
          status: "anonymous",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: null,
          earlyAccess: null,
        });
      }
      return jsonResponse({}, 404);
    });

    const unauthSnap: CloudAccountStoreSnapshot = {
      ...buildFakeAccountSnapshot("auth-gate"),
      fakeMode: null,
    };
    __resetCloudAccountStoreForTests({
      snapshot: unauthSnap,
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });

    const openedUrls: string[] = [];
    const { container } = mountGate({ onOpenExternalUrl: (u) => openedUrls.push(u) });

    const googleBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-google]");
    expect(googleBtn).not.toBeNull();

    await act(async () => {
      googleBtn?.click();
      await new Promise((r) => setTimeout(r, 0));
    });

    // Browser auto-opened directly to Google OAuth URL & login/complete fired immediately (0ms).
    expect(openedUrls).toEqual([
      "https://auth.trygoat.ai/v1/oauth/google/start?code=AUTO-9999&callback=http%3A%2F%2F127.0.0.1%3A4193%2Fapi%2Faccount%2Foauth%2Fcallback",
    ]);
    expect(calledPaths).toContain("/api/account/login/complete");
    expect(container.querySelector("[data-auth-gate-direct-wait]")).not.toBeNull();

    // User finishes OAuth in default browser and switches back to GOAT 2 -> window focus unlocks immediately!
    signedIn = true;
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();
  });

  it("recovers cleanly without showing an error if login/complete fails after host is already authenticated", async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input.toString();
      const pathname = new URL(url).pathname;
      if (pathname === "/api/account/login") {
        return jsonResponse({
          provider: "google",
          deviceCode: "dev_consumed",
          userCode: "USED-1111",
          verificationUri: "https://auth.trygoat.ai/device?code=USED-1111",
          expiresAtMs: Date.now() + 600_000,
          intervalSec: 5,
        });
      }
      if (pathname === "/api/account/login/complete") {
        return jsonResponse({ error: "device code already used" }, 400);
      }
      return jsonResponse({
        authenticated: true,
        authGateRequired: false,
        status: "signed_in",
        loginUrl: "https://auth.trygoat.ai",
        providers: { google: "enabled", github: "disabled" },
        account: {
          accountId: "acct_owner_1",
          email: "jun@lidgeai.com",
          displayName: "Jun",
          provider: "google",
        },
        earlyAccess: {
          status: "earlyAccess",
          relayAllowed: true,
          tier: "ultra",
          hostsUsed: 1,
          maxHosts: 100,
          phonesUsed: 0,
          maxPhones: null,
          allowProxy: false,
          monthlyCapBytes: null,
        },
      });
    });

    __resetCloudAccountStoreForTests({
      snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null },
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });

    const { container } = mountGate({ onOpenExternalUrl: () => undefined });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-auth-gate-google]")?.click();
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();
  });

  it("supports Continue without signing in escape hatch with localStorage persistence and preserves forceVisible fake scenes", () => {
    const unauthLive: CloudAccountStoreSnapshot = {
      ...buildFakeAccountSnapshot("auth-gate"),
      fakeMode: null,
      skippedLocal: false,
    };
    __resetCloudAccountStoreForTests({ snapshot: unauthLive, config: null });
    const onUnlocked = vi.fn();
    const { container, rerender } = mountGate({ onUnlocked });

    const skipBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-skip-local]");
    expect(skipBtn).not.toBeNull();
    expect(skipBtn?.textContent).toBe("Continue without signing in");
    expect(container.querySelector("[data-auth-gate-skip-caption]")?.textContent).toContain("Local features");

    act(() => {
      skipBtn?.click();
    });
    expect(onUnlocked).toHaveBeenCalledTimes(1);
    expect(window.localStorage.getItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY)).toBe("1");
    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();

    // Persistence check: fresh store reads skippedLocal from localStorage and stays dismissed.
    __resetCloudAccountStoreForTests({ config: null });
    rerender({});
    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();

    // Preview scene (?fake=auth-gate, forceVisible=true) ignores localStorage skip!
    setWebLocaleForTest("ko");
    rerender({ snapshotOverride: buildFakeAccountSnapshot("auth-gate"), forceVisible: true });
    expect(container.querySelector("[data-cloud-auth-gate]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-skip-local]")?.textContent).toBe("로그인 없이 로컬로 계속");
    expect(container.textContent).not.toMatch(/[—–]/);
  });
});

describe("CloudAuthGate on a phone or plain browser (popup blockers)", () => {
  type FakeTab = { closed: boolean; opener: unknown; location: { replace: ReturnType<typeof vi.fn> }; close: ReturnType<typeof vi.fn> };
  const fakeTab = (): FakeTab => {
    const tab: FakeTab = { closed: false, opener: window, location: { replace: vi.fn() }, close: vi.fn(() => { tab.closed = true; }) };
    return tab;
  };
  const DEVICE_URL = "https://auth.trygoat.ai/device?code=PHON-1234";
  const loginBody = { provider: "google", deviceCode: "dev_phone", userCode: "PHON-1234", verificationUri: DEVICE_URL, expiresAtMs: Date.now() + 600_000, intervalSec: 5 };
  const anonymousStatus = { authenticated: false, authGateRequired: true, status: "anonymous", loginUrl: "https://auth.trygoat.ai", providers: { google: "enabled", github: "disabled" }, account: null, earlyAccess: null };

  function liveStore(login: () => Promise<Response>) {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/login") return login();
      if (pathname === "/api/account/login/complete") return jsonResponse({ error: "authorization_pending" }, 428);
      return jsonResponse(anonymousStatus);
    });
    __resetCloudAccountStoreForTests({
      snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null },
      // A phone reaches the host over its LAN or Tailscale address, never loopback.
      config: { baseUrl: "http://100.101.102.103:4193", token: "tok" },
      fetchImpl: fetchMock,
    });
  }
  async function tapGoogle(container: HTMLElement) {
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-auth-gate-google]")?.click();
      await new Promise((r) => setTimeout(r, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the mocked fetch's answer reaches React, no fake child
    });
  }

  it("reserves the sign-in tab inside the tap, before the host answers, then points it at the sign-in page", async () => {
    let answer: (r: Response) => void = () => {};
    liveStore(() => new Promise<Response>((resolve) => { answer = resolve; }));
    const tab = fakeTab();
    const opened: unknown[][] = [];
    vi.spyOn(window, "open").mockImplementation((...args: unknown[]) => { opened.push(args); return tab as unknown as Window; });
    const { container } = mountGate();
    await tapGoogle(container);
    expect(opened, "a mobile browser only allows a new tab during the tap itself").toHaveLength(1);
    await act(async () => {
      answer(jsonResponse(loginBody));
      await new Promise((r) => setTimeout(r, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the mocked fetch's answer reaches React, no fake child
    });
    expect(opened).toHaveLength(1);
    expect(tab.opener, "the sign-in page cannot reach back into GOAT").toBeNull();
    expect(tab.location.replace).toHaveBeenCalledWith(DEVICE_URL);
    expect(container.querySelector("[data-auth-gate-popup-blocked]")).toBeNull();
  });

  it("says the browser blocked the tab and offers a real link to the sign-in page", async () => {
    liveStore(async () => jsonResponse(loginBody));
    vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountGate();
    await tapGoogle(container);
    expect(container.querySelector("[data-auth-gate-popup-blocked]")?.textContent).toBe(
      "Your browser didn't open the sign-in page. Tap Open sign-in page to continue.",
    );
    const link = container.querySelector<HTMLAnchorElement>("a[data-auth-gate-open-browser]");
    expect(link, "a link opens even where scripted tabs are blocked").not.toBeNull();
    expect(link!.getAttribute("href")).toBe(DEVICE_URL);
    expect(link!.target).toBe("_blank");
    expect(link!.rel).toContain("noopener");
    expect(link!.textContent).toBe("Open sign-in page");
  });

  it("closes the reserved tab and shows why when sign-in cannot start", async () => {
    liveStore(async () => jsonResponse({ error: "login service unavailable" }, 503));
    const tab = fakeTab();
    vi.spyOn(window, "open").mockImplementation(() => tab as unknown as Window);
    const { container } = mountGate();
    await tapGoogle(container);
    expect(tab.close).toHaveBeenCalled();
    expect(tab.location.replace).not.toHaveBeenCalled();
    expect(container.querySelector("[data-auth-gate-login-error]")?.textContent).toContain("login service unavailable");
  });

  it("says sign-in is unavailable instead of doing nothing when there is no host to ask", async () => {
    __resetCloudAccountStoreForTests({ snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null }, config: null });
    const tab = fakeTab();
    vi.spyOn(window, "open").mockImplementation(() => tab as unknown as Window);
    const { container } = mountGate();
    await tapGoogle(container);
    expect(tab.close).toHaveBeenCalled();
    expect(container.querySelector("[data-auth-gate-login-error]")?.textContent).toBe(
      "Sign-in can't start: this page isn't connected to a GOAT host. Reload the page and try again.",
    );
  });

  it("keeps the desktop app's opener: no tab is reserved when an opener hook is given", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const opened: string[] = [];
    const { container } = mountGate({ onOpenExternalUrl: (u) => opened.push(u) });
    await tapGoogle(container);
    expect(windowOpen).not.toHaveBeenCalled();
    expect(opened).toEqual([DEVICE_URL]);
    const link = container.querySelector<HTMLAnchorElement>("a[data-auth-gate-open-browser]");
    expect(link).not.toBeNull();
    act(() => link!.click());
    expect(opened, "the link goes through the desktop opener too").toEqual([DEVICE_URL, DEVICE_URL]);
  });
});

describe("cloudAccountClient sign-out and account-switch races", () => {
  const CONFIG = { baseUrl: "http://127.0.0.1:4193", token: "tok" } as const;

  function statusBody(accountId: string | null): Record<string, unknown> {
    return accountId === null
      ? {
          authenticated: false,
          authGateRequired: true,
          status: "anonymous",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: null,
          earlyAccess: null,
        }
      : {
          authenticated: true,
          authGateRequired: false,
          status: "signed_in",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: { accountId, email: accountId + "@example.com", displayName: accountId, provider: "google" },
          earlyAccess: {
            status: "earlyAccess",
            relayAllowed: true,
            tier: "ultra",
            hostsUsed: 1,
            maxHosts: 100,
            phonesUsed: 0,
            maxPhones: null,
            allowProxy: false,
            monthlyCapBytes: null,
          },
        };
  }

  function signedInSnapshot(accountId: string): CloudAccountStoreSnapshot {
    return {
      ...buildFakeAccountSnapshot("auth-gate"),
      fakeMode: null,
      phase: "ready",
      data: parseCloudAccountStatus(statusBody(accountId)),
    };
  }

  function loginBody(deviceCode: string): Record<string, unknown> {
    return {
      provider: "google",
      deviceCode,
      userCode: "SWCH-0001",
      verificationUri: "https://auth.trygoat.ai/device?code=SWCH-0001",
      expiresAtMs: Date.now() + 600_000,
      intervalSec: 5,
    };
  }

  function deferred<T>(): { readonly promise: Promise<T>; readonly resolve: (value: T) => void } {
    let resolve: (value: T) => void = () => undefined;
    const promise = new Promise<T>((r) => {
      resolve = r;
    });
    return { promise, resolve };
  }

  it("drops a status read that started before sign-out instead of restoring the signed-out account", async () => {
    const staleStatus = deferred<Response>();
    let statusCalls = 0;
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/status") {
        statusCalls += 1;
        return statusCalls === 1 ? staleStatus.promise : jsonResponse(statusBody(null));
      }
      if (pathname === "/api/account/logout") return jsonResponse(statusBody(null));
      return jsonResponse({}, 404);
    });
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("acct_a"), config: CONFIG, fetchImpl: fetchMock });

    // A background poll leaves while account A is signed in and is answered late, after sign-out.
    const staleRead = refreshCloudAccountStatus({ silent: true });
    await signOutCloudAccount();
    expect(getCloudAccountHttpBridge().snapshot.data?.authenticated).toBe(false);

    staleStatus.resolve(jsonResponse(statusBody("acct_a")));
    await staleRead;
    expect(getCloudAccountHttpBridge().snapshot.data?.authenticated).toBe(false);
    expect(getCloudAccountHttpBridge().snapshot.data?.account ?? null).toBeNull();
  });

  it("keeps Account B's pending sign-in while the host still reports Account A, then finishes on B", async () => {
    let hostAccount = "acct_a";
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/status") return jsonResponse(statusBody(hostAccount));
      if (pathname === "/api/account/login") return jsonResponse(loginBody("dev_switch_b"));
      if (pathname === "/api/account/login/complete") return jsonResponse({ error: "authorization_pending" }, 428);
      return jsonResponse({}, 404);
    });
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("acct_a"), config: CONFIG, fetchImpl: fetchMock });

    await beginCloudSignIn("google");
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin?.deviceCode).toBe("dev_switch_b");

    // The 2 s status poll answers with the account that is still signed in.
    await refreshCloudAccountStatus({ silent: true });
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin?.deviceCode).toBe("dev_switch_b");
    expect(getCloudAccountHttpBridge().snapshot.data?.account?.accountId).toBe("acct_a");

    // The browser finishes as Account B: the switch completes.
    hostAccount = "acct_b";
    // Let the background read started by the pending login/complete answer settle first (a silent poll skips while one is in flight).
    await new Promise((r) => setTimeout(r, 0));
    await refreshCloudAccountStatus({ silent: true });
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin).toBeNull();
    expect(getCloudAccountHttpBridge().snapshot.data?.account?.accountId).toBe("acct_b");
  });

  it("does not install a sign-in that was cancelled or signed out while it was starting", async () => {
    for (const interrupt of ["cancel", "signOut"] as const) {
      const login = deferred<Response>();
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
        if (pathname === "/api/account/login") return login.promise;
        if (pathname === "/api/account/logout") return jsonResponse(statusBody(null));
        if (pathname === "/api/account/status") return jsonResponse(statusBody(null));
        return jsonResponse({ error: "authorization_pending" }, 428);
      });
      __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("acct_a"), config: CONFIG, fetchImpl: fetchMock });

      const starting = beginCloudSignIn("google");
      if (interrupt === "cancel") cancelCloudSignIn();
      else await signOutCloudAccount();
      login.resolve(jsonResponse(loginBody("dev_late_" + interrupt)));
      await starting;

      const snap = getCloudAccountHttpBridge().snapshot;
      expect(snap.pendingLogin).toBeNull();
      expect(snap.busyAction).toBeNull();
      expect(fetchMock.mock.calls.some(([input]) => String(input).endsWith("/api/account/login/complete"))).toBe(false);
    }
  });
});
