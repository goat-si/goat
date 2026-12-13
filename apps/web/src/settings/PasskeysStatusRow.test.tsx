// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  PasskeysStatusRow,
  type DesktopPasskeyStateSnapshot,
  type DesktopPasskeysBridge,
  type PasskeyBackendStatus,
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

  it("omits the leading middle-dot separator when requiresUserPresence is false", async () => {
    const container = await render(
      <PasskeysStatusRow
        status={{
          available: true,
          platform: "mac_os",
          supportsAssertion: true,
          supportsRegistration: true,
          requiresUserPresence: false,
          unavailableReason: null,
        }}
      />,
    );

    const rowText = container.textContent ?? "";
    expect(rowText).toContain("Assertion: Supported");
    expect(rowText).not.toMatch(/macOS\s*·\s*Assertion:/);
    const capabilitySpan = Array.from(container.querySelectorAll("span")).find((el) =>
      el.textContent?.includes("Assertion: Supported") && el.textContent?.includes("Registration: Supported"),
    );
    expect(capabilitySpan?.textContent?.trim().startsWith("·")).toBe(false);
  });
});
