// @vitest-environment jsdom
import { act, createContext, use, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { SafeAreaInsetsContext, useSafeAreaInsets } from "react-native-safe-area-context";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { NativeColumnLayoutMetricsContext } from "./native-layout-metrics";
import {
  NativeHeaderTopInset,
  NativeHeaderTopInsetConsumedContext,
  resolveNativeHeaderTopInset,
  useNativeHeaderTopInsetConsumed,
} from "./NativeHeaderTopInset";
import type { NativeLayoutMetrics } from "../lib/reserved-regions";

const MockHeaderHeightContext = createContext<number | undefined>(undefined);

vi.mock("./headerHeightBridge", async () => ({
  useNativeHeaderHeightContext: () => use(MockHeaderHeightContext),
  NativeHeaderHeightProvider: ({
    value,
    children,
  }: {
    value: number | undefined;
    children: ReactNode;
  }) => <MockHeaderHeightContext value={value}>{children}</MockHeaderHeightContext>,
}));

vi.mock("./safeAreaBridge", async () => {
  const SafeArea = await import("react-native-safe-area-context");
  return {
    useNativeSafeAreaInsets: () => SafeArea.useSafeAreaInsets(),
    NativeSafeAreaInsetsProvider: ({
      value,
      children,
    }: {
      value: { top: number; right: number; bottom: number; left: number };
      children: ReactNode;
    }) => <SafeArea.SafeAreaInsetsContext value={value}>{children}</SafeArea.SafeAreaInsetsContext>,
  };
});

const mocks = vi.hoisted(() => ({
  os: "ios" as "ios" | "android",
  insets: { top: 59, right: 0, bottom: 34, left: 0 },
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.os;
    },
  },
  View: ({
    children,
    testID,
    className,
    style,
  }: {
    children?: ReactNode;
    testID?: string;
    className?: string;
    style?: unknown;
  }) => {
    const flattened = Array.isArray(style)
      ? Object.assign({}, ...style.filter(Boolean))
      : ((style as Record<string, unknown> | undefined) ?? {});
    return (
      <div
        data-testid={testID}
        data-classname={className ?? ""}
        data-padding-top={String(flattened.paddingTop ?? 0)}
      >
        {children}
      </div>
    );
  },
}));

