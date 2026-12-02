// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  PasskeyRuntimeDockCard,
  PasskeysStatusRow,
  type DesktopPasskeyStateSnapshot,
  type DesktopPasskeysBridge,
  type PasskeyBackendStatus,
  type PasskeyRuntimePromptState,
} from "./PasskeysStatusRow.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

async function render(node: ReactNode): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(node);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
}

function makePrompt(
  overrides: Partial<PasskeyRuntimePromptState> = {},
): PasskeyRuntimePromptState {
  return {
    requestId: "req-passkey-1",
    operation: "assert",
    rpId: "example.com",
    origin: "https://app.example.com",
    phase: "pending_presence",
    requiresUserPresence: true,
    startedAt: "2026-12-02T00:00:00.000Z",
    settledAt: null,
    detail: null,
    ...overrides,
  };
}

describe("PasskeysStatusRow", () => {
  it("renders macOS ready status strictly read-only in EN and KO locales", async () => {
    const readyStatus: PasskeyBackendStatus = {
      available: true,
      platform: "mac_os",
      supportsAssertion: true,
      supportsRegistration: true,
      requiresUserPresence: true,
      unavailableReason: null,
    };

    const container = await render(<PasskeysStatusRow status={readyStatus} />);

    expect(container.querySelector("[data-passkeys-status-row]")).not.toBeNull();
    expect(container.textContent).toContain("OS Passkeys");
    expect(container.textContent).toContain("macOS");
    expect(container.textContent).toContain("Ready");
    expect(container.textContent).toContain("Touch ID / user presence required");
    expect(container.textContent).toContain("Assertion: Supported");
    expect(container.textContent).toContain("Registration: Supported");
    expect(container.querySelector("[data-passkeys-unavailable-reason]")).toBeNull();

    // Strictly read-only: zero inputs or buttons.
    expect(container.querySelectorAll("input, textarea, select, button")).toHaveLength(0);

    await act(async () => {
      setWebLocaleForTest("ko");
    });

    expect(container.textContent).toContain("OS 패스키");
    expect(container.textContent).toContain("사용 가능");
    expect(container.textContent).toContain("Touch ID / 사용자 확인 필요");
    expect(container.textContent).toContain("인증(로그인): 지원됨");
    expect(container.textContent).toContain("등록: 지원됨");
  });

  it("renders unavailable macOS, Linux, and Windows variants with honest muted reasons", async () => {
    const macUnavailable = await render(
      <PasskeysStatusRow
        status={{
          available: false,
          platform: "mac_os",
          supportsAssertion: false,
          supportsRegistration: false,
          requiresUserPresence: true,
          unavailableReason: "macOS AuthenticationServices helper is not installed in this build",
        }}
      />,
    );
    expect(macUnavailable.textContent).toContain("Unavailable");
    expect(macUnavailable.textContent).toContain("macOS");
    expect(macUnavailable.textContent).toContain(
      "macOS AuthenticationServices passkey helper is not installed in this build.",
    );

    const linuxUnavailable = await render(
      <PasskeysStatusRow
        status={{
          available: false,
          platform: "linux",
          supportsAssertion: false,
          supportsRegistration: false,
          requiresUserPresence: true,
          unavailableReason: "Native OS passkey backend is not supported on Linux",
        }}
      />,
    );
    expect(linuxUnavailable.textContent).toContain("Linux");
    expect(linuxUnavailable.textContent).toContain(
      "Native OS passkey backend is not available on Linux.",
    );

    const winUnavailable = await render(
      <PasskeysStatusRow
        status={{
          available: false,
          platform: "windows",
          supportsAssertion: false,
          supportsRegistration: false,
          requiresUserPresence: true,
          unavailableReason: "Native OS passkey backend is not supported on Windows",
        }}
      />,
    );
    expect(winUnavailable.textContent).toContain("Windows");
    expect(winUnavailable.textContent).toContain(
      "Native OS passkey backend is not supported on Windows yet.",
    );

    const rawEnglishUnknown = await render(
      <PasskeysStatusRow
        status={{
          available: false,
          platform: "mac_os",
          supportsAssertion: false,
          supportsRegistration: false,
          requiresUserPresence: true,
          unavailableReason: "Unexpected native daemon failure xyz",
        }}
      />,
    );
    expect(rawEnglishUnknown.textContent).toContain("Unexpected native daemon failure xyz");

    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(macUnavailable.textContent).toContain(
      "이 빌드에는 macOS AuthenticationServices 패스키 도우미가 설치되어 있지 않아요.",
    );
    expect(macUnavailable.textContent).not.toContain("not installed in this build");
    expect(linuxUnavailable.textContent).toContain(
      "Linux에서는 네이티브 OS 패스키 백엔드를 사용할 수 없어요.",
    );
    expect(linuxUnavailable.textContent).not.toContain("not supported on Linux");
    expect(winUnavailable.textContent).toContain(
      "Windows에서는 아직 네이티브 OS 패스키 백엔드를 지원하지 않아요.",
    );
    expect(winUnavailable.textContent).not.toContain("not supported on Windows");
    // Unrecognized raw English reason falls back to localized Korean copy without leaking English.
    expect(rawEnglishUnknown.textContent).toContain(
      "이 호스트에 macOS AuthenticationServices 패스키 브리지가 연결되지 않았어요.",
    );
    expect(rawEnglishUnknown.textContent).not.toContain("Unexpected native daemon failure xyz");
  });

  it("loads live status from the desktop preload bridge and reacts to state updates", async () => {
    let listener: ((state: DesktopPasskeyStateSnapshot) => void) | null = null;
    const unsubscribe = vi.fn();
    const initialSnapshot: DesktopPasskeyStateSnapshot = {
      status: {
        available: false,
        platform: "mac_os",
        supportsAssertion: false,
        supportsRegistration: false,
        requiresUserPresence: true,
        unavailableReason: "Waiting for macOS passkey bridge socket",
      },
      activePrompt: null,
    };
    const bridge: DesktopPasskeysBridge = {
      getStatus: vi.fn(async () => initialSnapshot),
      cancel: vi.fn(async () => ({ cancelled: false })),
      onState: vi.fn((cb) => {
        listener = cb;
        return unsubscribe;
      }),
    };

    const container = await render(<PasskeysStatusRow bridge={bridge} />);
    await flush();

    expect(container.textContent).toContain("macOS passkey bridge socket is not running.");

    await act(async () => {
      listener?.({
        status: {
          available: true,
          platform: "mac_os",
          supportsAssertion: true,
          supportsRegistration: true,
          requiresUserPresence: true,
          unavailableReason: null,
        },
        activePrompt: null,
      });
    });

    expect(container.textContent).toContain("Ready");
    expect(container.querySelector("[data-passkeys-unavailable-reason]")).toBeNull();

    // Unmount cleans up subscription
    const unmount = cleanups.pop();
    unmount?.();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
  });
});

