// @vitest-environment jsdom
import { EnvironmentId, ThreadId, type OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import { encodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  stopCommand: vi.fn(),
  phoneCapabilities: [] as ReadonlyArray<string>,
  hostComputerUseState: null as { readonly emergencyStopped: boolean; readonly reason?: string | null } | null,
}));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("@goat/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: () => ({ key: "stop-cua" }),
}));
vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {},
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => mocks.stopCommand,
}));
vi.mock("../../state/queries", () => ({
  useTurnItemDetail: () => ({ data: null }),
}));
vi.mock("./ThreadComputerUseHistory", () => ({
  ThreadComputerUseHistory: () => null,
}));
vi.mock("../../state/goat2PhoneCapabilities", () => ({
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP: "computer_use_stop",
  hasGoat2PhoneCapability: (caps: ReadonlyArray<string>, cap: string) => caps.includes(cap),
  useGoat2PhoneCapabilities: () => ({
    loaded: true,
    capabilities: mocks.phoneCapabilities,
  }),
  useHostComputerUseState: () => mocks.hostComputerUseState,
}));

import { MobileComputerUseEmergencyStop } from "./MobileComputerUseEmergencyStop";
import { ThreadComputerUseCard } from "./ThreadComputerUseCard";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const ENV = EnvironmentId.make("env-mac");

function renderControl(props: {
  active: boolean;
  emergencyStopped: boolean;
  supported?: boolean;
  reason?: string | null;
  onStopped?: () => void;
}) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => {
    root.render(
      <MobileComputerUseEmergencyStop
        environmentId={ENV}
        active={props.active}
        emergencyStopped={props.emergencyStopped}
        supported={props.supported}
        reason={props.reason}
        onStopped={props.onStopped}
      />,
    );
  });
  return {
    host,
    unmount: () => {
      act(() => root.unmount());
    },
  };
}

describe("MobileComputerUseEmergencyStop", () => {
  beforeEach(() => {
    mocks.stopCommand.mockReset();
    mocks.phoneCapabilities = [];
    mocks.hostComputerUseState = null;
  });

  it("hides the Stop control when the connected host does not advertise computer_use_stop", () => {
    mocks.phoneCapabilities = [];
    const { host, unmount } = renderControl({ active: true, emergencyStopped: false });
    expect(host.querySelector('[data-testid="mobile-cua-stop-button"]')).toBeNull();
    expect(host.innerHTML).toBe("");
    unmount();
  });

  it("renders nothing when idle and not emergency-stopped even if supported", () => {
    mocks.phoneCapabilities = ["computer_use_stop"];
    const { host, unmount } = renderControl({ active: false, emergencyStopped: false });
    expect(host.innerHTML).toBe("");
    unmount();
  });

  it("triggers emergency stop command when active and host advertises computer_use_stop, with zero Resume buttons", async () => {
    mocks.phoneCapabilities = ["computer_use_stop"];
    mocks.stopCommand.mockResolvedValue(AsyncResult.success({ stopped: true }));
    const onStopped = vi.fn();
    const { host, unmount } = renderControl({
      active: true,
      emergencyStopped: false,
      onStopped,
    });

    const stopButton = host.querySelector(
      '[data-testid="mobile-cua-stop-button"]',
    ) as HTMLButtonElement | null;
    expect(stopButton).not.toBeNull();
    expect(host.querySelectorAll("button")).toHaveLength(1);

    await act(async () => {
      stopButton?.click();
    });

    expect(mocks.stopCommand).toHaveBeenCalledWith({
      environmentId: ENV,
      input: { reason: "Emergency stop requested from mobile" },
    });
    expect(onStopped).toHaveBeenCalledTimes(1);
    unmount();
  });

  it("does NOT show the host-wide emergency-stopped banner for a normal per-run status === stopped", () => {
    mocks.phoneCapabilities = ["computer_use_stop"];
    mocks.hostComputerUseState = null;
    const host = document.createElement("div");
    const root = createRoot(host);
    const row = {
      sourceThreadId: ThreadId.make("thr-1"),
      item: {
        id: "item-1",
        type: "dynamic_tool",
        tool: "computer_use_click",
        arguments: { target: "Safari" },
        output: null,
      },
    } as unknown as OrchestrationV2ProjectedTurnItem;

    act(() => {
      root.render(
        <ThreadComputerUseCard
          environmentId={ENV}
          run={{ kind: "click", target: "Safari" } as never}
          status="stopped"
          row={row}
        />,
      );
    });

    expect(host.querySelector('[data-testid="mobile-cua-stopped-banner"]')).toBeNull();
    expect(host.querySelector('[data-testid="mobile-cua-stop-button"]')).toBeNull();
    act(() => root.unmount());
  });

  it("shows desktop-resume notice when host broadcasts emergencyStopped: true with zero Resume controls", () => {
    mocks.phoneCapabilities = ["computer_use_stop"];
    mocks.hostComputerUseState = {
      emergencyStopped: true,
      reason: "User pressed stop",
    };
    const { host, unmount } = renderControl({
      active: false,
      emergencyStopped: false,
    });

    expect(host.querySelector('[data-testid="mobile-cua-stopped-banner"]')).not.toBeNull();
    expect(host.textContent).toContain("Computer use stopped");
    expect(host.textContent).toContain("Resume computer use on your desktop to continue.");
    expect(host.textContent).toContain("User pressed stop");
    expect(host.querySelectorAll("button")).toHaveLength(0);
    unmount();
  });

  it("forwards remote machine & threadId from ThreadComputerUseCard and ignores local hub emergencyStopped (R3B-P0-2)", async () => {
    mocks.phoneCapabilities = ["computer_use_stop"];
    mocks.hostComputerUseState = { emergencyStopped: true, reason: "Local hub stopped" };
    mocks.stopCommand.mockResolvedValue(AsyncResult.success({ stopped: true }));
    const remoteThreadId = ThreadId.make(
      encodeRemoteMachineThreadId("node-studio", "thr-remote-42"),
    );
    const row = {
      sourceThreadId: remoteThreadId,
      item: {
        id: "item-remote-1",
        type: "dynamic_tool",
        tool: "computer_use_click",
        arguments: { target: "Safari" },
        output: null,
      },
    } as unknown as OrchestrationV2ProjectedTurnItem;

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <ThreadComputerUseCard
          environmentId={ENV}
          run={{ kind: "click", target: "Safari" } as never}
          status="running"
          row={row}
        />,
      );
    });

    // Must NOT show local hub's emergency-stopped banner on a remote thread; must render active Stop.
    expect(host.querySelector('[data-testid="mobile-cua-stopped-banner"]')).toBeNull();
    const stopButton = host.querySelector(
      '[data-testid="mobile-cua-stop-button"]',
    ) as HTMLButtonElement | null;
    expect(stopButton).not.toBeNull();

    await act(async () => {
      stopButton?.click();
    });

    expect(mocks.stopCommand).toHaveBeenCalledWith({
      environmentId: ENV,
      input: {
        reason: "Emergency stop requested from mobile",
        machine: { nodeId: "node-studio", name: "node-studio" },
        threadId: remoteThreadId,
      },
    });
    act(() => root.unmount());
  });
});
