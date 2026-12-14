// @vitest-environment jsdom
import { act, type ComponentProps, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { NativeStackView } from "@react-navigation/native-stack";
import { describe, expect, it, vi } from "vite-plus/test";

type ViewProps = ComponentProps<typeof NativeStackView>;

const harness = vi.hoisted(() => ({
  passthrough: ({ children }: { readonly children?: ReactNode }) => children,
  descriptors: {} as Record<string, { route: { key: string; name: string }; navigation: object; options: { presentation?: string }; render: () => ReactNode }>,
  state: {
    key: "root",
    routes: [{ key: "home", name: "Home" }],
    index: 0,
    routeNames: ["Home"],
    preloadedRoutes: [],
    type: "stack",
    stale: false,
  },
  receivedDescriptors: [] as Array<ViewProps["descriptors"]>,
  renderedSheetContext: null as boolean | null,
}));

vi.mock("@react-navigation/native", () => ({
  createNavigatorFactory: (Navigator: unknown) => () => ({ Navigator }),
  StackRouter: () => null,
  useNavigationBuilder: () => ({
    state: harness.state,
    navigation: { dispatch: vi.fn(), getState: () => harness.state },
    descriptors: harness.descriptors,
    describe: (route: { key: string }) => harness.descriptors[route.key],
    NavigationContent: harness.passthrough,
  }),
}));

vi.mock("@react-navigation/native-stack", () => ({
  NativeStackView: (props: ViewProps) => {
    harness.receivedDescriptors.push(props.descriptors);
    const active = props.state.routes[props.state.index]!;
    return props.descriptors[active.key]?.render() ?? null;
  },
}));

import { use } from "react";
import { RoutedFormSheetContext } from "../../components/ui/RoutedFormSheetContext";
import { createWorkspaceStackNavigator } from "./createWorkspaceStackNavigator.android";

function SheetProbe() {
  harness.renderedSheetContext = use(RoutedFormSheetContext);
  return <span>sheet</span>;
}

describe("createWorkspaceStackNavigator (Android)", () => {
  it("preserves descriptors reference unchanged when no route is a formSheet", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.receivedDescriptors = [];
    const cardDescriptors = {
      home: {
        route: { key: "home", name: "Home" },
        navigation: {},
        options: { presentation: "card" },
        render: () => <span>home</span>,
      },
    };
    harness.descriptors = cardDescriptors;
    harness.state = {
      ...harness.state,
      routes: [{ key: "home", name: "Home" }],
      index: 0,
    };

    const { Navigator } = createWorkspaceStackNavigator();
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(<Navigator><></></Navigator>));
      expect(harness.receivedDescriptors.at(-1)).toBe(cardDescriptors);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("wraps formSheet descriptors in RoutedFormSheetContext and memoizes across identical descriptors", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.receivedDescriptors = [];
    harness.renderedSheetContext = null;
    const sheetDescriptors = {
      home: {
        route: { key: "home", name: "Home" },
        navigation: {},
        options: { presentation: "card" },
        render: () => <span>home</span>,
      },
      pair: {
        route: { key: "pair", name: "Pair" },
        navigation: {},
        options: { presentation: "formSheet" },
        render: () => <SheetProbe />,
      },
    };
    harness.descriptors = sheetDescriptors;
    harness.state = {
      ...harness.state,
      routes: [{ key: "home", name: "Home" }, { key: "pair", name: "Pair" }],
      index: 1,
    };

    const { Navigator } = createWorkspaceStackNavigator();
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(<Navigator><></></Navigator>));
      expect(harness.renderedSheetContext).toBe(true);
      const firstMapped = harness.receivedDescriptors.at(-1);
      act(() => root.render(<Navigator><></></Navigator>));
      const secondMapped = harness.receivedDescriptors.at(-1);
      expect(secondMapped).toBe(firstMapped);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
