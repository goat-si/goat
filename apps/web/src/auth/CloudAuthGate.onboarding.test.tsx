// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { CloudAuthGate } from "./CloudAuthGate.tsx";
import type { CloudAccountStatusPayload } from "./cloudAccountCodec.ts";
import { __resetCloudAccountStoreForTests, buildFakeAccountSnapshot, refreshCloudAccountStatus } from "./cloudAccountClient.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function jsonResponse(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const roots: Array<{ unmount: () => void; container: HTMLElement }> = [];

function mountGate(props: Parameters<typeof CloudAuthGate>[0] = {}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(CloudAuthGate, props));
  });
  roots.push({ unmount: () => act(() => root.unmount()), container });
  return { container };
}

beforeEach(() => {
  setWebLocaleForTest("en");
  localStorage.clear();
});

afterEach(() => {
  while (roots.length > 0) {
    const item = roots.pop()!;
    item.unmount();
    item.container.remove();
  }
  __resetCloudAccountStoreForTests();
  vi.restoreAllMocks();
});

describe("CloudAuthGate onboarding lifecycle regressions", () => {
  it("preserves prior signed-in snapshot on transient 503 pen_unavailable without logging the user out", async () => {
    const signedInData: CloudAccountStatusPayload = {
      status: "signed_in",
      loginUrl: "https://auth.trygoat.ai",
      authenticated: true,
      authGateRequired: false,
      providers: { google: "enabled", github: "disabled" },
      account: { accountId: "acct_1", provider: "google", email: "dev@example.com", displayName: "Dev" },
      earlyAccess: {
        status: "active",
        tier: "pro",
        relayAllowed: true,
        hostsUsed: 1,
        maxHosts: 10,
        phonesUsed: 0,
        maxPhones: 5,
        allowProxy: false,
        monthlyCapBytes: null,
      },
    };
    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: async () => jsonResponse({ error: "pen_unavailable", message: "Pen is starting" }, 503),
      snapshot: {
        phase: "ready",
        data: signedInData,
        error: null,
        pendingLogin: null,
        loginExpired: false,
        loginError: null,
        busyAction: null,
        nowMs: Date.now(),
        fakeMode: null,
      },
    });
    const { container } = mountGate();
    const result = await refreshCloudAccountStatus({ silent: true });
    expect(result?.authenticated).toBe(true);
    expect(result?.account?.accountId).toBe("acct_1");
    expect(container.querySelector("[data-cloud-auth-gate]")).toBeNull();
  });

  it("keeps CloudAuthGate mounted on live invite redeem to show confirmation and call onUnlocked on Continue", async () => {
    const waitlistData: CloudAccountStatusPayload = {
      status: "signed_in",
      loginUrl: "https://auth.trygoat.ai",
      authenticated: true,
      authGateRequired: true,
      providers: { google: "enabled", github: "disabled" },
      account: { accountId: "acct_wl", provider: "google", email: "wl@example.com", displayName: "WL" },
      earlyAccess: {
        status: "waitlist",
        tier: "waitlist",
        relayAllowed: false,
        hostsUsed: null,
        maxHosts: null,
        phonesUsed: null,
        maxPhones: null,
        allowProxy: false,
        monthlyCapBytes: null,
      },
    };
    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: async (input) => {
        if (String(input).endsWith("/api/account/redeem")) {
          return jsonResponse({
            earlyAccess: { status: "active", tier: "early_access", relayAllowed: true, allowProxy: false },
            message: "Early access unlocked.",
          });
        }
        return jsonResponse({
          ...waitlistData,
          authGateRequired: false,
          earlyAccess: { status: "active", tier: "early_access", relayAllowed: true, allowProxy: false },
        });
      },
      snapshot: {
        phase: "ready",
        data: waitlistData,
        error: null,
        pendingLogin: null,
        loginExpired: false,
        loginError: null,
        busyAction: null,
        nowMs: Date.now(),
        fakeMode: null,
      },
    });
    const onUnlocked = vi.fn();
    const { container } = mountGate({ onUnlocked });
    const input = container.querySelector<HTMLInputElement>("[data-auth-gate-invite-input]");
    expect(input).not.toBeNull();
    // Enter must never sign out: the code field has the focus, the button beside the address does not.
    expect(document.activeElement).toBe(input);
    expect(container.querySelector("h1")?.textContent).toBe("Early access required");
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      setter.call(input, "  GOAT-ABCD-1234  ");
      input!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const form = container.querySelector<HTMLFormElement>("form");
    expect(form).not.toBeNull();
    await act(async () => {
      form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      await Promise.resolve();
      await Promise.resolve();
    });
    const continueBtn = container.querySelector<HTMLButtonElement>("[data-auth-gate-continue]");
    expect(continueBtn).not.toBeNull();
    expect(document.activeElement).toBe(continueBtn);
    expect(container.querySelector("h1")?.textContent).toBe("Early access is on");
    expect(container.textContent).not.toContain("on the waitlist");
    act(() => {
      continueBtn!.click();
    });
    expect(onUnlocked).toHaveBeenCalledTimes(1);
  });

  it.each(["conflict_non_solo", "refused", "expired"] as const)("%s says the join stopped, never that it goes on", (state) => {
    const scene = buildFakeAccountSnapshot("auth-gate-mesh-conflict");
    const data = scene.data!;
    const { container } = mountGate({ snapshotOverride: { ...scene, data: { ...data, meshJoin: { ...data.meshJoin!, state } } } });
    expect(container.textContent).toContain("Joining has stopped.");
    expect(container.textContent).not.toContain("continues in the background");
    expect(container.querySelector("[data-auth-gate-skip-local]")?.textContent).toBe("Start on this computer");
  });

  it("has a strip along its top edge that moves the desktop window", () => {
    const { container } = mountGate({ snapshotOverride: buildFakeAccountSnapshot("auth-gate-waitlist") });
    const strip = container.querySelector<HTMLElement>("[data-cloud-auth-gate] > [data-auth-gate-drag]")!;
    expect(strip.classList.contains("drag-region")).toBe(true);
    expect(strip.style.height).toBe("40px");
    expect(strip.style.zIndex, "under the card, so every control stays clickable").toBe("-1");
  });
});
