// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { EnvironmentId } from "@goat2/contracts";

import { remoteMachineKey } from "../fleet/threadMachine";

vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  View: ({
    children,
    accessibilityLabel,
    testID,
  }: {
    children?: ReactNode;
    accessibilityLabel?: string;
    testID?: string;
  }) => (
    <div aria-label={accessibilityLabel} data-testid={testID}>
      {children}
    </div>
  ),
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button onClick={onPress}>{children}</button>
  ),
}));
vi.mock("react-native-svg", () => ({
  default: (props: { testID?: string; width?: number; height?: number; viewBox?: string; children?: ReactNode }) => (
    <svg data-testid={props.testID} width={props.width} height={props.height} viewBox={props.viewBox}>
      {props.children}
    </svg>
  ),
  Path: (props: { d?: string }) => <path d={props.d} />,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
const state = vi.hoisted(() => ({
  ready: true,
  saved: [] as unknown[],
  fleet: [] as unknown[],
  tasks: [] as unknown[],
  manage: vi.fn(),
  pair: vi.fn(),
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ isReady: state.ready, environments: state.saved }),
}));
vi.mock("../fleet/useFleetMachines", () => ({ useFleetMachines: () => state.fleet }));
vi.mock("../../state/channels", () => ({
  channelEnvironment: { listTasks: (target: unknown) => target },
}));
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => ({
    environment: { capabilities: { goatBotMembers: false } },
  }),
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: unknown) => ({
    data: atom === null ? null : { tasks: state.tasks },
    cause: null,
    refresh: () => {},
  }),
}));
// Home's list helpers pull in native list code; the section and card shapes stand in for them.
vi.mock("./MobileBotFollowedThread", () => ({
  sectionLabel: (key: string, text: string) => ({ key, render: () => text }),
}));
vi.mock("./MobileBotTaskList", () => ({ carded: (items: unknown[]) => items }));
import { mobileBotComputerItems } from "./mobileBotComputerItems";

const hub = EnvironmentId.make("hub");
const saved = (environmentId: string, label: string, phase: string) => ({
  environmentId,
  label,
  serverConfig: null,
  connection: { phase },
});
const running = (taskId: string, title: string, host?: string) => ({
  taskId,
  title,
  status: "running",
  updatedAt: "2026-12-05T10:00:00.000Z",
  openQuestions: [] as unknown[],
  ...(host === undefined ? {} : { worker: { host } }),
});
const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | undefined;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  container.remove();
});
async function render() {
  document.body.appendChild(container);
  root ??= createRoot(container);
  const items = mobileBotComputerItems(
    {
    environmentId: hub,
    connected: true,
    botId: null,
    botName: "GOAT Bot",
    workKey: "",
    onManage: state.manage,
    onPair: state.pair,
    },
    (source, options) => source.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? "")),
  );
  await act(async () =>
    root?.render(
      <>
        {items.map((item) => (
          <section key={item.key} data-key={item.key}>
            {item.render()}
          </section>
        ))}
      </>,
    ),
  );
}
const section = (key: string) =>
  container.querySelector(`section[data-key="${key}"]`)?.textContent ?? "";
const labels = () =>
  [...container.querySelectorAll("[aria-label]")].map((node) => node.getAttribute("aria-label"));

it("lists every computer apart from the work, even when nothing runs", async () => {
  state.ready = true;
  state.saved = [saved("hub", "Studio", "connected"), saved("laptop", "Laptop", "available")];
  state.fleet = [
    { environmentId: remoteMachineKey(hub, "node-r"), label: "Render box", status: "online" },
  ];
  state.tasks = [];
  await render();
  expect(container.querySelectorAll("section")[0]?.textContent).toBe("Connected computers");
  expect(section("machines-label")).toBe("GOAT Bot's active work");
  const computers = section("computers");
  expect(computers).toContain("2 of 3 reachable now");
  expect(labels()).toEqual(
    expect.arrayContaining([
      "Studio, home computer, Connected",
      "Render box, Online via Studio",
      "Laptop, Saved · not connected",
    ]),
  );
  // A computer with nothing running is still a computer; no work is not no computers.
  expect(section("machines")).toContain("Nothing running");
  expect(computers).not.toContain("Nothing running");
});

it("never counts running work as a computer, or a stale fleet as online", async () => {
  state.ready = true;
  state.saved = [saved("hub", "Studio", "reconnecting")];
  state.fleet = [
    { environmentId: remoteMachineKey(hub, "node-r"), label: "Render box", status: "online" },
  ];
  state.tasks = [running("a", "Render the trailer", "ghost-box")];
  await render();
  const computers = section("computers");
  expect(computers).toContain("0 of 2 reachable now");
  expect(computers).not.toContain("Online");
  expect(computers).not.toContain("ghost-box");
  expect(labels()).toEqual(
    expect.arrayContaining(["Studio, home computer, Checking…", "Render box, Checking…"]),
  );
  expect(section("machines")).toContain("ghost-box");
  expect(section("machines")).toContain("Render the trailer");
});

it("says it is checking while the saved list loads, never that there are none", async () => {
  state.ready = false;
  state.saved = [];
  state.fleet = [];
  state.tasks = [];
  await render();
  expect(labels()).toContain("Checking computers…");
  expect(section("computers")).not.toContain("No computers");
});

it("offers pairing when the phone has no computer, and opens Settings for both actions", async () => {
  state.ready = true;
  state.saved = [];
  state.fleet = [];
  state.manage.mockClear();
  state.pair.mockClear();
  await render();
  expect(section("computers")).toContain("No computers on this phone yet");
  const button = (label: string) =>
    [...container.querySelectorAll("button")].find((item) => item.textContent === label);
  await act(async () => button("Pair a computer")?.click());
  await act(async () => button("Manage computers")?.click());
  expect(state.pair).toHaveBeenCalledTimes(1);
  expect(state.manage).toHaveBeenCalledTimes(1);
});

it("renders monochrome SVG computer icons and state pills for saved and fleet machines", async () => {
  state.ready = true;
  state.saved = [saved("hub", "Studio", "connected")];
  state.fleet = [
    { environmentId: remoteMachineKey(hub, "node-r"), label: "Render box", status: "online" },
  ];
  state.tasks = [running("a", "Build", "node-r")];
  await render();
  expect(container.querySelector('[data-testid="bot-computer-icon-hub"]')).not.toBeNull();
  expect(container.querySelector('[data-testid="bot-computer-state-hub"]')?.textContent).toBe(
    "Connected",
  );
  expect(
    container.querySelector(`[data-testid="bot-computer-icon-${remoteMachineKey(hub, "node-r")}"]`),
  ).not.toBeNull();
  expect(container.querySelector('[data-testid="bot-active-computer-icon-node-r"]')).not.toBeNull();
});
