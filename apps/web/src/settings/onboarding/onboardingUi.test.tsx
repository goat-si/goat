// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { serializeOnboardingCheckpoint } from "@goat2/client";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { OnboardingDiagnosticsBanner } from "./OnboardingDiagnosticsBanner.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../../test/imeKeyEvents.ts";
import {
  SetupChecklistSection,
  computerUseSetupComplete,
  notificationSetupComplete,
} from "./SetupChecklistSection.tsx";
import {
  clearWebOnboardingCheckpoint,
  setOnboardingChecklistDismissed,
} from "./onboardingPersistence.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../../surfaces.settings.ts", () => ({
  V1SettingsSection: ({ id, title, children }: { id: string; title: string; children: React.ReactNode }) => (
    <section id={id} aria-label={title}>
      <h2>{title}</h2>
      {children}
    </section>
  ),
  V1SettingsRow: ({
    id,
    title,
    description,
    status,
    control,
  }: {
    id: string;
    title: React.ReactNode;
    description?: string;
    status?: string;
    control?: React.ReactNode;
  }) => (
    <div data-settings-row={id}>
      <div>{title}</div>
      {description ? <p>{description}</p> : null}
      {status ? <span data-row-status={id}>{status}</span> : null}
      {control}
    </div>
  ),
  V1SettingsButton: ({
    children,
    onClick,
  }: {
    children: React.ReactNode;
    onClick?: () => void;
  }) => (
    <button type="button" onClick={onClick}>
      {children}
    </button>
  ),
}));

vi.mock("../../auth/cloudAccountClient.ts", () => ({
  useCloudAccountStore: () => ({
    phase: "ready",
    data: { authenticated: false },
    skippedLocal: true,
    pendingLogin: null,
    busyAction: null,
    error: null,
  }),
}));

vi.mock("../../host/HostProvider.tsx", () => ({
  useOptionalHostClient: () => null,
}));

vi.mock("../../host/hostCapabilityHook.ts", () => ({
  useHostCapability: () => true,
}));

vi.mock("../../identity/machineIdentity.ts", () => ({
  useMachineIdentity: () => ({ state: { status: "unsupported" }, refresh: vi.fn(), save: vi.fn() }),
}));

