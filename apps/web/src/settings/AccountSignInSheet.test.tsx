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
