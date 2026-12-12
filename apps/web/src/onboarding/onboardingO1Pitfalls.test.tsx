// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import {
  CloudAuthGate,
  shouldShowCloudAuthGate,
} from "../auth/CloudAuthGate.tsx";
import {
  __resetCloudAccountStoreForTests,
  beginCloudSignIn,
  refreshCloudAccountStatus,
  useCloudAccountStore,
} from "../auth/cloudAccountClient.ts";
import { buildHostedWebOAuthStartUrl } from "../hosted/hostedAuth.ts";
import {
  formatEarlyAccessInputChange,
  isValidEarlyAccessCode,
  normalizeEarlyAccessCode,
} from "../settings/EarlyAccessRedeemCard.tsx";
import { OnboardingIdentity } from "./OnboardingIdentity.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function mount(element: React.ReactNode): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(element);
  });
  return container;
}

beforeEach(() => {
  localStorage.clear();
  __resetCloudAccountStoreForTests();
});

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
  __resetCloudAccountStoreForTests();
  vi.useRealTimers();
});

describe("O1-04: Early-access / invite code normalization", () => {
  it("extracts valid codes from pasted URLs, Unicode dashes, spaces, and lowercase", () => {
    expect(normalizeEarlyAccessCode("https://trygoat.ai/invite?code=goat-ab12-cd34&ref=mail")).toBe("GOAT-AB12-CD34");
    expect(normalizeEarlyAccessCode("  goat — ab12 – cd34  ")).toBe("GOAT-AB12-CD34");
    expect(normalizeEarlyAccessCode("GOAT AB12 CD34")).toBe("GOAT-AB12-CD34");
    expect(isValidEarlyAccessCode("https://trygoat.ai/invite?code=goat—ab12—cd34")).toBe(true);
    expect(formatEarlyAccessInputChange("https://trygoat.ai/invite?code=goat-ab12-cd34")).toBe("GOAT-AB12-CD34");
    // Unmatched input is NOT truncated to 14 characters so the user can edit it.
    const partial = "https://trygoat.ai/invite?code=GOAT-AB";
    expect(formatEarlyAccessInputChange(partial)).toBe(partial);
  });
});

describe("O1-05: Hosted Google OAuth account selection", () => {
  it("appends prompt=select_account for Google only, never GitHub", () => {
    const google = buildHostedWebOAuthStartUrl("google", "https://app.trygoat.ai");
    expect(google).toContain("prompt=select_account");
    const github = buildHostedWebOAuthStartUrl("github", "https://app.trygoat.ai");
    expect(github).not.toContain("prompt=");
  });
});