vi.mock("react-native-safe-area-context", async () => {
  const React = await import("react");
  const SafeAreaInsetsContext = React.createContext<{
    top: number;
    right: number;
    bottom: number;
    left: number;
  } | null>(null);
  return {
    SafeAreaInsetsContext,
    useSafeAreaInsets: () => React.useContext(SafeAreaInsetsContext) ?? mocks.insets,
  };
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function Probe() {
  const insets = useSafeAreaInsets();
  const headerHeight = use(MockHeaderHeightContext);
  const columnMetrics = use(NativeColumnLayoutMetricsContext);
  return (
    <span
      data-testid="probe"
      data-insets-top={String(insets.top)}
      data-insets-bottom={String(insets.bottom)}
      data-header-height={String(headerHeight ?? "undefined")}
      data-column-top={String(columnMetrics?.safeArea.top ?? "null")}
    />
  );
}

const sampleMetrics: NativeLayoutMetrics = {
  width: 393,
  height: 852,
  safeArea: { top: 103, right: 0, bottom: 34, left: 0 },
  verticalBarEdge: "none",
  bottomBarInset: 0,
  horizontalSizeClass: "compact",
  reservedRegions: [],
};

beforeEach(() => {
  mocks.os = "ios";
  mocks.insets = { top: 59, right: 0, bottom: 34, left: 0 };
});

describe("resolveNativeHeaderTopInset", () => {
  it("prioritizes columnMetrics -> headerHeight -> safeAreaTop and respects measured 0", () => {
    expect(
      resolveNativeHeaderTopInset({
        platformOs: "ios",
        enabled: true,
        alreadyConsumed: false,
        columnSafeAreaTop: 103,
        headerHeight: 98,
        safeAreaTop: 59,
      }),
    ).toBe(103);

    // 0 is a valid measured value and must not fall back to safeAreaTop.
    expect(
      resolveNativeHeaderTopInset({
        platformOs: "ios",
        enabled: true,
        alreadyConsumed: false,
        columnSafeAreaTop: 0,
        headerHeight: 98,
        safeAreaTop: 59,
      }),
    ).toBe(0);

    expect(
      resolveNativeHeaderTopInset({
        platformOs: "ios",
        enabled: true,
        alreadyConsumed: false,
        columnSafeAreaTop: undefined,
        headerHeight: 0,
        safeAreaTop: 59,
      }),
    ).toBe(0);

    expect(
      resolveNativeHeaderTopInset({
        platformOs: "android",
        enabled: true,
        alreadyConsumed: false,
        columnSafeAreaTop: 103,
        headerHeight: 98,
        safeAreaTop: 59,
      }),
    ).toBe(0);
  });
});

describe("NativeHeaderTopInset", () => {
  it("applies top padding once on iOS and zeroes downstream top-inset contexts", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <SafeAreaInsetsContext value={{ top: 103, right: 0, bottom: 34, left: 0 }}>
          <NativeColumnLayoutMetricsContext value={sampleMetrics}>
            <MockHeaderHeightContext value={103}>
              <NativeHeaderTopInset testID="outer">
                <NativeHeaderTopInset testID="inner">
                  <Probe />
                </NativeHeaderTopInset>
              </NativeHeaderTopInset>
            </MockHeaderHeightContext>
          </NativeColumnLayoutMetricsContext>
        </SafeAreaInsetsContext>,
      );
    });

    const outer = host.querySelector('[data-testid="outer"]');
    const inner = host.querySelector('[data-testid="inner"]');
    const probe = host.querySelector('[data-testid="probe"]');
    expect(outer?.getAttribute("data-padding-top")).toBe("103");
    expect(outer?.getAttribute("data-classname")).toBe("flex-1");
    // Nested NativeHeaderTopInset adds zero second padding.
    expect(inner?.getAttribute("data-padding-top")).toBe("0");
    // Downstream readers see top=0 across all three contexts while preserving bottom=34.
    expect(probe?.getAttribute("data-insets-top")).toBe("0");
    expect(probe?.getAttribute("data-insets-bottom")).toBe("34");
    expect(probe?.getAttribute("data-header-height")).toBe("0");
    expect(probe?.getAttribute("data-column-top")).toBe("0");
    act(() => root.unmount());
  });

  it("supports flex={false} for fixed-height top rows and adds zero padding on Android", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <MockHeaderHeightContext value={103}>
          <NativeHeaderTopInset testID="row" flex={false}>
            <Probe />
          </NativeHeaderTopInset>
        </MockHeaderHeightContext>,
      );
    });
    expect(host.querySelector('[data-testid="row"]')?.getAttribute("data-padding-top")).toBe("103");
    expect(host.querySelector('[data-testid="row"]')?.getAttribute("data-classname")).toBe("");

    mocks.os = "android";
    act(() => {
      root.render(
        <MockHeaderHeightContext value={56}>
          <NativeHeaderTopInset testID="android-root">
            <Probe />
          </NativeHeaderTopInset>
        </MockHeaderHeightContext>,
      );
    });
    expect(host.querySelector('[data-testid="android-root"]')?.getAttribute("data-padding-top")).toBe("0");
    expect(host.querySelector('[data-testid="probe"]')?.getAttribute("data-header-height")).toBe("56");
    act(() => root.unmount());
  });

  it("preserves child mount and local state across enabled false -> true -> false toggles", () => {
    let mounts = 0;
    let cleanups = 0;
    let bumpDraft: (() => void) | null = null;

    function StatefulEditor() {
      const [edits, setEdits] = useState(0);
      const insets = useSafeAreaInsets();
      const headerHeight = use(MockHeaderHeightContext);
      const columnMetrics = use(NativeColumnLayoutMetricsContext);
      const consumed = useNativeHeaderTopInsetConsumed();
      bumpDraft = () => setEdits((n) => n + 1);
      useEffect(() => {
        mounts += 1;
        return () => {
          cleanups += 1;
        };
      }, []);
      return (
        <span
          data-testid="editor"
          data-edits={String(edits)}
          data-insets-top={String(insets.top)}
          data-header-height={String(headerHeight ?? "undefined")}
          data-column-top={String(columnMetrics?.safeArea.top ?? "null")}
          data-consumed={String(consumed)}
        />
      );
    }

    const renderWith = (root: ReturnType<typeof createRoot>, enabled: boolean) => {
      act(() => {
        root.render(
          <SafeAreaInsetsContext value={{ top: 103, right: 0, bottom: 34, left: 0 }}>
            <NativeColumnLayoutMetricsContext value={sampleMetrics}>
              <MockHeaderHeightContext value={103}>
                <NativeHeaderTopInset testID="toggle" enabled={enabled}>
                  <StatefulEditor />
                </NativeHeaderTopInset>
              </MockHeaderHeightContext>
            </NativeColumnLayoutMetricsContext>
          </SafeAreaInsetsContext>,
        );
      });
    };

    const host = document.createElement("div");
    const root = createRoot(host);

    renderWith(root, false);
    act(() => bumpDraft?.());
    expect(mounts).toBe(1);
    expect(cleanups).toBe(0);
    expect(host.querySelector('[data-testid="toggle"]')?.getAttribute("data-padding-top")).toBe("0");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-edits")).toBe("1");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-insets-top")).toBe("103");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-consumed")).toBe("false");

    // Toggle enabled -> true: padding and zeroed contexts activate without remounting child.
    renderWith(root, true);
    expect(mounts).toBe(1);
    expect(cleanups).toBe(0);
    expect(host.querySelector('[data-testid="toggle"]')?.getAttribute("data-padding-top")).toBe("103");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-edits")).toBe("1");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-insets-top")).toBe("0");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-header-height")).toBe("0");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-column-top")).toBe("0");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-consumed")).toBe("true");

    // Toggle enabled -> false: contexts restore without remounting child or losing draft state.
    renderWith(root, false);
    expect(mounts).toBe(1);
    expect(cleanups).toBe(0);
    expect(host.querySelector('[data-testid="toggle"]')?.getAttribute("data-padding-top")).toBe("0");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-edits")).toBe("1");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-insets-top")).toBe("103");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-header-height")).toBe("103");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-column-top")).toBe("103");
    expect(host.querySelector('[data-testid="editor"]')?.getAttribute("data-consumed")).toBe("false");

    // Ancestor NativeHeaderTopInsetConsumedContext suppresses child inset (e.g. iPad sidebarPicker).
    act(() => {
      root.render(
        <SafeAreaInsetsContext value={{ top: 103, right: 0, bottom: 34, left: 0 }}>
          <NativeColumnLayoutMetricsContext value={sampleMetrics}>
            <NativeHeaderTopInsetConsumedContext value={true}>
              <NativeHeaderTopInset testID="consumed-child">
                <Probe />
              </NativeHeaderTopInset>
            </NativeHeaderTopInsetConsumedContext>
          </NativeColumnLayoutMetricsContext>
        </SafeAreaInsetsContext>,
      );
    });
    expect(
      host.querySelector('[data-testid="consumed-child"]')?.getAttribute("data-padding-top"),
    ).toBe("0");

    act(() => root.unmount());
  });
});