vi.mock("../../providers/context.tsx", () => ({
  useProviderEntries: () => [],
  useProviderFeed: () => null,
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.localStorage.clear();
  setOnboardingChecklistDismissed(false);
  clearWebOnboardingCheckpoint();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("OnboardingDiagnosticsBanner", () => {
  it("renders humanized guidance, toggles collapsible redacted technical details with Esc support, and copies redacted diagnostics", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    act(() => {
      root.render(
        <OnboardingDiagnosticsBanner
          error="UNABLE_TO_VERIFY_LEAF_SIGNATURE https://bob:supersecret@proxy.corp?token=tok12345"
          stage="auth"
          onRetry={vi.fn()}
        />,
      );
    });

    const banner = container.querySelector<HTMLElement>('[data-onboarding-diagnostics-banner="tls_proxy"]');
    expect(banner).not.toBeNull();
    expect(banner?.querySelector('[role="alert"]')?.textContent).toContain(
      "Secure connection blocked by proxy or certificate",
    );

    // Technical details start collapsed.
    const toggle = container.querySelector<HTMLButtonElement>("[data-onboarding-diag-toggle]");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-onboarding-diag-details]")).toBeNull();

    act(() => toggle?.click());
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    const details = container.querySelector("[data-onboarding-diag-details]");
    expect(details?.textContent).not.toContain("supersecret");
    expect(details?.textContent).not.toContain("tok12345");
    expect(details?.textContent).toContain("[REDACTED]");

    // Pressing Escape collapses technical details.
    act(() => {
      banner?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");

    // 1-tap Copy diagnostics writes redacted report and announces status.
    const copyBtn = container.querySelector<HTMLButtonElement>("[data-onboarding-diag-copy]");
    await act(async () => {
      copyBtn?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledTimes(1);
    const copied = writeText.mock.calls[0]?.[0] ?? "";
    expect(copied).toContain("Category: tls_proxy");
    expect(copied).not.toContain("supersecret");
    expect(copied).not.toContain("tok12345");
    expect(container.querySelector('[data-onboarding-diag-copy-status="copied"]')).not.toBeNull();

    // Expanding details marks the banner as an active Escape owner for SettingsNav's capture listener.
    expect(banner?.getAttribute("data-settings-escape-owner")).toBeNull();
    act(() => toggle?.click());
    expect(banner?.getAttribute("data-settings-escape-owner")).toBe("true");

    // Changing the error prop resets copyStatus automatically without a useEffect.
    act(() => {
      root.render(
        <OnboardingDiagnosticsBanner
          error="ECONNREFUSED 127.0.0.1:4444"
          stage="auth"
          onRetry={vi.fn()}
        />,
      );
    });
    expect(container.querySelector('[data-onboarding-diag-copy-status="copied"]')).toBeNull();
  });
});

describe("SetupChecklistSection", () => {
  it("does not count default notification delivery as setup before an explicit usable choice", () => {
    const fresh = { mode: "notification", modeIsExplicit: false } as const;
    expect(notificationSetupComplete(fresh, "default", true)).toBe(false);
    expect(notificationSetupComplete(fresh, "granted", false)).toBe(false);
    expect(notificationSetupComplete(fresh, "granted", true)).toBe(true);
    expect(notificationSetupComplete({ ...fresh, modeIsExplicit: true }, null, false)).toBe(true);
    expect(notificationSetupComplete({ mode: "sound", modeIsExplicit: false }, null, false)).toBe(true);
    expect(notificationSetupComplete({ mode: "off", modeIsExplicit: true }, "granted", true)).toBe(false);
  });

  it("requires Computer Use permission readiness, not only the enabled setting", () => {
    const panes = {
      accessibility: { url: "x-apple.systempreferences:a", name: "Accessibility" },
      screenRecording: { url: "x-apple.systempreferences:s", name: "Screen Recording" },
    };
    const missing: ComputerUsePermissions = {
      platform: "macos",
      state: "permission_missing",
      accessibility: "missing",
      screenRecording: "missing",
      nextStep: "Grant both permissions.",
      panes,
      checkedAt: 1,
    };
    const ready: ComputerUsePermissions = {
      ...missing,
      state: "ready",
      accessibility: "granted",
      screenRecording: "granted",
      nextStep: null,
    };
    const linuxReady: ComputerUsePermissions = {
      ...ready,
      platform: "linux",
    };

    expect(computerUseSetupComplete(true, null)).toBe(false);
    expect(computerUseSetupComplete(true, missing)).toBe(false);
    expect(computerUseSetupComplete(false, ready)).toBe(false);
    expect(computerUseSetupComplete(true, ready)).toBe(true);
    expect(computerUseSetupComplete(true, linuxReady)).toBe(true);
  });

  it("shows live skipped/pending steps, navigates on click, hides and re-opens cleanly, and resets interrupted checkpoints", () => {
    const fixedNow = 1_765_320_000_000;
    vi.spyOn(Date, "now").mockReturnValue(fixedNow);
    window.localStorage.setItem(
      "goat2.onboarding.checkpoint.v1",
      serializeOnboardingCheckpoint({
        version: 1,
        surface: "web",
        stage: "providers",
        updatedAtMs: fixedNow - 1_000,
        restoreAttempts: 1,
        lastSessionId: "prev",
        draft: { skippedSteps: ["account"] },
      }),
    );

    const onOpenSettings = vi.fn();
    act(() => {
      root.render(<SetupChecklistSection onOpenSettings={onOpenSettings} />);
    });

    expect(container.querySelector("[data-setup-checklist-rows]")).not.toBeNull();
    expect(container.querySelector('[data-row-status="setup-checklist-account"]')?.textContent).toBe("Skipped");
    expect(container.querySelector('[data-row-status="setup-checklist-notifications"]')?.textContent).toBe("Not set up");
    expect(container.querySelector('[data-setup-checklist-recovery="resume"]')).not.toBeNull();

    // Clicking Open Providers jumps to /settings/providers.
    const providerBtn = container.querySelector<HTMLButtonElement>('[data-settings-row="setup-checklist-providers"] button');
    act(() => providerBtn?.click());
    expect(onOpenSettings).toHaveBeenCalledWith("/settings/providers", undefined);

    // Hide checklist collapses rows, Show checklist re-opens (zero one-way door).
    const toggle = container.querySelector<HTMLButtonElement>("[data-setup-checklist-toggle]");
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    act(() => toggle?.click());
    expect(container.querySelector("[data-setup-checklist-rows]")).toBeNull();
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");

    act(() => toggle?.click());
    expect(container.querySelector("[data-setup-checklist-rows]")).not.toBeNull();
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
  });
});

describe("OnboardingDiagnosticsBanner and IME composition (issue 5566)", () => {
  it("keeps technical details open for an IME composition's Escape and collapses them on a plain one", () => {
    act(() => {
      root.render(<OnboardingDiagnosticsBanner error="UNABLE_TO_VERIFY_LEAF_SIGNATURE" stage="auth" onRetry={vi.fn()} />);
    });
    const banner = container.querySelector<HTMLElement>("[data-onboarding-diagnostics-banner]")!;
    const toggle = container.querySelector<HTMLButtonElement>("[data-onboarding-diag-toggle]")!;
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    for (const shape of IME_ESCAPE_SHAPES) act(() => banner.dispatchEvent(imeEscape(shape)));
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    act(() => banner.dispatchEvent(plainEscape()));
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  });
});
