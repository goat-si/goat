// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";
import { OnboardingJoinPeer, type DiscoveredPeer } from "./OnboardingJoinPeer.tsx";
import { OnboardingSasVerify } from "./OnboardingSasVerify.tsx";
import { formatSasCode } from "./onboardingStyles.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

function mount(node: ReactNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  act(() => {
    root.render(node);
  });

  const rerender = (next: ReactNode) => {
    act(() => {
      root.render(next);
    });
  };

  cleanups.push(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  return { container, rerender };
}

function requireEl<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (!found) {
    throw new Error(`Expected element matching selector: ${selector}`);
  }
  return found;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (!setter) {
    throw new Error("Could not resolve native HTMLInputElement value setter");
  }
  setter.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(() => {
  localStorage.clear();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    cleanup();
  }
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  localStorage.clear();
  document.body.innerHTML = "";
});

describe("formatSasCode", () => {
  it("formats 6-digit SAS codes into spaced 3-digit groups", () => {
    expect(formatSasCode("123456")).toBe("123 456");
    expect(formatSasCode(" 908 712 ")).toBe("908 712");
    expect(formatSasCode("42-91-03")).toBe("429 103");
  });
});

describe("onboarding copy", () => {
  it("keeps onboarding Korean in one polite register: ~해요, never ~습니다 (P2-I18N)", () => {
    const catalog = JSON.parse(fs.readFileSync(path.join(import.meta.dirname, "../i18n/translations/ko/onboarding.json"), "utf8")) as Record<string, string>;
    const formal = Object.entries(catalog).filter(([, value]) => /(습니다|입니다)/.test(value)).map(([key]) => key);
    expect(formal).toEqual([]);
  });
});

describe("J2 OnboardingJoinPeer", () => {
  const samplePeers: ReadonlyArray<DiscoveredPeer> = [
    {
      id: "peer-lan-1",
      name: "studio-a",
      source: "lan",
      online: true,
      platform: "macOS",
      addressHint: "192.168.1.24",
    },
    {
      id: "peer-acct-1",
      name: "Office Mini",
      source: "account",
      online: false,
      platform: "macOS",
    },
  ];

  it("separates LAN mDNS and account peers cleanly, disables offline connect, and triggers rescan", () => {
    const onConnectPeer = vi.fn();
    const onRescan = vi.fn();
    const { container } = mount(
      <OnboardingJoinPeer
        peers={samplePeers}
        scanning={false}
        onConnectPeer={onConnectPeer}
        onRescan={onRescan}
      />,
    );

    const lanGroup = requireEl<HTMLElement>(container, '[data-peer-group="lan"]');
    const accountGroup = requireEl<HTMLElement>(container, '[data-peer-group="account"]');
    expect(lanGroup.textContent).toContain("On this local network");
    expect(lanGroup.textContent).toContain("studio-a");
    expect(lanGroup.textContent).toContain("Local network");

    expect(accountGroup.textContent).toContain("Your machines");
    expect(accountGroup.textContent).toContain("Office Mini");
    expect(accountGroup.textContent).toContain("Account");

    const lanConnect = requireEl<HTMLButtonElement>(
      container,
      'button[data-peer-connect="peer-lan-1"]',
    );
    const offlineConnect = requireEl<HTMLButtonElement>(
      container,
      'button[data-peer-connect="peer-acct-1"]',
    );
    expect(lanConnect.disabled).toBe(false);
    expect(offlineConnect.disabled).toBe(true);

    act(() => {
      lanConnect.click();
    });
    expect(onConnectPeer).toHaveBeenCalledWith(samplePeers[0]);

    const rescanBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-onboarding-action="rescan"]',
    );
    act(() => {
      rescanBtn.click();
    });
    expect(onRescan).toHaveBeenCalledTimes(1);
  });

  it("shows scanning status, empty state, and manual invite code fallback submission", () => {
    const onSubmitInviteCode = vi.fn();
    const { container, rerender } = mount(
      <OnboardingJoinPeer
        peers={[]}
        scanning={true}
        onConnectPeer={() => {}}
        onSubmitInviteCode={onSubmitInviteCode}
      />,
    );

    expect(container.querySelector('[data-onboarding-scanning="true"]')).not.toBeNull();
    expect(container.textContent).toContain("Looking for machines on your local network…");

    rerender(
      <OnboardingJoinPeer
        peers={[]}
        scanning={false}
        onConnectPeer={() => {}}
        onSubmitInviteCode={onSubmitInviteCode}
      />,
    );

    expect(container.querySelector('[data-onboarding-empty="true"]')).not.toBeNull();
    const input = requireEl<HTMLInputElement>(
      container,
      'form[data-onboarding-manual-form="true"] input',
    );
    const submitBtn = requireEl<HTMLButtonElement>(
      container,
      'form[data-onboarding-manual-form="true"] button[type="submit"]',
    );
    expect(submitBtn.disabled).toBe(true);

    act(() => {
      setInputValue(input, "  goat-invite-9876  ");
    });
    expect(submitBtn.disabled).toBe(false);

    act(() => {
      submitBtn.click();
    });
    expect(onSubmitInviteCode).toHaveBeenCalledWith("goat-invite-9876");
  });
});

