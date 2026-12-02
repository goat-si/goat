// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ACCOUNT_LOCAL_ONLY_STORAGE_KEY } from "../settings/AccountSettingsPage.tsx";
import { AccountSignInStep, type AccountSignInStepProps } from "./AccountSignInStep.tsx";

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
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountStep(props: AccountSignInStepProps = {}): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: AccountSignInStepProps) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<AccountSignInStep {...props} />);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(<AccountSignInStep {...next} />);
      });
    },
  };
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("AccountSignInStep (J0 onboarding)", () => {
  it("renders choice cards for remote sign-in and local-only mode and triggers sign-in", async () => {
    const onStartSignIn = vi.fn();
    const { container } = mountStep({ onStartSignIn });

    expect(container.querySelector("[data-onboarding-account]")).not.toBeNull();
    expect(container.querySelector('[data-j0-choice="sign-in"]')?.textContent).toContain(
      "Sign in to sync & connect remotely",
    );
    expect(container.querySelector('[data-j0-choice="local"]')?.textContent).toContain(
      "Continue locally without an account",
    );

    const signInBtn = container.querySelector<HTMLButtonElement>("[data-j0-start-sign-in]");
    expect(signInBtn?.disabled).toBe(false);
    act(() => {
      signInBtn?.click();
    });
    await flush();
    expect(onStartSignIn).toHaveBeenCalledTimes(1);
  });

  it("handles device-code and browser handoff: copy code, copy error, safe URL open, blocks javascript:, and cancel", async () => {
    const onCancelSignIn = vi.fn();
    const onOpenExternalUrl = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    const { container, rerender } = mountStep({
      session: {
        status: "signing_in",
        flow: {
          mode: "device_code",
          userCode: "WXYZ-1234",
          verificationUrl: "https://example.com/activate",
          expiresAt: "in 5 minutes",
        },
      },
      onCancelSignIn,
      onOpenExternalUrl,
    });

    expect(container.querySelector("[data-j0-device-code]")?.textContent).toBe("WXYZ-1234");
    expect(container.textContent).toContain("Code expires in 5 minutes");

    // Copy code succeeds.
    const copyBtn = container.querySelector<HTMLButtonElement>("[data-j0-copy-code]");
    act(() => {
      copyBtn?.click();
    });
    await flush();
    expect(writeText).toHaveBeenCalledWith("WXYZ-1234");
    expect(copyBtn?.textContent).toContain("Copied");

    // Copy code error displays inline alert.
    writeText.mockRejectedValueOnce(new Error("blocked"));
    act(() => {
      copyBtn?.click();
    });
    await flush();
    expect(container.querySelector("[data-j0-copy-error]")?.textContent).toContain(
      "Could not copy code to clipboard",
    );

    // Open browser calls external URL handler.
    const openBtn = container.querySelector<HTMLButtonElement>("[data-j0-open-browser]");
    act(() => {
      openBtn?.click();
    });
    expect(onOpenExternalUrl).toHaveBeenCalledWith("https://example.com/activate");

    // Cancel invokes onCancelSignIn, returns cleanly to choice screen, and stays cancelled across cloned flow objects.
    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-j0-cancel]");
    act(() => {
      cancelBtn?.click();
    });
    await flush();
    expect(onCancelSignIn).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-j0-choice="sign-in"]')).not.toBeNull();

    // Parent re-rendering with a fresh object for the same cancelled flow does not re-open the handoff.
    rerender({
      session: {
        status: "signing_in",
        flow: {
          mode: "device_code",
          userCode: "WXYZ-1234",
          verificationUrl: "https://example.com/activate",
          expiresAt: "in 5 minutes",
        },
      },
      onCancelSignIn,
      onOpenExternalUrl,
    });
    expect(container.querySelector('[data-j0-choice="sign-in"]')).not.toBeNull();

    // Browser mode handoff without code + unsafe URL blocked.
    rerender({
      session: {
        status: "signing_in",
        flow: {
          mode: "browser",
          verificationUrl: "http://example.com/insecure",
        },
      },
      onCancelSignIn,
      onOpenExternalUrl,
    });
    expect(container.textContent).toContain("Waiting for your browser sign-in");
    expect(container.querySelector("[data-j0-open-browser]")).toBeNull();
  });

  it("transitions signed-in users into Home or Join setup", () => {
    const onSetupHome = vi.fn();
    const onJoinHome = vi.fn();
    const { container } = mountStep({
      session: {
        status: "signed_in",
        profile: {
          accountId: "acct_1",
          displayName: "Ada Lovelace",
          email: "ada@example.com",
        },
      },
      onSetupHome,
      onJoinHome,
    });

    expect(container.textContent).toContain("Signed in as Ada Lovelace");
    expect(container.textContent).toContain("ada@example.com");

    const setupHomeBtn = container.querySelector<HTMLButtonElement>('[data-j0-action="setup-home"]');
    const joinHomeBtn = container.querySelector<HTMLButtonElement>('[data-j0-action="join-home"]');
    expect(setupHomeBtn).not.toBeNull();
    expect(joinHomeBtn).not.toBeNull();

    act(() => {
      setupHomeBtn?.click();
      joinHomeBtn?.click();
    });
    expect(onSetupHome).toHaveBeenCalledTimes(1);
    expect(onJoinHome).toHaveBeenCalledTimes(1);
  });

  it("persists local-only choice only after callback resolves, transitions to local-ready, continues setup, and supports Back", async () => {
    const onContinueLocalOnly = vi
      .fn()
      .mockRejectedValueOnce(new Error("Storage unavailable"))
      .mockResolvedValue(undefined);
    const onCompleteLocal = vi.fn();
    const { container } = mountStep({
      onContinueLocalOnly,
      onCompleteLocal,
    });

    const localBtn = container.querySelector<HTMLButtonElement>("[data-j0-choose-local]");
    act(() => {
      localBtn?.click();
    });
    await flush();
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Storage unavailable");

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-j0-action="fallback-local"]')?.click();
    });
    await flush();

    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBe("true");
    expect(onContinueLocalOnly).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Ready in local mode");

    const continueBtn = container.querySelector<HTMLButtonElement>('[data-j0-action="continue-setup"]');
    act(() => {
      continueBtn?.click();
    });
    expect(onCompleteLocal).toHaveBeenCalledTimes(1);

    const backBtn = container.querySelector<HTMLButtonElement>('[data-j0-action="back"]');
    act(() => {
      backBtn?.click();
    });
    expect(container.querySelector('[data-j0-choice="local"]')).not.toBeNull();
  });

  it("recovers from sign-in errors with Retry and Continue without an account", async () => {
    const onStartSignIn = vi
      .fn()
      .mockRejectedValueOnce(new Error("Auth endpoint unreachable"))
      .mockResolvedValueOnce(undefined);
    const onContinueLocalOnly = vi.fn();

    const { container } = mountStep({
      onStartSignIn,
      onContinueLocalOnly,
    });

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-j0-start-sign-in]")?.click();
    });
    await flush();

    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Auth endpoint unreachable");

    // Retry invokes onStartSignIn again and recovers to choice screen.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-j0-action="retry"]')?.click();
    });
    await flush();
    expect(onStartSignIn).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-j0-choice="sign-in"]')).not.toBeNull();

    // Session error also offers local-only recovery.
    const second = mountStep({
      session: { status: "signed_out", localOnly: false, error: "Session rejected" },
      onStartSignIn: vi.fn(),
      onContinueLocalOnly,
    });
    expect(second.container.querySelector('[role="alert"]')?.textContent).toContain("Session rejected");
    act(() => {
      second.container.querySelector<HTMLButtonElement>('[data-j0-action="fallback-local"]')?.click();
    });
    await flush();
    expect(second.container.textContent).toContain("Ready in local mode");
  });

  it("shows honest disconnected and unavailable notices while keeping local-only actionable", () => {
    const disconnected = mountStep({
      hostConnected: false,
      onStartSignIn: vi.fn(),
    });
    expect(disconnected.container.querySelector('[data-j0-notice="disconnected"]')?.textContent).toContain(
      "Host is currently disconnected",
    );
    expect(disconnected.container.querySelector<HTMLButtonElement>("[data-j0-start-sign-in]")?.disabled).toBe(
      true,
    );
    expect(disconnected.container.querySelector<HTMLButtonElement>("[data-j0-choose-local]")?.disabled).toBe(
      false,
    );

    const unavailable = mountStep({
      authAvailable: false,
      onStartSignIn: vi.fn(),
    });
    expect(unavailable.container.querySelector('[data-j0-notice="unavailable"]')?.textContent).toContain(
      "Account sign-in is not available on this host yet",
    );
    expect(unavailable.container.querySelector<HTMLButtonElement>("[data-j0-start-sign-in]")?.disabled).toBe(
      true,
    );
    expect(unavailable.container.querySelector<HTMLButtonElement>("[data-j0-choose-local]")?.disabled).toBe(
      false,
    );
  });

  it("renders Korean copy cleanly via setWebLocaleForTest and keeps buttons keyboard-accessible", () => {
    setWebLocaleForTest("ko");
    const { container } = mountStep({
      onStartSignIn: vi.fn(),
    });

    expect(container.textContent).toContain("1단계 · 계정");
    expect(container.querySelector("h1")?.textContent).toBe("GOAT 사용 방식을 선택해 주세요");
    expect(container.textContent).toContain("로그인하고 원격으로 연결");
    expect(container.textContent).toContain("계정 없이 로컬로 계속");

    const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>("button"));
    expect(buttons.length).toBe(2);
    for (const button of buttons) {
      expect(button.type).toBe("button");
      expect(button.tabIndex).toBeGreaterThanOrEqual(0);
    }
  });
});
