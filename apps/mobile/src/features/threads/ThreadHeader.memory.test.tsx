import { act } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";
import {
  createNativeMemoryHarness,
  renderNative,
  nativeEnv,
  type NativeMemoryHarness,
} from "../../testing/memoryNativeHarness";
const history = vi.hoisted(() => ({ allowed: true, select: vi.fn() }));
const nativeMenu = vi.hoisted(() => ({ items: [] as Array<{ label: string; description?: string }> }));
const copied = vi.hoisted(() => ({ copyThreadShell: vi.fn(async () => true) }));
vi.mock("../../lib/copyThreadReference", () => copied);
vi.mock("../goat-bot/useMobileThreadFollowMenu", () => ({
  useMobileThreadFollowMenu: () => ({ actions: [], select: () => {}, dialog: null }),
}));
vi.mock("./useThreadHistoryMenu", () => ({
  useThreadHistoryMenu: () => ({
    actions: history.allowed ? [{ id: "input-history", title: "Computer use history" }] : [],
    select: history.select,
    dialog: null,
  }),
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: false },
    panes: {},
    toggleAuxiliaryPane: () => {},
    togglePrimarySidebar: () => {},
  }),
}));
vi.mock("../workspace/useAndroidWorkspaceNavigation", () => ({
  useWorkspaceBackNavigation: () => () => {},
}));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsSupported: () => false,
}));
vi.mock("./ThreadGitControls", () => ({
  ThreadGitControls: () => null,
  useThreadGitCenterHeaderItems: () => [],
  useThreadGitRightHeaderItems: () => [],
}));
vi.mock("../../components/ui/ScreenHeaderButton", () => ({ ScreenHeaderButton: () => null }));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: {
    subtitle?: string;
    options: {
      unstable_headerSubtitle?: string;
      unstable_headerRightItems?: () => Array<{ identifier: string; onPress: () => void }>;
    };
    actions: Array<{ accessibilityLabel: string; onPress: () => void }>;
    menus?: Array<{ title: string; items: Array<{ title: string; subtitle?: string; onPress: () => void }> }>;
  }) => {
    const native = props.options.unstable_headerRightItems?.() as
      | Array<{ identifier: string; onPress: () => void; menu?: { items: Array<{ label: string; description?: string }> } }>
      | undefined;
    nativeMenu.items = native?.find((item) => item.identifier === "thread-actions")?.menu?.items ?? [];
    return (
    <div>
      <span>{props.subtitle}</span>
      <span>{props.options.unstable_headerSubtitle}</span>
      {native?.map((item) => (
        <button key={item.identifier} onClick={item.onPress}>
          iOS {item.identifier}
        </button>
      ))}
      {props.menus?.flatMap((menu) =>
        menu.items.map((item) => (
          <button key={item.title} aria-description={item.subtitle} onClick={item.onPress}>
            {item.title}
          </button>
        )),
      )}
      {props.actions.map((action) => (
        <button key={action.accessibilityLabel} onClick={action.onPress}>
          Android {action.accessibilityLabel}
        </button>
      ))}
    </div>
    );
  },
}));
import { ThreadHeader } from "./ThreadHeader";
import { closeConversationFind, readConversationFind } from "../conversation-find/conversationFindStore";
import { openBoard, publishBoardEntry } from "../../lib/threadBoardEntry";
let h: NativeMemoryHarness;
let view: ReturnType<typeof renderNative>;
afterEach(async () => {
  await view?.unmount();
  h?.dispose();
});

