// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AccountSettingsPage } from "./AccountSettingsPage.tsx";
import {
  EarlyAccessRedeemCard,
  isValidEarlyAccessCode,
  normalizeEarlyAccessCode,
} from "./EarlyAccessRedeemCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mount(node: React.ReactElement): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  let root: Root | null = null;
  act(() => {
    root = createRoot(container);
    root.render(node);
  });
  cleanups.push(() => {
    act(() => {
      root?.unmount();
    });
    container.remove();
  });
  return container;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("EarlyAccessRedeemCard", () => {
  it("shows an ultra limit when host usage is unknown and the count when known", () => {
    for (const [hostsUsed, expected] of [[undefined, "Up to 100 hosts"], [2, "Hosts: 2/100"]] as const) {
      const container = mount(<EarlyAccessRedeemCard earlyAccess={{ status: "active", relayAllowed: true, tier: "ultra", maxHosts: 100, hostsUsed }} />);
      const slots = container.querySelector("[data-early-access-slots]")?.textContent;
      expect(slots).toContain(expected);
      expect(slots).not.toContain("Hosts: 0/100");
    }
  });

  it("shows known host usage when phone usage is unknown", () => {
    const container = mount(<EarlyAccessRedeemCard earlyAccess={{ status: "active", relayAllowed: true, tier: "pro", maxHosts: 15, maxPhones: 5, hostsUsed: 2 }} />);
    const slots = container.querySelector("[data-early-access-slots]")?.textContent;
    expect(slots).toContain("Hosts: 2/15");
    expect(slots).toContain("Up to 5 phones");
  });
  it("normalizes and validates GOAT-XXXX-XXXX codes", () => {
    expect(normalizeEarlyAccessCode("  goat-ab12-cd34 ")).toBe("GOAT-AB12-CD34");
    expect(isValidEarlyAccessCode("goat-ab12-cd34")).toBe(true);
    expect(isValidEarlyAccessCode("BAD-1234-5678")).toBe(false);
    expect(isValidEarlyAccessCode("GOAT-123-4567")).toBe(false);
  });

  it("shows waitlist badge, rejects invalid format locally, redeems Free (3 hosts/2 phones/200 GiB), and upgrades to Ultra", async () => {
    const onRedeem = vi
      .fn()
      .mockResolvedValueOnce({
        status: "early_access",
        relayAllowed: true,
        tier: "free",
        maxHosts: 3,
        maxPhones: 2,
        allowProxy: false,
        monthlyCapBytes: 200 * 1024 * 1024 * 1024,
      })
      .mockResolvedValueOnce({
        status: "early_access",
        relayAllowed: true,
        tier: "ultra",
        maxHosts: 100,
        maxPhones: null,
        allowProxy: false,
        monthlyCapBytes: null,
      });

    const container = mount(
      <EarlyAccessRedeemCard
        earlyAccess={{ status: "waitlist", relayAllowed: false }}
        onRedeemCode={onRedeem}
      />,
    );

    expect(container.querySelector("[data-early-access-badge='waitlist']")).not.toBeNull();
    const input = container.querySelector<HTMLInputElement>("[data-early-access-code-input]")!;
    const form = container.querySelector("form")!;

    // Invalid code fails client-side without invoking callback.
    act(() => {
      setInputValue(input, "INVALID");
    });
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(onRedeem).not.toHaveBeenCalled();
    expect(container.querySelector("[data-early-access-error]")).not.toBeNull();

    // Valid lowercase code is normalized and upgrades waitlist -> Free tier.
    act(() => {
      setInputValue(input, "goat-ab12-cd34");
    });
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(onRedeem).toHaveBeenNthCalledWith(1, "GOAT-AB12-CD34");
    expect(container.querySelector("[data-early-access-badge='early_access']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-tier='free']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-proxy-unlocked]")).toBeNull();
    expect(container.querySelector("[data-early-access-slots]")?.textContent).toContain("3");
    expect(container.querySelector("[data-early-access-slots]")?.textContent).toContain("2");
    expect(container.querySelector("[data-early-access-quota]")?.textContent).toContain("200");

    // Upgrade invite code from Free -> Ultra unlocks 100 hosts, unlimited phones, unlimited relay, and NO proxy badge.
    const upgradeInput = container.querySelector<HTMLInputElement>("[data-early-access-code-input]")!;
    const upgradeForm = container.querySelector("form")!;
    act(() => {
      setInputValue(upgradeInput, "GOAT-ULTR-9999");
    });
    await act(async () => {
      upgradeForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(onRedeem).toHaveBeenNthCalledWith(2, "GOAT-ULTR-9999");
    expect(container.querySelector("[data-early-access-tier='ultra']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-proxy-unlocked]")).toBeNull();
    expect(container.querySelector("[data-early-access-slots]")?.textContent).toContain("100");
    expect(container.querySelector("[data-early-access-slots]")?.textContent).toContain("Unlimited phones");
    expect(container.querySelector("[data-early-access-quota]")?.textContent).toContain("Unlimited");
    // Once Ultra, no further upgrade form is needed.
    expect(container.querySelector("form")).toBeNull();
  });

  it("fails closed to Waitlist when goat-cloud returns status=active with tier=waitlist and relayAllowed=false", () => {
    const onRedeem = vi.fn();
    const container = mount(
      <EarlyAccessRedeemCard
        earlyAccess={{
          status: "active",
          tier: "waitlist",
          relayAllowed: false,
          maxHosts: 0,
          maxPhones: 0,
          allowProxy: false,
          monthlyCapBytes: null,
        }}
        onRedeemCode={onRedeem}
      />,
    );
    expect(container.querySelector("[data-early-access-badge='waitlist']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-tier='waitlist']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-active-summary]")).toBeNull();
    expect(container.querySelector("[data-early-access-quota]")).toBeNull();
    expect(container.querySelector("[data-early-access-code-input]")).not.toBeNull();
  });

  it("renders Pro tier split host/phone usage counts accurately", () => {
    const container = mount(
      <EarlyAccessRedeemCard
        earlyAccess={{
          status: "active",
          relayAllowed: true,
          tier: "pro",
          hostsUsed: 4,
          maxHosts: 15,
          phonesUsed: 1,
          maxPhones: 5,
          allowProxy: false,
          monthlyCapBytes: 1000 * 1024 * 1024 * 1024,
        }}
      />,
    );
    expect(container.querySelector("[data-early-access-tier='pro']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-slots]")?.textContent).toContain("4/15");
    expect(container.querySelector("[data-early-access-slots]")?.textContent).toContain("1/5");
    expect(container.querySelector("[data-early-access-quota]")?.textContent).toContain("1000");
    expect(container.querySelector("[data-early-access-proxy-unlocked]")).toBeNull();
  });

  it("surfaces server redemption errors without falsely unlocking early access", async () => {
    const onRedeem = vi.fn().mockRejectedValue(new Error("this early-access invite code has expired"));
    const container = mount(
      <EarlyAccessRedeemCard
        earlyAccess={{ status: "waitlist", relayAllowed: false }}
        onRedeemCode={onRedeem}
      />,
    );
    const input = container.querySelector<HTMLInputElement>("[data-early-access-code-input]")!;
    const form = container.querySelector("form")!;

    act(() => {
      setInputValue(input, "GOAT-EXPD-0001");
    });
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(container.querySelector("[data-early-access-badge='waitlist']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-error]")?.textContent).toContain("expired");
  });

  it("renders inside AccountSettingsPage when earlyAccess props are supplied", () => {
    const container = mount(
      <AccountSettingsPage
        session={{
          status: "signed_in",
          profile: { accountId: "acct_1", displayName: "Jun", email: "jun@example.com" },
        }}
        earlyAccess={{
          status: "early_access",
          relayAllowed: true,
          tier: "free",
          maxHosts: 3,
          maxPhones: 2,
          allowProxy: false,
          monthlyCapBytes: 200 * 1024 * 1024 * 1024,
        }}
      />,
    );
    expect(container.querySelector("[data-account-early-access-card]")).not.toBeNull();
    expect(container.querySelector("[data-early-access-badge='early_access']")).not.toBeNull();
    expect(container.querySelector("[data-early-access-tier='free']")).not.toBeNull();
  });
});
