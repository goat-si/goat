// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";
import {
  ActiveRunQuitDialog,
  FIRST_CLOSE_NOTICE_DISMISSED_KEY,
  FirstCloseResidencyNotice,
  HomeAdmissionCard,
  HomeOfflineDockPrompt,
  MENU_BAR_RESIDENCY_STORAGE_KEY,
  OnboardingFlow,
  OnboardingHomeChoice,
  OnboardingJoinPeer,
  OnboardingSasVerify,
  formatSasCode,
  readFirstCloseNoticeDismissed,
  readMenuBarResidencyEnabled,
  resetResidencyPreferences,
  writeFirstCloseNoticeDismissed,
  writeMenuBarResidencyEnabled,
  type DiscoveredPeer,
} from "./index.ts";
import {
  isMenuBarResidencySupported,
  setMenuBarResidencyEnabled,
  setMenuBarResidencySupportedForTest,
} from "./residencyStore.ts";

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
  resetResidencyPreferences();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    cleanup();
  }
  resetResidencyPreferences();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  localStorage.clear();
  document.body.innerHTML = "";
});

describe("residencyStore & formatSasCode", () => {
  it("defaults menu-bar residency ON and syncs writes, resets, and storage events", () => {
    expect(readMenuBarResidencyEnabled()).toBe(true);
    expect(readFirstCloseNoticeDismissed()).toBe(false);

    writeMenuBarResidencyEnabled(false);
    expect(readMenuBarResidencyEnabled()).toBe(false);
    expect(localStorage.getItem(MENU_BAR_RESIDENCY_STORAGE_KEY)).toBe("false");

    writeFirstCloseNoticeDismissed(true);
    expect(readFirstCloseNoticeDismissed()).toBe(true);
    expect(localStorage.getItem(FIRST_CLOSE_NOTICE_DISMISSED_KEY)).toBe("true");

    resetResidencyPreferences();
    expect(readMenuBarResidencyEnabled()).toBe(true);
    expect(readFirstCloseNoticeDismissed()).toBe(false);
  });

  it("detects desktop residency capability and forwards setMenuBarResidencyEnabled to desktop bridge", () => {
    expect(isMenuBarResidencySupported()).toBe(false);

    setMenuBarResidencySupportedForTest(true);
    expect(isMenuBarResidencySupported()).toBe(true);
    setMenuBarResidencySupportedForTest(null);
    expect(isMenuBarResidencySupported()).toBe(false);

    // A desktop preload exposing only platform without setMenuBarResidency stays hidden (no dead toggle).
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
    };
    expect(isMenuBarResidencySupported()).toBe(false);

    const setMenuBarResidency = vi.fn<(enabled: boolean) => void>();
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      setMenuBarResidency,
    };
    expect(isMenuBarResidencySupported()).toBe(true);

    setMenuBarResidencyEnabled(false);
    expect(readMenuBarResidencyEnabled()).toBe(false);
    expect(setMenuBarResidency).toHaveBeenCalledWith(false);

    setMenuBarResidencyEnabled(true);
    expect(readMenuBarResidencyEnabled()).toBe(true);
    expect(setMenuBarResidency).toHaveBeenLastCalledWith(true);
  });

  it("formats 6-digit SAS codes into spaced 3-digit groups", () => {
    expect(formatSasCode("123456")).toBe("123 456");
    expect(formatSasCode(" 908 712 ")).toBe("908 712");
    expect(formatSasCode("42-91-03")).toBe("429 103");
  });
});

