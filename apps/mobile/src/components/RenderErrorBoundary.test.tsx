// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  ScrollView: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));

vi.mock("./ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));

vi.mock("./ui/Button", () => ({
  Button: (props: { readonly label: string; readonly onPress: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

vi.mock("../lib/copyTextWithHaptic", () => ({
  copyTextWithHaptic: vi.fn(),
}));

import { RenderFailureView } from "./RenderErrorBoundary";

describe("RenderFailureView", () => {
  it("renders localized copy and hides raw technical details behind progressive disclosure", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const retry = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => {
        root.render(
          <RenderFailureView
            details={"TypeError: undefined is not a function\n    at brokenScreen.tsx:42"}
            retry={retry}
          />,
        );
      });

      expect(container.textContent).toContain("This screen couldn't be displayed");
      expect(container.textContent).not.toContain("TypeError: undefined is not a function");

      const buttons = Array.from(container.querySelectorAll("button"));
      const detailsButton = buttons.find((b) => b.textContent === "Technical details");
      expect(detailsButton).toBeTruthy();

      act(() => {
        detailsButton?.click();
      });

      expect(container.textContent).toContain("TypeError: undefined is not a function");
      expect(container.textContent).toContain("Hide technical details");

      const retryButton = buttons.find((b) => b.textContent === "Try again");
      act(() => {
        retryButton?.click();
      });
      expect(retry).toHaveBeenCalledTimes(1);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
