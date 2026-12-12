// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AccountSignInSheet, type AccountSignInSheetProps } from "./AccountSignInSheet.tsx";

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

function mountSheet(props: AccountSignInSheetProps): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: AccountSignInSheetProps) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<AccountSignInSheet {...props} />);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(<AccountSignInSheet {...next} />);
      });
    },
  };
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("AccountSignInSheet", () => {
  it("renders device-code verification, copies code with fallback error alert, opens safe URL, and cancels", async () => {
    const onCancel = vi.fn();
    const onOpenExternalUrl = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    const { container, rerender } = mountSheet({
      flow: {
        mode: "device_code",
        userCode: "GOAT-7742",
        verificationUrl: "https://auth.example.com/device",
        expiresAt: "in 10 minutes",
      },
      onCancel,
      onOpenExternalUrl,
    });

    expect(container.querySelector("[data-account-sign-in-sheet]")).not.toBeNull();
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("GOAT-7742");
    expect(container.textContent).toContain("Verification code");
    expect(container.textContent).toContain("Expires in 10 minutes");

    const copyBtn = container.querySelector<HTMLButtonElement>("[data-account-copy-code]");
    expect(copyBtn).not.toBeNull();
    act(() => {
      copyBtn?.click();
    });
    await flush();
    expect(writeText).toHaveBeenCalledWith("GOAT-7742");
    expect(copyBtn?.textContent).toContain("Copied");

    // Clipboard failure shows inline alert.
    writeText.mockRejectedValueOnce(new Error("blocked"));
    act(() => {
      copyBtn?.click();
    });
    await flush();
    expect(container.querySelector("[data-account-copy-error]")?.textContent).toContain("Could not copy");

    // Safe external URL opens via callback.
    const openBtn = container.querySelector<HTMLButtonElement>("[data-account-open-browser]");
    expect(openBtn).not.toBeNull();
    act(() => {
      openBtn?.click();
    });
    expect(onOpenExternalUrl).toHaveBeenCalledWith("https://auth.example.com/device");

    // Cancel invokes callback.
    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-account-cancel-sign-in]");
    expect(cancelBtn).not.toBeNull();
    act(() => {
      cancelBtn?.click();
    });
    expect(onCancel).toHaveBeenCalledTimes(1);

    // Changing flow clears stale copy error and supports browser-only mode with error alert.
    rerender({
      flow: {
        mode: "browser",
        verificationUrl: "javascript:alert(1)",
        expiresAt: "in 5 minutes",
      },
      busy: true,
      error: "Browser handoff timed out",
      onCancel,
      onOpenExternalUrl,
    });
    expect(container.querySelector("[data-account-copy-error]")).toBeNull();
    expect(container.querySelector("[data-account-open-browser]")).toBeNull();
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe("Browser handoff timed out");
    expect(container.querySelector<HTMLButtonElement>("[data-account-cancel-sign-in]")?.disabled).toBe(true);
  });

  it("localizes cleanly in Korean", () => {
    setWebLocaleForTest("ko");
    const { container } = mountSheet({
      flow: {
        mode: "device_code",
        userCode: "GOAT-1234",
        verificationUrl: "https://auth.example.com/device",
      },
      onCancel: vi.fn(),
    });

    expect(container.textContent).toContain("인증 코드");
    expect(container.textContent).toContain("코드 복사");
    expect(container.textContent).toContain("로그인 페이지 열기");
    expect(container.textContent).toContain("로그인 취소");
  });
});

describe("AccountSignInSheet after the code expired (#5612)", () => {
  it("stops offering the dead code, says it expired and offers a new code", () => {
    const onRestart = vi.fn();
    const onCancel = vi.fn();
    const onOpenExternalUrl = vi.fn();
    const { container } = mountSheet({
      flow: {
        mode: "device_code",
        userCode: "GOAT-7742",
        verificationUrl: "https://auth.example.com/device",
        expiresAt: "2026-12-12T09:15:00.000Z",
        expired: true,
      },
      onCancel,
      onOpenExternalUrl,
      onRestart,
    });
    expect(container.querySelector("[data-account-code-expired]")?.textContent).toBe("Code expired");
    expect(container.textContent).toContain("This verification code expired before browser sign-in finished.");
    expect(container.querySelector("[data-account-device-code]")).toBeNull();
    expect(container.querySelector("[data-account-copy-code]")).toBeNull();
    expect(container.querySelector("[data-account-open-browser]")).toBeNull();
    expect(container.textContent).not.toContain("Expires");

    const restart = container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]");
    expect(restart?.textContent).toBe("Generate new code");
    act(() => restart?.click());
    expect(onRestart).toHaveBeenCalledTimes(1);
    act(() => container.querySelector<HTMLButtonElement>("[data-account-cancel-sign-in]")?.click());
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(onOpenExternalUrl).not.toHaveBeenCalled();
  });

  it("keeps the restart from running twice while a new sign-in starts", () => {
    const onRestart = vi.fn();
    const { container } = mountSheet({ flow: { mode: "device_code", userCode: "GOAT-7742", expired: true }, busy: true, onRestart });
    expect(container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")?.disabled).toBe(true);
  });
});