describe("J1 OnboardingHomeChoice", () => {
  it("renders menu-bar residency ON by default, mirrors store changes, and dispatches Home/Join actions", () => {
    const onChooseHome = vi.fn();
    const onChooseJoin = vi.fn();
    const { container } = mount(
      <OnboardingHomeChoice
        stepCurrent={1}
        stepTotal={3}
        onChooseHome={onChooseHome}
        onChooseJoin={onChooseJoin}
      />,
    );

    expect(container.textContent).toContain("Make this Mac your Home");
    expect(container.textContent).toContain("Step 1 of 3");

    const toggle = requireEl<HTMLButtonElement>(
      container,
      'button[role="switch"][data-onboarding-residency-switch="true"]',
    );
    expect(toggle.getAttribute("aria-checked")).toBe("true");

    act(() => {
      toggle.click();
    });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(readMenuBarResidencyEnabled()).toBe(false);

    const homeBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-onboarding-action="choose-home"]',
    );
    act(() => {
      homeBtn.click();
    });
    expect(onChooseHome).toHaveBeenCalledWith(false);

    const joinBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-onboarding-action="choose-join"]',
    );
    act(() => {
      joinBtn.click();
    });
    expect(onChooseJoin).toHaveBeenCalledTimes(1);
  });

  it("renders Korean localization via useWebT", () => {
    setWebLocaleForTest("ko");
    const { container } = mount(
      <OnboardingHomeChoice onChooseHome={() => {}} onChooseJoin={() => {}} />,
    );
    expect(container.textContent).toContain("이 Mac을 홈으로 설정");
    expect(container.textContent).toContain("다른 기기로 참여");
    expect(container.textContent).toContain("메뉴 막대에서 GOAT 계속 실행");
  });

  it("names the system tray on Windows and Linux instead of the macOS menu bar (P2-I18N-01)", () => {
    for (const [platform, noun] of [["win32", "PC"], ["linux", "computer"]] as const) {
      (window as { goat2Desktop?: unknown }).goat2Desktop = { platform };
      const { container } = mount(<OnboardingHomeChoice onChooseHome={() => {}} onChooseJoin={() => {}} />);
      expect(container.textContent).toContain("Make this " + noun + " your Home");
      expect(container.textContent).toContain("Keep GOAT running in the system tray");
      expect(container.textContent).toContain("Closing the window hides GOAT to the system tray");
      expect(container.textContent).not.toContain("menu bar");
      const notice = mount(<FirstCloseResidencyNotice ignorePersistedDismissal />).container;
      expect(notice.textContent).toContain("GOAT is still running in the system tray");
    }
    setWebLocaleForTest("ko");
    const { container } = mount(<OnboardingHomeChoice onChooseHome={() => {}} onChooseJoin={() => {}} />);
    expect(container.textContent).toContain("시스템 트레이에서 GOAT 계속 실행");
    expect(container.textContent).not.toContain("메뉴 막대");
  });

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

describe("J5 HomeOfflineDockPrompt", () => {
  it("renders offline Home status, last-seen label, wake guidance, and all three actions", () => {
    const onRetry = vi.fn();
    const onPromoteToHome = vi.fn();
    const onContinueOffline = vi.fn();
    const { container, rerender } = mount(
      <HomeOfflineDockPrompt
        homeName="studio-a"
        lastSeenLabel="10 minutes ago"
        onRetry={onRetry}
        onPromoteToHome={onPromoteToHome}
        onContinueOffline={onContinueOffline}
      />,
    );

    expect(container.textContent).toContain("studio-a is currently offline");
    expect(container.textContent).toContain("Last reachable 10 minutes ago");
    expect(container.textContent).toContain("Wake studio-a");

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-home-offline-action="retry"]',
      ).click();
      requireEl<HTMLButtonElement>(
        container,
        'button[data-home-offline-action="promote"]',
      ).click();
      requireEl<HTMLButtonElement>(
        container,
        'button[data-home-offline-action="continue-offline"]',
      ).click();
    });
    expect(onRetry).toHaveBeenCalledTimes(1);
    expect(onPromoteToHome).toHaveBeenCalledTimes(1);
    expect(onContinueOffline).toHaveBeenCalledTimes(1);

    rerender(
      <HomeOfflineDockPrompt
        homeName="studio-a"
        checking={true}
        onRetry={onRetry}
        onPromoteToHome={onPromoteToHome}
      />,
    );
    const retryBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-home-offline-action="retry"]',
    );
    expect(retryBtn.disabled).toBe(true);
    expect(retryBtn.textContent).toBe("Checking…");
  });
});

