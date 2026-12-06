// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat/contracts";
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
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));
vi.mock("./MobileComputerUseEmergencyStop", () => ({
  stopHostComputerUseCommand: { key: "stop-cua" },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => mocks.stopCommand,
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

import {
  findActiveThreadAutomation,
  MobileAutomationStrip,
} from "./MobileAutomationStrip";
import type { ThreadFeedEntry } from "../../lib/threadActivity";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const ENV = EnvironmentId.make("env-mac");

function makeComputerUseFeed(status: "running" | "completed"): ReadonlyArray<ThreadFeedEntry> {
  return [
    {
      kind: "work_log",
      activities: [
        {
          projectedItem: {
            item: {
              type: "dynamic_tool",
              status,
              toolName: "cua-driver.click",
              input: { name: "Safari" },
              output: undefined,
            },
          },
        },
      ],
    } as unknown as ThreadFeedEntry,
  ];
}

describe("MobileAutomationStrip (U4)", () => {
  beforeEach(() => {
    mocks.stopCommand.mockReset();
    mocks.phoneCapabilities = ["computer_use_stop"];
    mocks.hostComputerUseState = null;
  });

  it("detects active computer-use calls in feed and ignores completed ones", () => {
    expect(findActiveThreadAutomation(makeComputerUseFeed("running")).active).toBe(true);
    expect(findActiveThreadAutomation(makeComputerUseFeed("completed")).active).toBe(false);
  });

  it("renders a persistent top Emergency Stop strip during active automation and stops in one tap", async () => {
    mocks.stopCommand.mockResolvedValue(AsyncResult.success({ stopped: true }));
    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        <MobileAutomationStrip
          environmentId={ENV}
          feed={makeComputerUseFeed("running")}
        />,
      );
    });

    const stopBtn = host.querySelector(
      '[data-testid="mobile-automation-strip-stop"]',
    ) as HTMLButtonElement | null;
    expect(stopBtn).not.toBeNull();
    expect(stopBtn?.textContent).toContain("Emergency stop");

    await act(async () => {
      stopBtn?.click();
    });

    expect(mocks.stopCommand).toHaveBeenCalledWith({
      environmentId: ENV,
      input: {},
    });
    expect(
      host.querySelector('[data-testid="mobile-automation-strip-stopped"]')?.textContent,
    ).toContain("Computer use stopped");
    expect(
      host.querySelector('[data-testid="mobile-automation-strip-stopped"]')?.textContent,
    ).toContain("Resume on desktop");

    act(() => root.unmount());
  });

  it("stays hidden when no automation is active and shows stopped strip when host reports emergencyStopped", () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        <MobileAutomationStrip
          environmentId={ENV}
          feed={makeComputerUseFeed("completed")}
        />,
      );
    });
    expect(host.innerHTML).toBe("");

    mocks.hostComputerUseState = { emergencyStopped: true };
    act(() => {
      root.render(
        <MobileAutomationStrip
          environmentId={ENV}
          feed={makeComputerUseFeed("completed")}
        />,
      );
    });
    expect(
      host.querySelector('[data-testid="mobile-automation-strip-stopped"]')?.textContent,
    ).toContain("Computer use stopped");

    act(() => root.unmount());
  });

  it("forwards remote machine target when stopping a remote thread and ignores local gateway hostState", async () => {
    mocks.stopCommand.mockResolvedValue(AsyncResult.success({ stopped: true }));
    mocks.hostComputerUseState = { emergencyStopped: true };
    const remoteThreadId = ThreadId.make(
      encodeRemoteMachineThreadId("node-mac-studio", "thread-remote-7"),
    );
    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        <MobileAutomationStrip
          environmentId={ENV}
          threadId={remoteThreadId}
          feed={makeComputerUseFeed("running")}
        />,
      );
    });

    // Must show the active remote stop strip rather than falsely showing the local gateway's stopped state.
    const stopBtn = host.querySelector(
      '[data-testid="mobile-automation-strip-stop"]',
    ) as HTMLButtonElement | null;
    expect(stopBtn).not.toBeNull();

    await act(async () => {
      stopBtn?.click();
    });

    expect(mocks.stopCommand).toHaveBeenCalledWith({
      environmentId: ENV,
      input: {
        machine: { nodeId: "node-mac-studio", name: "node-mac-studio" },
        threadId: remoteThreadId,
      },
    });
    expect(
      host.querySelector('[data-testid="mobile-automation-strip-stopped"]')?.textContent,
    ).toContain("Computer use stopped");

    // Switching to another remote thread resets stoppedLocally cleanly (R3B-P1-4).
    const otherRemoteThreadId = ThreadId.make(
      encodeRemoteMachineThreadId("node-mac-mini", "thread-remote-8"),
    );
    act(() => {
      root.render(
        <MobileAutomationStrip
          environmentId={ENV}
          threadId={otherRemoteThreadId}
          feed={makeComputerUseFeed("running")}
        />,
      );
    });
    expect(host.querySelector('[data-testid="mobile-automation-strip-stopped"]')).toBeNull();
    expect(host.querySelector('[data-testid="mobile-automation-strip-stop"]')).not.toBeNull();

    act(() => root.unmount());
  });
});
