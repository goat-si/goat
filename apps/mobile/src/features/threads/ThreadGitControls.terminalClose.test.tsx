import { act } from "react";
import { createRoot } from "react-dom/client";
import type { ReactNode } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../../components/ui/Toolbar", () => {
  const Toolbar = Object.assign((props: { children?: ReactNode }) => <div>{props.children}</div>, {
    Button: () => null,
    Label: (props: { children?: ReactNode }) => <>{props.children}</>,
    Menu: (props: { title?: string; accessibilityLabel?: string; children?: ReactNode }) => (
      <div role="menu" aria-label={props.accessibilityLabel ?? props.title}>
        {props.title ? <h3>{props.title}</h3> : null}
        {props.children}
      </div>
    ),
    MenuAction: (props: {
      children?: ReactNode;
      subtitle?: string;
      destructive?: boolean;
      disabled?: boolean;
      onPress?: () => void;
    }) => (
      <button
        type="button"
        data-destructive={props.destructive ? "true" : undefined}
        disabled={props.disabled}
        onClick={props.onPress}
      >
        {props.children}
        {props.subtitle ? <small>{props.subtitle}</small> : null}
      </button>
    ),
  });
  return { Toolbar };
});
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../native/useOpenPullRequest", () => ({ useOpenPullRequest: () => vi.fn() }));
vi.mock("../../components/ui/nativeHeaderMenu.ios", () => ({ createNativeHeaderMenu: () => null }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../pull-requests/pullRequestGlyphs", () => ({ PullRequestGlyph: { merged: "merged" } }));
import { ThreadGitControls, useThreadGitRightHeaderItems } from "./ThreadGitControls";
import type { TerminalMenuSession } from "../terminal/terminalMenu";

type NativeMenuItem = {
  readonly type: "action" | "submenu";
  readonly label: string;
  readonly description?: string;
  readonly destructive?: boolean;
  readonly onPress?: () => void;
  readonly items?: ReadonlyArray<NativeMenuItem>;
};

const session = (terminalId: string, running: boolean): TerminalMenuSession => ({
  terminalId,
  cwd: "/work/goat2",
  status: "running",
  hasRunningSubprocess: running,
  displayLabel: `Terminal ${terminalId}`,
  updatedAt: null,
});

function controlProps(input: {
  readonly sessions: ReadonlyArray<TerminalMenuSession>;
  readonly canOperateTerminal?: boolean;
  readonly onCloseTerminals: (terminalIds: ReadonlyArray<string>) => void;
}) {
  return {
    environmentId: "env",
    threadId: "thread",
    currentBranch: "main",
    gitStatus: null,
    gitOperationLabel: null,
    canOpenTerminal: true,
    canOperateTerminal: input.canOperateTerminal ?? true,
    canOpenFiles: true,
    projectScripts: [],
    terminalSessions: input.sessions,
    onOpenTerminal: vi.fn(),
    onOpenNewTerminal: vi.fn(),
    onCloseTerminals: input.onCloseTerminals,
    onRunProjectScript: vi.fn(),
    onPull: vi.fn(),
    onRunAction: vi.fn(),
  } as const;
}

const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  for (const root of roots.splice(0)) await act(() => root.unmount());
});

async function terminalMenuItems(props: ReturnType<typeof controlProps>) {
  let items: ReadonlyArray<Record<string, unknown>> = [];
  function Probe() {
    items = useThreadGitRightHeaderItems(props);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  roots.push(root);
  await act(() => root.render(<Probe />));
  const terminal = items.find((item) => item.identifier === "thread-right-terminal") as
    | { menu: { items: ReadonlyArray<NativeMenuItem> } }
    | undefined;
  if (!terminal) throw new Error("Missing Terminal header menu");
  return terminal.menu.items;
}

it("offers to close each terminal and all of them from the thread's Terminal menu", async () => {
  const onCloseTerminals = vi.fn();
  const items = await terminalMenuItems(
    controlProps({ sessions: [session("1", true), session("2", false)], onCloseTerminals }),
  );
  const close = items.find((item) => item.type === "submenu" && item.label === "Close terminal");
  expect(close?.items?.map((item) => [item.label, item.description, item.destructive])).toEqual([
    ["Terminal 1", "Task running · goat2", true],
    ["Terminal 2", "Ready · goat2", true],
    ["Close all terminals", "Stops 2 shells", true],
  ]);
  // Opening stays one tap: the session rows still open their terminal.
  expect(items.filter((item) => item.type === "action").map((item) => item.label)).toEqual([
    "No project scripts",
    "Terminal 1",
    "Terminal 2",
    "Open new terminal",
  ]);
  await act(() => close?.items?.[0]?.onPress?.());
  expect(onCloseTerminals).toHaveBeenLastCalledWith(["1"]);
  await act(() => close?.items?.[2]?.onPress?.());
  expect(onCloseTerminals).toHaveBeenLastCalledWith(["1", "2"]);
});

it("offers no close without terminal permission or without a terminal", async () => {
  const onCloseTerminals = vi.fn();
  const readOnly = await terminalMenuItems(
    controlProps({ sessions: [session("1", true)], canOperateTerminal: false, onCloseTerminals }),
  );
  expect(readOnly.some((item) => item.label === "Close terminal")).toBe(false);
  const empty = await terminalMenuItems(controlProps({ sessions: [], onCloseTerminals }));
  expect(empty.some((item) => item.label === "Close terminal")).toBe(false);
  const single = await terminalMenuItems(
    controlProps({ sessions: [session("1", false)], onCloseTerminals }),
  );
  expect(
    single.find((item) => item.label === "Close terminal")?.items?.map((item) => item.label),
  ).toEqual(["Terminal 1"]);
});

it("shows the same close entries in the toolbar menu older iPhones use", async () => {
  const onCloseTerminals = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() =>
    root.render(
      <ThreadGitControls
        {...controlProps({ sessions: [session("1", true), session("2", false)], onCloseTerminals })}
        showGitControls={false}
      />,
    ),
  );
  const closeMenu = [...container.querySelectorAll('[role="menu"]')].find(
    (menu) => menu.querySelector(":scope > h3")?.textContent === "Close terminal",
  );
  if (!closeMenu) throw new Error("Missing Close terminal menu");
  const buttons = [...closeMenu.querySelectorAll("button")];
  expect(buttons.map((button) => [button.textContent, button.dataset.destructive])).toEqual([
    ["Terminal 1Task running · goat2", "true"],
    ["Terminal 2Ready · goat2", "true"],
    ["Close all terminalsStops 2 shells", "true"],
  ]);
  await act(() => buttons[1]?.click());
  expect(onCloseTerminals).toHaveBeenLastCalledWith(["2"]);
});
