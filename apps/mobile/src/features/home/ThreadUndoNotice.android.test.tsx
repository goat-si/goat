// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  notice: null as null | { readonly action: string; readonly undo: () => Promise<void> },
  keyboard: { isVisible: false, height: 0 },
  keyboardHookCalls: 0,
  toastMounts: 0,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  View: (props: { readonly children?: ReactNode; readonly style?: { readonly bottom?: number } }) => (
    <div data-bottom={props.style?.bottom}>{props.children}</div>
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 24, left: 0 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (state: { isVisible: boolean; height: number }) => unknown) => {
    mocks.keyboardHookCalls += 1;
    return selector(mocks.keyboard);
  },
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useDuoBottomBarInset: () => undefined,
  useNativeLayoutMetrics: () => null,
  useNativeColumnLayoutMetrics: () => null,
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => ({ bottomClearance: 48, state: { tabs: { threads: {} } } }),
}));
vi.mock("./thread-undo-notice", () => ({
  useThreadUndoNotice: () => mocks.notice,
  readThreadUndoNotice: () => mocks.notice,
  dismissThreadUndoNotice: vi.fn(),
}));
vi.mock("../../components/ui/Toast", async () => {
  const { useEffect } = await import("react");
  return {
    Toast: (props: { readonly message: string }) => {
      useEffect(() => {
        mocks.toastMounts += 1;
      }, []);
      return <div data-toast={props.message}>{props.message}</div>;
    },
  };
});

import { ThreadUndoNotice } from "./ThreadUndoNotice";

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  mocks.notice = null;
  mocks.keyboard = { isVisible: false, height: 0 };
  mocks.keyboardHookCalls = 0;
  mocks.toastMounts = 0;
});

describe("ThreadUndoNotice Android keyboard isolation & offset", () => {
  it("does not subscribe to useKeyboardState when hidden, raises above Android IME when shown, and remounts on notice replacement", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    await act(async () => root.render(<ThreadUndoNotice visible />));
    cleanup = () => act(async () => root.unmount());
    expect(mocks.keyboardHookCalls).toBe(0);

    // Show notice while Android keyboard is open (300dp).
    mocks.notice = { action: "Archived", undo: async () => {} };
    mocks.keyboard = { isVisible: true, height: 300 };
    await act(async () => root.render(<ThreadUndoNotice visible />));
    expect(mocks.keyboardHookCalls).toBeGreaterThan(0);
    expect(container.querySelector("[data-bottom]")?.getAttribute("data-bottom")).toBe("312");
    expect(mocks.toastMounts).toBe(1);

    // Floating Samsung Keyboard (isVisible=true, height=0) does not lift with a bogus offset.
    mocks.keyboard = { isVisible: true, height: 0 };
    await act(async () => root.render(<ThreadUndoNotice visible />));
    expect(container.querySelector("[data-bottom]")?.getAttribute("data-bottom")).toBe("48");

    // Replacing the notice remounts Toast cleanly to cancel any in-flight swipe gesture.
    mocks.notice = { action: "Deleted", undo: async () => {} };
    await act(async () => root.render(<ThreadUndoNotice visible />));
    expect(mocks.toastMounts).toBe(2);
  });
});
