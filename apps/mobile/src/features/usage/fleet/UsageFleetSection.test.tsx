// @vitest-environment jsdom
import type { FleetConnection } from "@goat/client-runtime/state/fleet-connection";
import type { FleetMachine, FleetSnapshot } from "@goat/client-runtime/state/fleet";
import {
  fleetMachineSubtitle,
  fleetMachineWork,
} from "@goat/client-runtime/state/fleet-machine-description";
import { EnvironmentId } from "@goat/contracts";
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { SafeGTContext, type SafeGTFn } from "../../../i18n/safeGT";
import ko from "../../../i18n/translations/ko.json";
import { localizedOfflineSnapshotAgeLabel } from "../../connection/useOfflineSnapshotAge";
import { localizedFleetConnectionLabel } from "./fleetLocalization";

const mockState = vi.hoisted(() => ({
  snapshot: {
    machines: [],
    threads: [],
    hiddenCloudAliases: [],
    hiddenRoutes: [],
    idleCloudMachines: [],
    totals: { running: 0, attention: 0, reported: 0, machines: 0 },
  } as FleetSnapshot,
  connections: new Map<string, FleetConnection>(),
  loading: false,
  presentations: new Map(),
  onSelectMachine: null as ((machineId: string) => void) | null,
}));

vi.mock("react-native", () => ({
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
  View: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
}));

vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ navigate: vi.fn() }),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => {
    if (atom === "fleetPageAtom") {
      return {
        snapshot: mockState.snapshot,
        connections: mockState.connections,
        loading: mockState.loading,
      };
    }
    if (atom === "fleetCloudAgentsAtom") return [];
    if (atom === "presentationsAtom") return mockState.presentations;
    return null;
  },
}));

vi.mock("../../../lib/appState", () => ({ useAppActive: () => true }));
vi.mock("../../../native/v5-workspace-context", async () => {
  const React = await import("react");
  return { NativeWorkspaceTabActivityContext: React.createContext({ active: true }) };
});
vi.mock("../../../state/fleet", () => ({
  mobileFleet: {
    fleetPageAtom: "fleetPageAtom",
    fleetCloudAgentsAtom: "fleetCloudAgentsAtom",
  },
}));
vi.mock("../../../state/presentation", () => ({
  environmentPresentations: { presentationsAtom: "presentationsAtom" },
}));
vi.mock("../../../state/shell", () => ({
  environmentShell: { offlineSnapshotAge: () => null },
}));
vi.mock("../../layout/adaptive-workspace-context", () => ({
  useAdaptiveWorkspaceLayout: () => ({ startNewTask: vi.fn() }),
}));
vi.mock("../../settings/HubAccessNotice", () => ({ HubAccessNotice: () => null }));
vi.mock("../../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => vi.fn(),
}));
vi.mock("../../threads/remoteLauncherReads", () => ({ useRemoteLauncherReads: () => {} }));
vi.mock("../../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ appearance: { baseFontSize: 15 } }),
}));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../../components/ui/Button", () => ({
  Button: (props: { readonly label: string; readonly onPress?: () => void }) =>
    createElement("button", { type: "button", onClick: props.onPress }, props.label),
}));
vi.mock("../../../components/ui/EmptyState", () => ({
  EmptyState: (props: {
    readonly title: string;
    readonly detail: string;
    readonly actionLabel?: string;
    readonly onAction?: () => void;
  }) =>
    createElement(
      "section",
      { "data-testid": "empty-state" },
      createElement("h2", null, props.title),
      createElement("p", null, props.detail),
      props.actionLabel ? createElement("button", { type: "button" }, props.actionLabel) : null,
    ),
}));
vi.mock("../../../components/ui/ListSection", () => ({
  ListSection: (props: { readonly title?: string; readonly children?: ReactNode }) =>
    createElement(
      "section",
      { "data-testid": "list-section" },
      props.title ? createElement("h3", null, props.title) : null,
      props.children,
    ),
}));
vi.mock("./UsageFleetGraph", () => ({
  UsageFleetGraph: (props: { readonly snapshot: FleetSnapshot; readonly onSelectMachine: (id: string) => void }) => {
    mockState.onSelectMachine = props.onSelectMachine;
    return createElement(
      "div",
      { "data-testid": "fleet-graph" },
      props.snapshot.machines.map((m) =>
        createElement(
          "button",
          {
            key: m.id,
            type: "button",
            onClick: () => props.onSelectMachine(m.id),
          },
          m.label,
        ),
      ),
    );
  },
}));
vi.mock("./usageFleetRows", () => ({
  FleetCloudRunRow: () => null,
  FleetMachineDot: () => null,
  FleetThreadRow: () => null,
  FleetQuietMachineRow: (props: { readonly machine: FleetMachine }) =>
    createElement("div", { "data-testid": `quiet-machine-${props.machine.id}` }, props.machine.label),
}));

import UsageFleetSection from "./UsageFleetSection";

