// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, PreviewTabId, ThreadId, type PreviewSessionSnapshot } from "@goat2/contracts";

const mocks = vi.hoisted(() => ({
  isGoat2: true,
  lastMenuProps: null as {
    readonly actions: ReadonlyArray<{ readonly id?: string; readonly title: string }>;
    readonly onPressAction: (event: { readonly nativeEvent: { readonly event: string } }) => void;
  } | null,
  adjust: vi.fn(async () => ({ _tag: "Success" })),
  resize: vi.fn(async () => ({ _tag: "Success" })),
  close: vi.fn(async () => ({ _tag: "Success" })),
  sendGoat2Input: vi.fn(async () => ({ _tag: "Success" })),
  dialogAlert: vi.fn(),
  reset() {
    this.isGoat2 = true;
    this.lastMenuProps = null;
    this.adjust.mockClear();
    this.resize.mockClear();
    this.close.mockClear();
    this.sendGoat2Input.mockClear();
    this.dialogAlert.mockClear();
  },
}));

const commandTokens = vi.hoisted(() => ({
  adjust: { name: "adjust" },
  resize: { name: "resize" },
  close: { name: "close", permissionAtom: () => ({ name: "close-perm" }) },
  goat2Input: { name: "goat2Input" },
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => true,
}));

// The menu actions are the same on both platforms; these cases read them through the iOS Menu.
vi.mock("react-native", () => ({ Platform: { OS: "ios" } }));
vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({ AndroidAnchoredMenu: () => null }));

vi.mock("../../components/ui/Dialog", () => ({
  alert: mocks.dialogAlert,
}));

vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: () => <span data-testid="control-pill" />,
}));

vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    readonly actions: ReadonlyArray<{ readonly id?: string; readonly title: string }>;
    readonly onPressAction: (event: { readonly nativeEvent: { readonly event: string } }) => void;
    readonly children?: ReactNode;
  }) => {
    mocks.lastMenuProps = props;
    return <div data-testid="browser-tab-menu">{props.children}</div>;
  },
}));

vi.mock("../../state/preview", () => ({
  previewEnvironment: {
    adjust: commandTokens.adjust,
    resize: commandTokens.resize,
    close: commandTokens.close,
  },
}));

vi.mock("../../state/session", () => ({
  useEnvironmentIsGoat2Pen: () => mocks.isGoat2,
}));

vi.mock("./useGoat2LiveView", () => ({
  goat2LiveViewInputCommand: commandTokens.goat2Input,
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (token: unknown) => {
    if (token === commandTokens.adjust) return mocks.adjust;
    if (token === commandTokens.resize) return mocks.resize;
    if (token === commandTokens.close) return mocks.close;
    if (token === commandTokens.goat2Input) return mocks.sendGoat2Input;
    return vi.fn();
  },
}));

import { BrowserTabMenu } from "./BrowserTabMenu";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const sampleTab: PreviewSessionSnapshot = {
  threadId: ThreadId.make("t-1"),
  tabId: PreviewTabId.make("tab-1"),
  navStatus: { _tag: "Idle" },
  canGoBack: false,
  canGoForward: false,
  runtime: "server",
  serverRendered: true,
  automationOwner: "agent",
  updatedAt: "",
};

describe("BrowserTabMenu GOAT 2 unification (FA-P0-3)", () => {
  beforeEach(() => {
    mocks.reset();
  });

  it("hides dead v1 preview actions on GOAT 2 Pen and routes hard-reload to GOAT 2 live-view input", async () => {
    mocks.isGoat2 = true;
    const onPaste = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);

    act(() => {
      root.render(
        <BrowserTabMenu
          environmentId={EnvironmentId.make("env-goat2")}
          tab={sampleTab}
          streaming
          onPaste={onPaste}
        />,
      );
    });

    const actionIds = mocks.lastMenuProps?.actions.map((action) => action.id) ?? [];
    expect(actionIds).toEqual(["paste", "hard-reload"]);

    await act(async () => {
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "paste" } });
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "hard-reload" } });
      // Even if a legacy action id is delivered, GOAT 2 must never invoke v1 previewEnvironment commands.
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "close" } });
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "zoom:in" } });
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "viewport:fill" } });
    });

    expect(onPaste).toHaveBeenCalledTimes(1);
    expect(mocks.sendGoat2Input).toHaveBeenCalledTimes(1);
    expect(mocks.sendGoat2Input).toHaveBeenCalledWith({
      environmentId: "env-goat2",
      input: {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-1",
        event: { type: "reload", ignoreCache: true },
      },
    });
    expect(mocks.adjust).not.toHaveBeenCalled();
    expect(mocks.resize).not.toHaveBeenCalled();
    expect(mocks.close).not.toHaveBeenCalled();

    act(() => root.unmount());
  });

  it("calls custom onHardReload on GOAT 2 Pen when provided", async () => {
    mocks.isGoat2 = true;
    const onHardReload = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);

    act(() => {
      root.render(
        <BrowserTabMenu
          environmentId={EnvironmentId.make("env-goat2")}
          tab={sampleTab}
          streaming
          onHardReload={onHardReload}
        />,
      );
    });

    await act(async () => {
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "hard-reload" } });
    });

    expect(onHardReload).toHaveBeenCalledTimes(1);
    expect(mocks.sendGoat2Input).not.toHaveBeenCalled();
    expect(mocks.adjust).not.toHaveBeenCalled();

    act(() => root.unmount());
  });

  it("keeps full v1 previewEnvironment actions on legacy v1 environments", async () => {
    mocks.isGoat2 = false;
    const container = document.createElement("div");
    const root = createRoot(container);

    act(() => {
      root.render(
        <BrowserTabMenu
          environmentId={EnvironmentId.make("env-v1")}
          tab={sampleTab}
          streaming
        />,
      );
    });

    const actionIds = mocks.lastMenuProps?.actions.map((action) => action.id) ?? [];
    expect(actionIds).toContain("hard-reload");
    expect(actionIds).toContain("appearance");
    expect(actionIds).toContain("zoom");
    expect(actionIds).toContain("viewport");
    expect(actionIds).toContain("close");

    await act(async () => {
      mocks.lastMenuProps?.onPressAction({ nativeEvent: { event: "hard-reload" } });
    });

    expect(mocks.adjust).toHaveBeenCalledWith({
      environmentId: "env-v1",
      input: { threadId: "t-1", tabId: "tab-1", hardReload: true },
    });
    expect(mocks.sendGoat2Input).not.toHaveBeenCalled();

    act(() => root.unmount());
  });
});
