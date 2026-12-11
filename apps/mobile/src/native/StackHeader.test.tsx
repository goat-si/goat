// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { WorkspaceSlotOptionsContext } from "./v5-workspace-context";

const navMocks = vi.hoisted(() => ({
  screenNavigation: undefined as unknown,
  containerNavigation: undefined as unknown,
}));

vi.mock("@react-navigation/native", async () => {
  const { createContext: reactCreateContext, useContext: reactUseContext } =
    await vi.importActual<typeof import("react")>("react");
  const NavigationContext = reactCreateContext<unknown>(undefined);
  const NavigationContainerRefContext = reactCreateContext<unknown>(undefined);
  const NavigationRouteContext = reactCreateContext<{ readonly key: string } | undefined>(
    undefined,
  );
  return {
    NavigationContext,
    NavigationContainerRefContext,
    NavigationRouteContext,
    useNavigation: () => {
      const screen = reactUseContext(NavigationContext) ?? navMocks.screenNavigation;
      const root = reactUseContext(NavigationContainerRefContext) ?? navMocks.containerNavigation;
      return screen ?? root;
    },
  };
});

import {
  NavigationContainerRefContext,
  NavigationContext,
  NavigationRouteContext,
} from "@react-navigation/native";
import { NativeStackScreenOptions, useScreenOptionsWriter } from "./StackHeader";

let root: Root | null = null;

function makeContainerRef() {
  const setOptions = vi.fn(() => {
    throw new Error("Cannot call setOptions outside a screen");
  });
  const addListener = vi.fn(() => vi.fn());
  return {
    setOptions,
    addListener,
    getRootState: vi.fn(),
    resetRoot: vi.fn(),
    getState: vi.fn(),
    isFocused: () => true,
  };
}

function makeScreenNavigation() {
  const unsubscribe = vi.fn();
  return {
    setOptions: vi.fn(),
    addListener: vi.fn(() => unsubscribe),
    unsubscribe,
    getState: vi.fn(),
    isFocused: () => true,
  };
}

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  navMocks.screenNavigation = undefined;
  navMocks.containerNavigation = undefined;
  vi.unstubAllGlobals();
});

describe("NativeStackScreenOptions", () => {
  it("does not call setOptions or addListener when rendered outside a screen (container ref fallback)", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const containerRef = makeContainerRef();
    const onFocus = vi.fn();
    let writer: ReturnType<typeof useScreenOptionsWriter> = null;
    function Probe() {
      writer = useScreenOptionsWriter();
      return (
        <NativeStackScreenOptions
          options={{ headerSearchBarOptions: undefined }}
          listeners={{ focus: onFocus }}
        />
      );
    }

    root = createRoot(document.createElement("div"));
    expect(() => {
      act(() => {
        root!.render(
          <NavigationContainerRefContext.Provider value={containerRef as never}>
            <Probe />
          </NavigationContainerRefContext.Provider>,
        );
      });
    }).not.toThrow();

    expect(writer).toBeNull();
    expect(containerRef.setOptions).not.toHaveBeenCalled();
    expect(containerRef.addListener).not.toHaveBeenCalled();
  });

  it("does not call setOptions on a container-shaped navigation even when NavigationContainerRefContext is absent", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const containerRef = makeContainerRef();
    navMocks.containerNavigation = containerRef;

    root = createRoot(document.createElement("div"));
    expect(() => {
      act(() => {
        root!.render(<NativeStackScreenOptions options={{ headerShown: false }} />);
      });
    }).not.toThrow();

    expect(containerRef.setOptions).not.toHaveBeenCalled();
  });

  it("applies options and listeners when rendered inside a real screen NavigationContext", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const containerRef = makeContainerRef();
    const screenNav = makeScreenNavigation();
    const onFocus = vi.fn();

    root = createRoot(document.createElement("div"));
    act(() => {
      root!.render(
        <NavigationContainerRefContext.Provider value={containerRef as never}>
          <NavigationContext.Provider value={screenNav as never}>
            <NativeStackScreenOptions
              options={{ title: "Library" }}
              listeners={{ focus: onFocus }}
            />
          </NavigationContext.Provider>
        </NavigationContainerRefContext.Provider>,
      );
    });

    expect(containerRef.setOptions).not.toHaveBeenCalled();
    expect(screenNav.setOptions).toHaveBeenCalledWith({ title: "Library" });
    expect(screenNav.addListener).toHaveBeenCalledWith("focus", onFocus);

    act(() => root!.unmount());
    root = null;
    expect(screenNav.unsubscribe).toHaveBeenCalledTimes(1);
  });

  it("routes options to WorkspaceSlotOptionsContext when a route key is present", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const containerRef = makeContainerRef();
    const setSlotOptions = vi.fn();

    root = createRoot(document.createElement("div"));
    act(() => {
      root!.render(
        <NavigationContainerRefContext.Provider value={containerRef as never}>
          <WorkspaceSlotOptionsContext value={{ byRoute: new Map(), set: setSlotOptions }}>
            <NavigationRouteContext.Provider value={{ key: "Home-1", name: "Home" } as never}>
              <NativeStackScreenOptions options={{ title: "Inbox" }} />
            </NavigationRouteContext.Provider>
          </WorkspaceSlotOptionsContext>
        </NavigationContainerRefContext.Provider>,
      );
    });

    expect(setSlotOptions).toHaveBeenCalledWith("Home-1", { title: "Inbox" });
    expect(containerRef.setOptions).not.toHaveBeenCalled();
  });
});