describe("O1-03 & O1-06: CloudAuthGate error visibility, 404 non-blocking, clock skew & wake", () => {
  it("shows CloudAuthGate on hard status error when not locally skipped, and keeps local skip working", () => {
    const errSnap = {
      phase: "error" as const,
      data: null,
      error: "captive portal HTML response",
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs: Date.now(),
      fakeMode: null,
      skippedLocal: false,
    };
    expect(shouldShowCloudAuthGate(errSnap, false)).toBe(true);
    expect(shouldShowCloudAuthGate({ ...errSnap, skippedLocal: true }, false)).toBe(false);

    const el = mount(<CloudAuthGate snapshotOverride={errSnap} />);
    expect(el.querySelector("[data-auth-gate-error]")).not.toBeNull();
    expect(el.querySelector("[data-auth-gate-skip-local]")).not.toBeNull();
    const detailsBtn = el.querySelector<HTMLButtonElement>("button[aria-expanded]");
    act(() => {
      detailsBtn?.click();
    });
    expect(el.textContent).toContain("captive portal HTML response");
  });

  it("keeps HTTP 404 non-blocking (idle, never error) for hosts without /api/account/status", async () => {
    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: (async () => new Response("Not Found", { status: 404 })) as typeof fetch,
    });
    let latestPhase = "";
    function Probe() {
      latestPhase = useCloudAccountStore(true).phase;
      return null;
    }
    mount(<Probe />);
    await act(async () => {
      await refreshCloudAccountStatus();
    });
    expect(latestPhase).toBe("idle");
  });

  it("uses expiresInSec for local deadline (clock-skew immune) and wakes wedged login without cancelling timers", async () => {
    let wakeCb: (() => void) | null = null;
    const prevDesktop = window.goat2Desktop;
    (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = {
      onSystemWake: (cb: () => void) => {
        wakeCb = cb;
        return () => {
          wakeCb = null;
        };
      },
    };
    let completeCalls = 0;
    let firstAborted = false;
    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/api/account/login")) {
          // Skewed host timestamp in the past, but expiresInSec = 600 must keep login alive!
          return new Response(
            JSON.stringify({
              provider: "google",
              deviceCode: "dev-skew",
              userCode: "SKEW-1234",
              verificationUri: "https://auth.trygoat.ai/device",
              expiresAtMs: Date.now() - 60_000,
              expiresInSec: 600,
              intervalSec: 5,
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        if (url.endsWith("/api/account/login/complete")) {
          completeCalls += 1;
          if (completeCalls === 1) {
            return new Promise<Response>((_resolve, reject) => {
              init?.signal?.addEventListener("abort", () => {
                firstAborted = true;
                reject(new DOMException("Aborted", "AbortError"));
              });
            });
          }
          return new Response(
            JSON.stringify({
              authenticated: true,
              authGateRequired: false,
              status: "authenticated",
              loginUrl: "https://auth.trygoat.ai",
              providers: { google: "enabled", github: "enabled" },
              account: { accountId: "acct-1", email: "user@example.com", provider: "google" },
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({
            authenticated: false,
            authGateRequired: true,
            status: "unauthenticated",
            loginUrl: "https://auth.trygoat.ai",
            providers: { google: "enabled", github: "enabled" },
            account: null,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }) as typeof fetch,
    });
    try {
      let snap: ReturnType<typeof useCloudAccountStore> | null = null;
      function Probe() {
        snap = useCloudAccountStore(true);
        return null;
      }
      mount(<Probe />);
      await act(async () => {
        await Promise.resolve();
      });
      await act(async () => {
        await beginCloudSignIn("google");
      });
      expect(snap!.loginExpired).toBe(false);
      expect(snap!.pendingLogin).not.toBeNull();
      expect(completeCalls).toBe(1);
      expect(wakeCb).not.toBeNull();
      await act(async () => {
        wakeCb?.();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(firstAborted).toBe(true);
      expect(completeCalls).toBe(2);
      expect(snap!.data?.authenticated).toBe(true);
    } finally {
      (window as unknown as { goat2Desktop?: unknown }).goat2Desktop = prevDesktop;
    }
  });
});

describe("O1-09: OnboardingIdentity machine slug quick-fix", () => {
  const baseIdentity: MachineIdentity = {
    ownerName: "Jun",
    suggestedOwnerName: "Jun",
    machineName: "macbook",
    suggestedMachineName: "macbook",
    needsConfirmation: true,
    sharedName: null,
    account: "anonymous",
    tailscale: "running",
    machines: 1,
  };

  it("offers a valid slug suggestion for mixed-case/spaced and Korean names and hides it when no slug exists", () => {
    const el = mount(
      <OnboardingIdentity identity={baseIdentity} mode="first_run" onSave={async () => ({ ok: true })} />,
    );
    const input = el.querySelector<HTMLInputElement>("[data-identity-machine]")!;
    const setValue = (val: string) => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      act(() => {
        setter.call(input, val);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    setValue("My Work Mac");
    const suggestBtn = el.querySelector<HTMLButtonElement>("[data-identity-use-slug]");
    expect(suggestBtn).not.toBeNull();
    expect(suggestBtn!.textContent).toContain("my-work-mac");
    act(() => {
      suggestBtn!.click();
    });
    expect(input.value).toBe("my-work-mac");
    expect(el.querySelector("[data-identity-use-slug]")).toBeNull();

    // Korean input romanizes to a valid Pen slug via machineSlug.ts
    setValue("준의 맥북");
    const koSuggest = el.querySelector<HTMLButtonElement>("[data-identity-use-slug]");
    expect(koSuggest).not.toBeNull();

    // Symbol-only input produces no valid ASCII slug -> button stays hidden
    setValue("!!!");
    expect(el.querySelector("[data-identity-use-slug]")).toBeNull();
  });
});

describe("first-run identity dialog and IME composition (issue 5566)", () => {
  it("keeps the dialog open for an IME composition's Escape in the name field and cancels on a plain Escape", () => {
    const onCancel = vi.fn();
    const el = mount(
      <OnboardingIdentity
        identity={{ ownerName: "Jun", suggestedOwnerName: "Jun", machineName: "macbook", suggestedMachineName: "macbook", needsConfirmation: true, sharedName: null, account: "anonymous", tailscale: "running", machines: 1 }}
        mode="first_run"
        onSave={async () => ({ ok: true })}
        onCancel={onCancel}
      />,
    );
    const input = el.querySelector<HTMLInputElement>("[data-identity-machine]")!;
    for (const shape of IME_ESCAPE_SHAPES) act(() => input.dispatchEvent(imeEscape(shape)));
    expect(onCancel).not.toHaveBeenCalled();
    act(() => input.dispatchEvent(plainEscape()));
    expect(onCancel).toHaveBeenCalledOnce();
  });
});
