// @vitest-environment jsdom
import { act, createElement } from "react";
import { createTestDom, installMatchMediaMock } from "../test/virtualListLayout.ts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetThemeStoreForTests, setTheme } from "../hooks/useTheme.ts";

const capturedResolvedThemes: Array<"light" | "dark" | undefined> = [];

vi.mock("../components/chat/MessagesTimeline.tsx", () => ({
  MessagesTimeline: (props: { readonly resolvedTheme?: "light" | "dark" }) => {
    capturedResolvedThemes.push(props.resolvedTheme);
    return createElement("div", {
      "data-testid": "mock-timeline",
      "data-resolved-theme": props.resolvedTheme,
    });
  },
}));

import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const { cleanup, render } = createTestDom();

beforeEach(() => {
  capturedResolvedThemes.length = 0;
  localStorage.clear();
  __resetThemeStoreForTests();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  document.body.innerHTML = "";
});

describe("V1ThreadTimeline live resolvedTheme", () => {
  it("passes live resolvedTheme from useRenderedAppearance to MessagesTimeline", () => {
    const media = installMatchMediaMock(false);
    const container = render(createElement(V1ThreadTimeline, {
      threadId: "t-resolved-theme",
      lines: [],
      streaming: {},
      running: false as unknown as NonNullable<import("react").ComponentProps<typeof V1ThreadTimeline>["running"]>,
      onOpenThread: () => {},
    }));

    const el = () => container.querySelector<HTMLElement>('[data-testid="mock-timeline"]');
    expect(el()?.dataset.resolvedTheme).toBe("light");

    act(() => {
      setTheme("dark");
    });
    expect(el()?.dataset.resolvedTheme).toBe("dark");

    act(() => {
      setTheme("light");
    });
    expect(el()?.dataset.resolvedTheme).toBe("light");

    act(() => {
      setTheme("system");
      media.setMatches(true);
    });
    expect(el()?.dataset.resolvedTheme).toBe("dark");

    act(() => {
      media.setMatches(false);
    });
    expect(el()?.dataset.resolvedTheme).toBe("light");
    expect(capturedResolvedThemes).toEqual(["light", "dark", "light", "dark", "light"]);
  });
});