it("keeps Copy thread on a remote thread, hides its other actions and keeps the route's subtitle", async () => {
  h = createNativeMemoryHarness();
  const props = {
    title: "Remote thread",
    subtitle: "Reconnecting…",
    remoteManagementReason: "Manage this thread on Studio Mac.",
    headerColor: "#000",
    usesNativeHeaderGlass: true,
    gitControls: {
      environmentId: nativeEnv,
      threadId: "goat2-remote:studio:thread",
      projectScripts: [],
      terminalSessions: [],
    },
    hasThreadCwd: false,
    hasWorkspaceRoot: false,
    fileInspectorSupported: false,
    inspectorMode: null,
    onToggleInspector: () => {},
    onOpenGitInspector: () => {},
    onOpenFilesInspector: () => {},
  } as unknown as Parameters<typeof ThreadHeader>[0];
  view = renderNative(h, <ThreadHeader {...props} />);
  await view.render();
  expect(view.container.textContent).not.toContain("Computer use history");
  expect(view.container.textContent).toContain("Reconnecting…");
  expect(view.container.textContent).not.toContain("Manage this thread on Studio Mac.");
  // Copy thread is first-class on every thread, here, on a linked machine or behind a hub (owner 2026-12-10).
  expect(view.container.textContent).toContain("Copy thread");
  await view.click("Copy thread");
  expect(copied.copyThreadShell).toHaveBeenCalledWith({
    environmentId: nativeEnv,
    id: "goat2-remote:studio:thread",
    title: "Remote thread",
  });
  // Find works on what the phone holds, so a remote thread has it as well.
  await view.click("Find in thread");
  expect(readConversationFind().key).toBe(`${nativeEnv}:goat2-remote:studio:thread`);
  closeConversationFind();
});
it("keeps memory management out of persistent headers on both platforms", async () => {
  h = createNativeMemoryHarness();
  const props = {
    title: "Synthetic thread",
    subtitle: "",
    headerColor: "#000",
    usesNativeHeaderGlass: true,
    gitControls: {
      environmentId: nativeEnv,
      threadId: "synthetic-thread",
      projectScripts: [],
      terminalSessions: [],
    },
    hasThreadCwd: false,
    hasWorkspaceRoot: false,
    fileInspectorSupported: false,
    inspectorMode: null,
    onToggleInspector: () => {},
    onOpenGitInspector: () => {},
    onOpenFilesInspector: () => {},
  } as unknown as Parameters<typeof ThreadHeader>[0];
  view = renderNative(h, <ThreadHeader {...props} />);
  await view.render();
  expect(view.container.textContent).not.toContain("memory");
  expect(view.container.textContent).toContain("Computer use history");
  await view.click("Computer use history");
  expect(history.select).toHaveBeenCalledWith("input-history");
  history.allowed = false;
  await view.rerender(<ThreadHeader {...props} />);
  expect(view.container.textContent).not.toContain("Computer use history");
  history.allowed = true;
  expect(h.navigations).toHaveLength(0);
  await act(async () => h.registry.set(h.configs(nativeEnv), null));
  await view.rerender(<ThreadHeader {...props} />);
  expect(view.container.textContent).not.toContain("memory");
});

it("lists side chat actions in the thread actions menu", async () => {
  h = createNativeMemoryHarness();
  const back = vi.fn();
  const props = {
    title: "Side chat",
    subtitle: "Fix login · Working",
    headerColor: "#000",
    usesNativeHeaderGlass: true,
    gitControls: {
      environmentId: nativeEnv,
      threadId: "side-chat-thread",
      projectScripts: [],
      terminalSessions: [],
    },
    hasThreadCwd: false,
    hasWorkspaceRoot: false,
    fileInspectorSupported: false,
    inspectorMode: null,
    onToggleInspector: () => {},
    onOpenGitInspector: () => {},
    onOpenFilesInspector: () => {},
    sideChatActions: [{ id: "side-chat-back", title: "Back to main thread", onPress: back }],
  } as unknown as Parameters<typeof ThreadHeader>[0];
  view = renderNative(h, <ThreadHeader {...props} />);
  await view.render();
  expect(view.container.textContent).toContain("Fix login · Working");
  await view.click("Back to main thread");
  expect(back).toHaveBeenCalledOnce();
  history.allowed = false;
  await view.rerender(<ThreadHeader {...props} />);
  expect(view.container.textContent).toContain("Back to main thread");
  history.allowed = true;
});

it("puts the thread's Board first in Thread actions while it is available, with what needs the person", async () => {
  h = createNativeMemoryHarness();
  const props = {
    title: "Board thread",
    subtitle: "",
    headerColor: "#000",
    usesNativeHeaderGlass: true,
    gitControls: {
      environmentId: nativeEnv,
      threadId: "board-thread",
      projectScripts: [],
      terminalSessions: [],
    },
    hasThreadCwd: false,
    hasWorkspaceRoot: false,
    fileInspectorSupported: false,
    inspectorMode: null,
    onToggleInspector: () => {},
    onOpenGitInspector: () => {},
    onOpenFilesInspector: () => {},
  } as unknown as Parameters<typeof ThreadHeader>[0];
  view = renderNative(h, <ThreadHeader {...props} />);
  await view.render();
  expect(nativeMenu.items.map((item) => item.label)).not.toContain("Board");
  const open = vi.fn();
  let unpublish = () => {};
  await act(async () => {
    unpublish = publishBoardEntry(`${nativeEnv}:board-thread`, { boardId: "brd_board-thread", needsYou: 2, active: 3, open });
  });
  expect(nativeMenu.items[0]).toEqual(
    expect.objectContaining({ label: "Board", description: "2 need you · 3 active" }),
  );
  const button = [...view.container.querySelectorAll("button")].find((node) => node.textContent === "Board");
  expect(button?.getAttribute("aria-description")).toBe("2 need you · 3 active");
  await view.click("Board");
  expect(open).toHaveBeenCalledOnce();
  expect(openBoard(`${nativeEnv}:board-thread`)).toBe(true);
  await act(async () => unpublish());
  expect(nativeMenu.items.map((item) => item.label)).not.toContain("Board");
});