describe("PasskeyRuntimeDockCard", () => {
  it("renders active pending_presence prompt with rpId, origin, cancel action, and zero secret material", async () => {
    const onCancel = vi.fn();
    const secretChallengeCanary = "CANARY_CHALLENGE_NEVER_RENDER_12345";
    const secretSignatureCanary = "CANARY_SIGNATURE_NEVER_RENDER_67890";
    const promptWithExtraFields = {
      ...makePrompt({
        requestId: "req-live-1",
        operation: "assert",
        rpId: "example.com",
        origin: "https://app.example.com",
        phase: "pending_presence",
      }),
      challengeB64url: secretChallengeCanary,
      signatureB64url: secretSignatureCanary,
    } as PasskeyRuntimePromptState;

    const container = await render(
      <PasskeyRuntimeDockCard prompt={promptWithExtraFields} onCancel={onCancel} />,
    );

    expect(container.querySelector('[data-passkey-phase="pending_presence"]')).not.toBeNull();
    expect(container.textContent).toContain("Passkey sign-in");
    expect(container.textContent).toContain("Waiting for Touch ID");
    expect(container.textContent).toContain("example.com");
    expect(container.textContent).toContain("https://app.example.com");
    expect(container.textContent).toContain("Touch ID / user presence required");
    expect(container.innerHTML).not.toContain(secretChallengeCanary);
    expect(container.innerHTML).not.toContain(secretSignatureCanary);

    const cancelBtn = container.querySelector<HTMLButtonElement>("button");
    expect(cancelBtn?.textContent?.trim()).toBe("Cancel");
    await act(async () => {
      cancelBtn?.click();
    });
    expect(onCancel).toHaveBeenCalledWith("req-live-1");
  });

  it("renders all settled and handoff dock phases cleanly in EN and KO", async () => {
    const blocked = await render(
      <PasskeyRuntimeDockCard
        prompt={makePrompt({
          operation: "register",
          rpId: "accounts.google.com",
          origin: "https://accounts.google.com",
          phase: "blocked_origin",
          settledAt: "2026-12-02T00:00:05.000Z",
        })}
      />,
    );
    expect(blocked.querySelector('[role="alert"]')).not.toBeNull();
    expect(blocked.textContent).toContain("Passkey registration");
    expect(blocked.textContent).toContain("Blocked origin");
    expect(blocked.textContent).toContain("Complete sign-in directly in your browser");
    expect(blocked.querySelector("button")).toBeNull();

    const cancelled = await render(
      <PasskeyRuntimeDockCard
        prompt={makePrompt({
          phase: "cancelled",
          settledAt: "2026-12-02T00:00:05.000Z",
        })}
      />,
    );
    expect(cancelled.textContent).toContain("Cancelled");
    expect(cancelled.textContent).toContain("You cancelled the passkey prompt");

    const timedOut = await render(
      <PasskeyRuntimeDockCard
        prompt={makePrompt({
          phase: "timed_out",
          settledAt: "2026-12-02T00:00:30.000Z",
        })}
      />,
    );
    expect(timedOut.textContent).toContain("Timed out");
    expect(timedOut.textContent).toContain("confirmation window expired");

    const unavailable = await render(
      <PasskeyRuntimeDockCard
        prompt={makePrompt({
          phase: "unavailable",
          settledAt: "2026-12-02T00:00:02.000Z",
          detail: "macOS helper not installed",
        })}
      />,
    );
    expect(unavailable.textContent).toContain("Bridge unavailable");
    expect(unavailable.textContent).toContain(
      "macOS AuthenticationServices passkey helper is not installed in this build.",
    );

    const unrecognizedDetail = await render(
      <PasskeyRuntimeDockCard
        prompt={makePrompt({
          phase: "unavailable",
          settledAt: "2026-12-02T00:00:02.000Z",
          detail: "Raw internal English bridge error 500",
        })}
      />,
    );
    expect(unrecognizedDetail.textContent).toContain("Raw internal English bridge error 500");

    const completed = await render(
      <PasskeyRuntimeDockCard
        prompt={makePrompt({
          phase: "completed",
          settledAt: "2026-12-02T00:00:03.000Z",
        })}
      />,
    );
    expect(completed.textContent).toContain("Completed");
    expect(completed.textContent).toContain("Passkey verification completed");

    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(blocked.textContent).toContain("패스키 등록");
    expect(blocked.textContent).toContain("차단된 출처");
    expect(completed.textContent).toContain("완료됨");
    expect(unavailable.textContent).toContain(
      "이 빌드에는 macOS AuthenticationServices 패스키 도우미가 설치되어 있지 않아요.",
    );
    expect(unavailable.textContent).not.toContain("macOS helper not installed");
    expect(unrecognizedDetail.textContent).toContain(
      "네이티브 패스키 브리지가 요청을 완료하지 못했어요.",
    );
    expect(unrecognizedDetail.textContent).not.toContain("Raw internal English bridge error 500");
  });
});