describe("MenuBarResidencyPrompts", () => {
  it("shows first-close notice once, opens Settings, and persists dismissal", () => {
    const onOpenSettings = vi.fn();
    const onDismiss = vi.fn();
    const { container } = mount(
      <FirstCloseResidencyNotice onOpenSettings={onOpenSettings} onDismiss={onDismiss} />,
    );

    const notice = requireEl<HTMLElement>(container, '[data-residency-first-close-notice="true"]');
    expect(notice.textContent).toContain(
      "GOAT is still running in the menu bar · Change in Settings",
    );

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-residency-action="open-settings"]',
      ).click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-residency-action="dismiss-notice"]',
      ).click();
    });
    expect(onDismiss).toHaveBeenCalledTimes(1);
    expect(readFirstCloseNoticeDismissed()).toBe(true);
    expect(container.querySelector('[data-residency-first-close-notice="true"]')).toBeNull();
  });

  it("renders ActiveRunQuitDialog strictly while runs are active or unknown, never for 0", () => {
    const onKeepBackground = vi.fn();
    const onConfirmQuit = vi.fn();
    const onCancel = vi.fn();
    const { container, rerender } = mount(
      <ActiveRunQuitDialog
        open={true}
        activeRunCount={0}
        onKeepBackground={onKeepBackground}
        onConfirmQuit={onConfirmQuit}
        onCancel={onCancel}
      />,
    );

    expect(container.querySelector('[data-residency-quit-dialog="true"]')).toBeNull();

    rerender(
      <ActiveRunQuitDialog
        open={true}
        activeRunCount={1}
        onKeepBackground={onKeepBackground}
        onConfirmQuit={onConfirmQuit}
        onCancel={onCancel}
      />,
    );
    expect(container.textContent).toContain("1 run will stop");
    expect(container.textContent).toContain("Keep running in background");
    expect(container.textContent).toContain("Quit");

    rerender(
      <ActiveRunQuitDialog
        open={true}
        activeRunCount={3}
        onKeepBackground={onKeepBackground}
        onConfirmQuit={onConfirmQuit}
        onCancel={onCancel}
      />,
    );
    expect(container.textContent).toContain("3 runs will stop");

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-residency-action="keep-background"]',
      ).click();
      requireEl<HTMLButtonElement>(
        container,
        'button[data-residency-action="confirm-quit"]',
      ).click();
    });
    expect(onKeepBackground).toHaveBeenCalledTimes(1);
    expect(onConfirmQuit).toHaveBeenCalledTimes(1);

    // Escape key dismisses cleanly
    const backdrop = requireEl<HTMLElement>(
      container,
      '[data-residency-quit-backdrop="true"]',
    );
    act(() => {
      backdrop.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });
    expect(onCancel).toHaveBeenCalledTimes(1);

    // Unknown count fails safe
    rerender(
      <ActiveRunQuitDialog
        open={true}
        activeRunCount={null}
        onKeepBackground={onKeepBackground}
        onConfirmQuit={onConfirmQuit}
      />,
    );
    expect(container.textContent).toContain("Active runs may stop");
  });
});

describe("OnboardingFlow J1 -> J2 -> J3 orchestrator", () => {
  it("navigates forward and back across J1, J2, and J3 with step indicators", () => {
    const peers: ReadonlyArray<DiscoveredPeer> = [
      { id: "home-1", name: "studio-a", source: "lan", online: true, platform: "macOS" },
    ];
    const onConnectPeer = vi.fn();
    const onConfirmSas = vi.fn();
    const onMismatchSas = vi.fn();

    const { container } = mount(
      <OnboardingFlow
        peers={peers}
        sasChallenge={{ peerName: "studio-a", sasCode: "551290" }}
        onChooseHome={() => {}}
        onConnectPeer={onConnectPeer}
        onConfirmSas={onConfirmSas}
        onMismatchSas={onMismatchSas}
      />,
    );

    expect(container.querySelector('[data-onboarding-step="j1"]')).not.toBeNull();
    expect(container.textContent).toContain("Step 1 of 3");

    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-onboarding-action="choose-join"]',
      ).click();
    });
    expect(container.querySelector('[data-onboarding-step="j2"]')).not.toBeNull();
    expect(container.textContent).toContain("Step 2 of 3");

    act(() => {
      requireEl<HTMLButtonElement>(container, 'button[data-peer-connect="home-1"]').click();
    });
    expect(onConnectPeer).toHaveBeenCalledWith(peers[0]);
    expect(container.querySelector('[data-onboarding-step="j3"]')).not.toBeNull();
    expect(container.textContent).toContain("Step 3 of 3");
    expect(
      requireEl<HTMLElement>(container, '[data-onboarding-sas-code="true"]').textContent,
    ).toBe("551 290");

    // Mismatch returns to J2
    act(() => {
      requireEl<HTMLButtonElement>(
        container,
        'button[data-onboarding-action="sas-mismatch"]',
      ).click();
    });
    expect(onMismatchSas).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-onboarding-step="j2"]')).not.toBeNull();

    // Back from J2 returns to J1
    act(() => {
      requireEl<HTMLButtonElement>(container, 'button[data-onboarding-action="back"]').click();
    });
    expect(container.querySelector('[data-onboarding-step="j1"]')).not.toBeNull();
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

describe("quit dialog and IME composition (issue 5566)", () => {
  it("an IME composition's Escape leaves the quit dialog open; a plain Escape cancels it", () => {
    const onCancel = vi.fn();
    const onKeepBackground = vi.fn();
    const { container } = mount(
      <ActiveRunQuitDialog open={true} activeRunCount={2} onKeepBackground={onKeepBackground} onConfirmQuit={vi.fn()} onCancel={onCancel} />,
    );
    const backdrop = requireEl<HTMLElement>(container, '[data-residency-quit-backdrop="true"]');
    for (const shape of IME_ESCAPE_SHAPES) act(() => backdrop.dispatchEvent(imeEscape(shape)));
    expect(onCancel).not.toHaveBeenCalled();
    expect(onKeepBackground).not.toHaveBeenCalled();
    act(() => backdrop.dispatchEvent(plainEscape()));
    expect(onCancel).toHaveBeenCalledOnce();
  });
});
