// @vitest-environment jsdom
// FLEET-WIRE-3 (#4502): Home lists an unlinked busy machine's needs-you and running threads from its live heads, a tap
// opens the remote thread as its loaded shell would, and once that shell is loaded the head row leaves (no duplicate).
import { FleetInterestSession } from "@goat/client-runtime/goat2/fleet-interest";
import { applyFleetSummaryFrame, createFleetSummaryState, encodeRemoteMachineThreadId } from "@goat2/client";
import { LIVE_SCENARIO, LIVE_SCENARIO_LOCAL, LIVE_SCENARIO_PEER } from "@goat2/client/testing/fleetLiveHeads";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { remoteMachineKey } from "../fleet/threadMachine";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type NativeProps = {
  readonly children?: ReactNode;
  readonly accessibilityLabel?: string;
  readonly accessibilityRole?: string;
  readonly className?: string;
  readonly testID?: string;
  readonly onPress?: () => void;
};

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (opts: { ios?: unknown; default?: unknown }) => opts.ios ?? opts.default },
  View: (props: NativeProps) => <div className={props.className} data-testid={props.testID}>{props.children}</div>,
  Pressable: (props: NativeProps) => (
    <button aria-label={props.accessibilityLabel} data-role={props.accessibilityRole} className={props.className} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (source: string) => source }));

import { ThreadListLiveHeads } from "./ThreadListLiveHeads";

const HUB = EnvironmentId.make("env-live-heads-home");
const sink = { openMachine: () => {}, setMachineInterest: () => {} };
const onSelectThread = vi.fn();
let root: Root;
let container: HTMLDivElement;
let session: FleetInterestSession;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  onSelectThread.mockReset();
  session = new FleetInterestSession(HUB, LIVE_SCENARIO_LOCAL.nodeId, sink);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  session.close();
});

const peerShell = (threadId: string) => ({ environmentId: HUB, id: ThreadId.make(encodeRemoteMachineThreadId(LIVE_SCENARIO_PEER.nodeId, threadId)) });
const render = (threads: ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly id: ThreadId }>) =>
  act(() =>
    root.render(<ThreadListLiveHeads visible threads={threads} selectedEnvironmentId={null} onSelectThread={onSelectThread} />),
  );
const rowLabels = () => [...container.querySelectorAll("button")].map((row) => row.getAttribute("aria-label"));

describe("ThreadListLiveHeads", () => {
  it("lists an unlinked peer's threads with no shell loaded, and opens one as its remote thread", () => {
    const state = createFleetSummaryState();
    act(() => session.update(applyFleetSummaryFrame(state, LIVE_SCENARIO[0]!.frame)!.machines));
    render([]);
    expect(rowLabels()).toEqual([
      "Fix the login flow, Busy peer, Needs you",
      "Refactor the store, Busy peer, Running",
    ]);
    act(() => container.querySelectorAll("button")[1]!.click());
    expect(onSelectThread).toHaveBeenCalledWith({
      environmentId: HUB,
      id: encodeRemoteMachineThreadId(LIVE_SCENARIO_PEER.nodeId, "t-build"),
    });
  });

  it("drops a head row once its thread's shell has loaded, so the thread is listed once", () => {
    const state = createFleetSummaryState();
    act(() => session.update(applyFleetSummaryFrame(state, LIVE_SCENARIO[0]!.frame)!.machines));
    render(LIVE_SCENARIO[2]!.hydrated.map(peerShell));
    expect(rowLabels()).toEqual(["Fix the login flow, Busy peer, Needs you"]);
  });

  it("follows the fleet feed: heads that move on replace the rows, a host before #4502 shows none", () => {
    const state = createFleetSummaryState();
    render([]);
    expect(container.querySelector('[data-testid="home-live-heads"]')).toBeNull();
    for (const step of LIVE_SCENARIO) {
      act(() => session.update(applyFleetSummaryFrame(state, step.frame)!.machines));
      render(step.hydrated.map(peerShell));
      expect(rowLabels(), step.label).toEqual(
        step.expected.map((row) => [row.title, "Busy peer", row.status === "needs_you" ? "Needs you" : "Running"].join(", ")),
      );
    }
    expect(container.querySelector('[data-testid="home-live-heads"]')).toBeNull();
  });
  it("lists a peer's thread through the selected hub when its only loaded shell came through another hub (review r2 P1)", () => {
    const other = EnvironmentId.make("env-live-heads-other");
    const second = new FleetInterestSession(other, "other-node", sink);
    try {
      act(() => {
        session.update(applyFleetSummaryFrame(createFleetSummaryState(), LIVE_SCENARIO[0]!.frame)!.machines);
        second.update(applyFleetSummaryFrame(createFleetSummaryState(), LIVE_SCENARIO[0]!.frame)!.machines);
      });
      act(() =>
        root.render(
          <ThreadListLiveHeads visible threads={[{ ...peerShell("t-ask"), archivedAt: null } as never]}
            selectedEnvironmentId={remoteMachineKey(other, LIVE_SCENARIO_PEER.nodeId)} onSelectThread={onSelectThread} />,
        ),
      );
      expect(rowLabels()).toEqual(["Fix the login flow, Busy peer, Needs you", "Refactor the store, Busy peer, Running"]);
      act(() => container.querySelectorAll("button")[0]!.click());
      expect(onSelectThread).toHaveBeenCalledWith({ environmentId: other, id: encodeRemoteMachineThreadId(LIVE_SCENARIO_PEER.nodeId, "t-ask") });
    } finally {
      second.close();
    }
  });
});
