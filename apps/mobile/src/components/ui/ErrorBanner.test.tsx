// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("@goat2/client", () => ({
  classifyOnboardingError: (message: string) =>
    message.includes("ECONNREFUSED") ? { code: "connection_refused" } : { code: "unknown" },
}));

vi.mock("./OnboardingDiagnosticsBanner", () => ({
  OnboardingDiagnosticsBanner: (props: { readonly error: string }) => (
    <div data-testid="onboarding-diagnostics">{props.error}</div>
  ),
}));

vi.mock("./Notice", () => ({
  Notice: (props: {
    readonly message: string;
    readonly actionLabel?: string;
    readonly onAction?: () => void;
    readonly children?: ReactNode;
  }) => (
    <div data-testid="notice">
      <span>{props.message}</span>
      {props.actionLabel && props.onAction ? (
        <button type="button" onClick={props.onAction}>
          {props.actionLabel}
        </button>
      ) : null}
    </div>
  ),
}));

import { ErrorBanner } from "./ErrorBanner";

describe("ErrorBanner", () => {
  it("preserves onRetry for unknown errors with a localized Try again action", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const onRetry = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => {
        root.render(<ErrorBanner message="Unexpected server response" onRetry={onRetry} />);
      });
      const retryButton = container.querySelector("button");
      expect(retryButton?.textContent).toBe("Try again");
      act(() => {
        retryButton?.click();
      });
      expect(onRetry).toHaveBeenCalledTimes(1);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("routes classified onboarding errors to OnboardingDiagnosticsBanner", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => {
        root.render(<ErrorBanner message="ECONNREFUSED 127.0.0.1" />);
      });
      expect(container.querySelector('[data-testid="onboarding-diagnostics"]')?.textContent).toBe(
        "ECONNREFUSED 127.0.0.1",
      );
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
