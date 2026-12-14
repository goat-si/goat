// @vitest-environment jsdom
import { act, createRef, forwardRef, useImperativeHandle, type Ref } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { RowBatch } from "./contract.ts";
import { GoatThreadFeedView, type GoatThreadFeedHandle } from "./GoatThreadFeedView.tsx";
import { FEED_THEME_COLOR_VARIABLES, type GoatThreadFeedTheme } from "./theme.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const bridgeState = vi.hoisted(() => ({
  nativeModule: { structuredBatch: true, isBackendAvailable: () => true } as Record<string, unknown> | null,
  received: [] as Array<unknown>,
}));

vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (name === "GoatThreadFeed" ? bridgeState.nativeModule : null),
  requireNativeView: () =>
    forwardRef(function MockNativeFeed(
      _props: Record<string, unknown>,
      ref: Ref<Record<string, unknown>>,
    ) {
      useImperativeHandle(ref, () => ({
        prepareForHistory: async () => ({}),
        applyRowBatch: async (payload: unknown) => {
          bridgeState.received.push(payload);
          return { accepted: true, revision: 1 };
        },
        scrollToBottom: async () => {},
        scrollToRow: async () => false,
        evaluateInWebView: async () => false,
      }));
      return null;
    }),
}));

const SAMPLE_THEME: GoatThreadFeedTheme = {
  scheme: "dark",
  colors: {
    ...(Object.fromEntries(
      Object.keys(FEED_THEME_COLOR_VARIABLES).map((role) => [role, "#808080"]),
    ) as Record<keyof typeof FEED_THEME_COLOR_VARIABLES, string>),
    statusRunning: "#4f8cff",
    statusDone: "#30d158",
    statusFailed: "#ff453a",
  },
  typography: {
    body: { fontSize: 16, lineHeight: 23 },
    small: { fontSize: 14, lineHeight: 19 },
    headings: [21, 19, 17, 15, 15, 15],
    code: { fontSize: 13, lineHeight: 19 },
  },
};

const SAMPLE_BATCH: RowBatch = {
  fromRevision: 0,
  revision: 1,
  hasMore: false,
  ops: [
    {
      op: "insert",
      afterId: null,
      rows: [{ id: "u1", kind: "user", text: { base: 0, value: "hi" } }],
    },
  ],
};

beforeEach(() => {
  bridgeState.received = [];
  bridgeState.nativeModule = { structuredBatch: true, isBackendAvailable: () => true };
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("GoatThreadFeedView structured batch bridge", () => {
  it("passes structured RowBatch directly without JSON.stringify on current native builds", async () => {
    const stringifySpy = vi.spyOn(JSON, "stringify");
    const ref = createRef<GoatThreadFeedHandle>();
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(<GoatThreadFeedView ref={ref} theme={SAMPLE_THEME} />);
    });
    stringifySpy.mockClear();

    const result = await ref.current!.applyRowBatch(SAMPLE_BATCH);
    expect(result).toEqual({ accepted: true, revision: 1 });
    expect(bridgeState.received).toHaveLength(1);
    expect(bridgeState.received[0]).toBe(SAMPLE_BATCH);
    expect(stringifySpy).not.toHaveBeenCalled();

    await act(async () => {
      root.unmount();
    });
  });

  it("falls back to JSON.stringify only for pre-refactor OTA binaries lacking structuredBatch: true", async () => {
    bridgeState.nativeModule = { historyRevision: 1 };
    const ref = createRef<GoatThreadFeedHandle>();
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(<GoatThreadFeedView ref={ref} theme={SAMPLE_THEME} />);
    });

    await ref.current!.applyRowBatch(SAMPLE_BATCH);
    expect(bridgeState.received).toHaveLength(1);
    expect(typeof bridgeState.received[0]).toBe("string");
    expect(JSON.parse(bridgeState.received[0] as string)).toEqual(SAMPLE_BATCH);

    await act(async () => {
      root.unmount();
    });
  });
});
