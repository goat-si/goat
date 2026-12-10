// @vitest-environment jsdom
// On phones the thread header's [>_] is one button to the thread's terminal screen (a separate screen, never a lens over
// the chat), its glyph filled while a terminal runs. An iPad keeps the Terminal menu.
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { ReactNode } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../../components/ui/Toolbar", () => {
  const Toolbar = Object.assign((props: { children?: ReactNode }) => <div>{props.children}</div>, {
    Button: (props: { accessibilityLabel?: string; icon?: string; onPress?: () => void }) => (
      <button type="button" aria-label={props.accessibilityLabel} data-icon={props.icon} onClick={props.onPress} />
    ),
    Label: (props: { children?: ReactNode }) => <>{props.children}</>,
    Menu: (props: { title?: string; accessibilityLabel?: string; icon?: string; children?: ReactNode }) => (
      <div role="menu" aria-label={props.accessibilityLabel ?? props.title} data-icon={props.icon}>
        {props.children}
      </div>
    ),
    MenuAction: (props: { children?: ReactNode; onPress?: () => void }) => (
      <button type="button" onClick={props.onPress}>
        {props.children}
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
import { usesOneTapTerminalButton } from "./ThreadGitControls.logic";

const onPress = vi.fn();

function controlProps(liveCount?: number) {
  return {
    environmentId: "env",
    threadId: "thread",
    currentBranch: "main",
    gitStatus: null,
    gitOperationLabel: null,
    canOpenTerminal: true,
    canOperateTerminal: true,
    canOpenFiles: true,
    projectScripts: [],
    terminalSessions: [],
    onOpenTerminal: vi.fn(),
    onOpenNewTerminal: vi.fn(),
    onRunProjectScript: vi.fn(),
    onPull: vi.fn(),
    onRunAction: vi.fn(),
    ...(liveCount === undefined ? {} : { terminalButton: { liveCount, onPress } }),
  } as const;
}

const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  for (const root of roots.splice(0)) await act(() => root.unmount());
  onPress.mockClear();
});

async function terminalItem(props: ReturnType<typeof controlProps>) {
  let items: ReadonlyArray<Record<string, unknown>> = [];
  function Probe() {
    items = useThreadGitRightHeaderItems(props);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  roots.push(root);
  await act(() => root.render(<Probe />));
  const terminal = items.find((item) => item.identifier === "thread-right-terminal");
  if (!terminal) throw new Error("Missing Terminal header item");
  return terminal;
}

const glyph = (item: Record<string, unknown>) => (item.icon as { name: string }).name;

it("gives iPhones and Android phones the one-tap button, an iPad the menu", () => {
  expect(usesOneTapTerminalButton({ OS: "ios" })).toBe(true);
  expect(usesOneTapTerminalButton({ OS: "android" })).toBe(true);
  expect(usesOneTapTerminalButton({ OS: "ios", isPad: true })).toBe(false);
});

it("is one button that opens the terminal screen in one tap", async () => {
  const item = await terminalItem(controlProps(0));
  expect(item.type).toBe("button");
  expect(item.menu).toBeUndefined();
  expect(glyph(item)).toBe("terminal");
  expect(item.accessibilityLabel).toBe("Open terminal");
  (item.onPress as () => void)();
  expect(onPress).toHaveBeenCalledTimes(1);
});

it("marks running terminals on the same button: filled glyph, count in its label", async () => {
  const item = await terminalItem(controlProps(2));
  expect(glyph(item)).toBe("terminal.fill");
  expect(item.accessibilityLabel).toBe("Open terminal (2 running)");
});

it("keeps the Terminal menu on an iPad", async () => {
  const item = await terminalItem(controlProps());
  expect(item.type).toBe("menu");
});

it("older iPhones' toolbar shows the same single button", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() => root.render(<ThreadGitControls {...controlProps(1)} showGitControls={false} />));
  expect(container.querySelector('[role="menu"][data-icon^="terminal"]')).toBeNull();
  const button = container.querySelector<HTMLButtonElement>('button[data-icon="terminal.fill"]');
  expect(button?.getAttribute("aria-label")).toBe("Open terminal (1 running)");
  await act(() => button?.click());
  expect(onPress).toHaveBeenCalledTimes(1);
});
