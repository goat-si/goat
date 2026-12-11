// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  ActivityIndicator: (props: {
    readonly accessibilityRole?: string;
    readonly accessibilityLabel?: string;
    readonly size?: string;
  }) => (
    <div
      data-testid="activity-indicator"
      role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
      data-size={props.size}
    />
  ),
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly disabled?: boolean;
    readonly onPress?: () => void;
    readonly accessibilityLabel?: string;
    readonly accessibilityRole?: string;
  }) => (
    <button
      type="button"
      disabled={props.disabled}
      aria-label={props.accessibilityLabel}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
  },
  useAnimatedStyle: () => ({}),
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

import {
  shouldResetScrollUpLoadEarlierDwell,
  shouldTriggerScrollUpLoadEarlier,
  ThreadFeedLoadEarlierControl,
} from "./ThreadFeedLoadEarlierControl";
import { ThreadFeedPlaceholder } from "./ThreadFeedPlaceholder";

async function renderIntoDom(element: ReactNode) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    [Symbol.asyncDispose]: async () => {
      await act(async () => {
        root.unmount();
      });
      container.remove();
      vi.unstubAllGlobals();
    },
  };
}

describe("ThreadFeedPlaceholder", () => {
  it("renders a visible progress indicator when loading is true", async () => {
    await using view = await renderIntoDom(
      <ThreadFeedPlaceholder
        loading
        title="Syncing conversation…"
        detail="Loading recent messages from the host."
        topInset={0}
        bottomInset={0}
        horizontalPadding={16}
      />,
    );

    const indicator = view.container.querySelector('[data-testid="activity-indicator"]');
    expect(indicator).not.toBeNull();
    expect(indicator?.getAttribute("role")).toBe("progressbar");
    expect(view.container.textContent).toContain("Syncing conversation…");
    expect(view.container.textContent).toContain("Loading recent messages from the host.");
  });

  it("renders an explicit Retry button and invokes onAction when tapped", async () => {
    const onRetry = vi.fn();
    await using view = await renderIntoDom(
      <ThreadFeedPlaceholder
        title="Could not load conversation"
        detail="Host timed out."
        actionLabel="Retry"
        onAction={onRetry}
        topInset={0}
        bottomInset={0}
        horizontalPadding={16}
      />,
    );

    const button = view.container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.textContent).toContain("Retry");
    await act(async () => {
      button?.click();
    });
    expect(onRetry).toHaveBeenCalledTimes(1);
  });
});

describe("ThreadFeedLoadEarlierControl", () => {
  // Scrolling up loads earlier history by itself, so the control is quiet chrome: a spinner while a page loads,
  // the error with one Retry after a failure, and Load earlier as the fallback for a list that cannot scroll and
  // for screen reader users.
  it("shows a spinner and no button while earlier history is in flight", async () => {
    const onLoadEarlier = vi.fn();
    await using view = await renderIntoDom(
      <ThreadFeedLoadEarlierControl
        hasMoreHistory
        loading
        error={null}
        onLoadEarlier={onLoadEarlier}
        onLoadThrough={async () => true}
      />,
    );

    expect(view.container.querySelector('[data-testid="activity-indicator"]')).not.toBeNull();
    expect(view.container.textContent).toContain("Loading earlier activity…");
    expect(view.container.querySelector("button")).toBeNull();
  });

  it("shows the error detail with one Retry that asks once", async () => {
    const onLoadEarlier = vi.fn();
    await using view = await renderIntoDom(
      <ThreadFeedLoadEarlierControl
        hasMoreHistory
        loading={false}
        error="Connection timed out"
        onLoadEarlier={onLoadEarlier}
        onLoadThrough={async () => false}
      />,
    );

    const buttons = view.container.querySelectorAll("button");
    expect(buttons).toHaveLength(1);
    expect(buttons[0]?.getAttribute("aria-label")).toBe("Retry loading earlier activity");
    expect(buttons[0]?.textContent).toContain("Retry");
    expect(view.container.textContent).toContain("Connection timed out");
    await act(async () => {
      buttons[0]?.click();
    });
    expect(onLoadEarlier).toHaveBeenCalledTimes(1);
  });

  it("offers Load earlier when idle", async () => {
    const onLoadEarlier = vi.fn();
    await using view = await renderIntoDom(
      <ThreadFeedLoadEarlierControl
        hasMoreHistory
        loading={false}
        error={null}
        onLoadEarlier={onLoadEarlier}
        onLoadThrough={async () => true}
      />,
    );

    const button = view.container.querySelector("button");
    expect(button?.getAttribute("aria-label")).toBe("Load earlier activity");
    await act(async () => {
      button?.click();
    });
    expect(onLoadEarlier).toHaveBeenCalledTimes(1);
  });
});

describe("shouldTriggerScrollUpLoadEarlier", () => {
  const base = {
    hasMoreHistory: true,
    loading: false,
    error: null as string | null,
    userScrolling: true,
    isAtEnd: false,
    contentOffsetY: 20,
    anchorTopInset: 40,
    contentHeight: 1200,
    viewportHeight: 600,
    alreadyTriggeredForDwell: false,
  };

  it("triggers on active upward scroll near the top of a scrollable feed", () => {
    expect(shouldTriggerScrollUpLoadEarlier(base)).toBe(true);
  });

  it("does not trigger on initial short non-scrollable feed", () => {
    expect(
      shouldTriggerScrollUpLoadEarlier({
        ...base,
        contentHeight: 620,
        viewportHeight: 600,
      }),
    ).toBe(false);
  });

  it("does not trigger while already loading, errored, not user-scrolling, or at end", () => {
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, loading: true })).toBe(false);
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, error: "Network error" })).toBe(false);
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, userScrolling: false })).toBe(false);
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, isAtEnd: true })).toBe(false);
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, hasMoreHistory: false })).toBe(false);
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, alreadyTriggeredForDwell: true })).toBe(
      false,
    );
  });

  it("does not trigger when scrolled below the top threshold and resets dwell past 160px", () => {
    expect(shouldTriggerScrollUpLoadEarlier({ ...base, contentOffsetY: 50 })).toBe(false);
    expect(shouldResetScrollUpLoadEarlierDwell({ contentOffsetY: 100, anchorTopInset: 40 })).toBe(
      false,
    );
    expect(shouldResetScrollUpLoadEarlierDwell({ contentOffsetY: 125, anchorTopInset: 40 })).toBe(
      true,
    );
  });
});