describe("J3 OnboardingSasVerify", () => {
  it("formats the 6-digit SAS code and wires confirm and mismatch actions", () => {
    const onConfirm = vi.fn();
    const onMismatch = vi.fn();
    const { container } = mount(
      <OnboardingSasVerify
        peerName="studio-a"
        sasCode="482910"
        stepCurrent={3}
        stepTotal={3}
        onConfirm={onConfirm}
        onMismatch={onMismatch}
      />,
    );

    const codeOutput = requireEl<HTMLElement>(container, '[data-onboarding-sas-code="true"]');
    expect(codeOutput.textContent).toBe("482 910");
    expect(container.textContent).toContain("studio-a");
    expect(container.textContent).toContain(
      "Stop here and start pairing again if the two codes differ.",
    );

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-onboarding-action="sas-confirm"]',
      ).click();
    });
    expect(onConfirm).toHaveBeenCalledTimes(1);

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-onboarding-action="sas-mismatch"]',
      ).click();
    });
    expect(onMismatch).toHaveBeenCalledTimes(1);
  });
});

describe("J4 HomeAdmissionCard", () => {
  it("shows peer metadata, formatted SAS code, Allow/Deny actions, and pending state", () => {
    const onAllow = vi.fn();
    const onDeny = vi.fn();
    const request = {
      id: "req-42",
      machineName: "Travel Book",
      platform: "macOS",
      source: "lan" as const,
      sasCode: "731204",
    };

    const { container, rerender } = mount(
      <HomeAdmissionCard request={request} onAllow={onAllow} onDeny={onDeny} />,
    );

    expect(container.textContent).toContain("Travel Book wants to join your Home");
    expect(container.textContent).toContain("Local network");
    expect(
      requireEl<HTMLElement>(container, '[data-admission-sas-code="true"]').textContent,
    ).toBe("731 204");

    act(() => {
      requireEl<HTMLButtonElement>(container, 'button[data-admission-action="allow"]').click();
      requireEl<HTMLButtonElement>(container, 'button[data-admission-action="deny"]').click();
    });
    expect(onAllow).toHaveBeenCalledWith("req-42");
    expect(onDeny).toHaveBeenCalledWith("req-42");

    rerender(
      <HomeAdmissionCard
        request={request}
        pendingAction="allow"
        onAllow={onAllow}
        onDeny={onDeny}
      />,
    );
    const allowBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-admission-action="allow"]',
    );
    const denyBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-admission-action="deny"]',
    );
    expect(allowBtn.disabled).toBe(true);
    expect(denyBtn.disabled).toBe(true);
    expect(allowBtn.textContent).toBe("Updating…");
  });
});

describe("onboarding quiet-chrome design guard", () => {
  it("contains zero raw hex literals and zero CSS gradients across onboarding files", () => {
    const dir = import.meta.dirname;
    const files = fs
      .readdirSync(dir)
      .filter((name) => !name.endsWith(".test.ts") && !name.endsWith(".test.tsx"));

    for (const file of files) {
      const source = fs.readFileSync(path.join(dir, file), "utf8");
      const rawHexes = source.match(/#[0-9a-fA-F]{3,8}\b/g);
      expect(rawHexes, `${file} contains raw hex literal(s): ${rawHexes?.join(", ")}`).toBeNull();
      expect(source).not.toMatch(/(?:linear|radial|conic)-gradient\(/i);
    }
  });
});