function makeMachine(id: string, label: string, answering: boolean): FleetMachine {
  return {
    id,
    environmentId: EnvironmentId.make(`env-${id}`),
    label,
    subtitle: null,
    kind: "environment",
    os: null,
    machineKind: null,
    sshHost: null,
    reportedAliases: [],
    answering,
    running: 0,
    attention: 0,
    reported: 0,
    boat: null,
    agents: [],
  };
}

describe("UsageFleetSection disconnected parity (P0)", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("shows No machine connected instead of Nothing running when all machines are disconnected", async () => {
    mockState.snapshot = {
      machines: [makeMachine("m1", "Studio", false)],
      threads: [],
      hiddenCloudAliases: [],
      hiddenRoutes: [],
      idleCloudMachines: [],
      totals: { running: 0, attention: 0, reported: 0, machines: 1 },
    };

    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(createElement(UsageFleetSection)));
    expect(container.textContent).toContain("No machine connected");
    expect(container.textContent).not.toContain("Nothing running");
    await act(async () => root.unmount());
  });

  it("counts answering machines in detail copy and never labels a selected disconnected machine as Nothing running", async () => {
    mockState.snapshot = {
      machines: [
        makeMachine("m-online", "Mac Mini", true),
        makeMachine("m-offline", "Mac Studio", false),
      ],
      threads: [],
      hiddenCloudAliases: [],
      hiddenRoutes: [],
      idleCloudMachines: [],
      totals: { running: 0, attention: 0, reported: 0, machines: 2 },
    };

    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(createElement(UsageFleetSection)));

    expect(container.textContent).toContain("No thread is running on your 1 machine.");

    const offlineBtn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Mac Studio",
    );
    expect(offlineBtn).toBeDefined();
    await act(async () => {
      offlineBtn?.click();
    });

    expect(container.textContent).toContain("Showing Mac Studio");
    expect(container.textContent).not.toContain("Nothing running");
    await act(async () => root.unmount());
  });

  it("localizes disconnected, reconnecting, and machine status copy in Korean", async () => {
    const koGT: SafeGTFn = (source, vars) => {
      const translated = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
      if (!translated) return `[missing: ${source}]`;
      return vars
        ? formatMessage(translated, {
            locales: "ko",
            variables: vars as Record<string, string | number>,
          })
        : translated;
    };

    mockState.snapshot = {
      machines: [
        makeMachine("m-online", "Mac Mini", true),
        makeMachine("m-offline", "Mac Studio", false),
      ],
      threads: [],
      hiddenCloudAliases: [],
      hiddenRoutes: [],
      idleCloudMachines: [],
      totals: { running: 0, attention: 0, reported: 0, machines: 2 },
    };

    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(createElement(SafeGTContext, { value: koGT }, createElement(UsageFleetSection))),
    );

    expect(container.textContent).not.toContain("[missing:");
    expect(container.textContent).toContain("기기 1대에서 실행 중인 스레드가 없습니다.");
    expect(container.textContent).toContain("1대 연결 안 됨");
    expect(container.textContent).not.toContain("Nothing running");

    const offlineBtn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Mac Studio",
    );
    await act(async () => {
      offlineBtn?.click();
    });
    expect(container.textContent).toContain("Mac Studio 표시 중");
    expect(container.textContent).toContain("모두 보기");
    expect(container.textContent).toContain("연결 안 됨");

    expect(localizedFleetConnectionLabel("Not connected", koGT)).toBe("연결 안 됨");
    expect(localizedFleetConnectionLabel("Reconnecting", koGT)).toBe("다시 연결 중");
    expect(localizedFleetConnectionLabel("Unreachable", koGT)).toBe("연결 불가");
    expect(fleetMachineWork({ running: 2, attention: 1, reported: 0 }, koGT)).toBe(
      "2개 실행 중 · 1건 확인 필요",
    );
    expect(
      fleetMachineSubtitle(
        { os: "linux", machineKind: "server", subtitle: null, boat: null, viaLabel: "Studio" },
        koGT,
      ),
    ).toBe("Linux 서버 · Studio 경유");

    const now = Date.parse("2026-12-08T10:00:00.000Z");
    expect(localizedOfflineSnapshotAgeLabel("2026-12-08T09:59:45.000Z", now, koGT)).toBe(
      "마지막 상태: 방금 전",
    );
    expect(localizedOfflineSnapshotAgeLabel("2026-12-08T09:55:00.000Z", now, koGT)).toBe(
      "마지막 상태: 5분 전",
    );
    expect(localizedOfflineSnapshotAgeLabel("2026-12-08T07:00:00.000Z", now, koGT)).toBe(
      "마지막 상태: 3시간 전",
    );
    expect(localizedOfflineSnapshotAgeLabel("2026-12-05T10:00:00.000Z", now, koGT)).toBe(
      "마지막 상태: 3일 전",
    );

    await act(async () => root.unmount());
  });
});
