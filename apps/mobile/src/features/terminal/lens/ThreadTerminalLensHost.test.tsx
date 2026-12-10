// @vitest-environment jsdom
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  terminalMounts: new Map<string, number>(),
  terminalUnmounts: new Map<string, number>(),
  visible: new Map<string, boolean>(),
  chatMounts: 0,
  close: vi.fn(),
  hinge: null as { x: number; width: number } | null,
}));

vi.mock("react-native", async () => {
  const doubles = await import("./lensTestDoubles.test-support");
  return {
    AppState: { currentState: "active" },
    Platform: { OS: "android" },
    View: doubles.View,
    ScrollView: doubles.ScrollView,
    Pressable: doubles.Pressable,
  };
});
vi.mock("../../../components/ui/AppText", async () => ({ AppText: (await import("./lensTestDoubles.test-support")).Text }));
vi.mock("../../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../../i18n/safeGT", async () => {
  const { gtStub } = await import("./lensTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});
vi.mock("../../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../../../native/native-layout-metrics", () => ({ useNativeColumnLayoutMetrics: () => null }));
vi.mock("../../../native/window-hinge-context", async () => {
  const { createContext } = await import("react");
  return { WindowHingeContext: createContext(null) };
});
vi.mock("../../../state/session", () => ({ readEnvironmentScope: () => true }));
vi.mock("../../../state/terminal", () => ({ terminalEnvironment: { close: "close", restart: "restart" } }));
vi.mock("../../../state/use-atom-command", () => ({
  useAtomCommand: (command: string) => (command === "close" ? mocks.close : vi.fn()),
}));
vi.mock("../../../state/use-terminal-session", () => ({ useKnownTerminalSessions: () => ({ sessions: [] }) }));
vi.mock("../../../state/use-thread-selection", () => ({
  useThreadSelection: () => ({ selectedThread: { environmentId: "env-1", id: "thread-1" } }),
}));
vi.mock("../useTerminalAccess", () => ({ useTerminalAccess: () => ({ canOperate: true, canRead: true }) }));
vi.mock("../terminalClose", () => ({ confirmTerminalClose: vi.fn() }));
vi.mock("../ThreadTerminalRouteScreen", () => ({
  ThreadTerminal: (props: { terminalId: string; lens?: { visible: boolean } }) => {
    useLayoutEffect(() => {
      mocks.terminalMounts.set(props.terminalId, (mocks.terminalMounts.get(props.terminalId) ?? 0) + 1);
      return () => {
        mocks.terminalUnmounts.set(props.terminalId, (mocks.terminalUnmounts.get(props.terminalId) ?? 0) + 1);
      };
    }, [props.terminalId]);
    mocks.visible.set(props.terminalId, props.lens?.visible ?? false);
    return <div data-terminal={props.terminalId} />;
  },
}));

import { WindowHingeContext } from "../../../native/window-hinge-context";
import { layoutCallbacks } from "./lensTestDoubles.test-support";
import { ThreadTerminalLensHost } from "./ThreadTerminalLensHost";
import {
  resetThreadLensStoreForTests,
  showLensChat,
  showLensTerminal,
  useThreadLens,
} from "./threadLensStore";
import type { ThreadTerminalLens } from "./useThreadTerminalLens";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const key = "env-1:thread-1";

function Chat() {
  useLayoutEffect(() => {
    mocks.chatMounts += 1;
  }, []);
  return <div data-chat="" />;
}

function Harness() {
  const snapshot = useThreadLens(key);
  const lens: ThreadTerminalLens = {
    enabled: true,
    key,
    environmentId: "env-1" as never,
    threadId: "thread-1" as never,
    snapshot,
    terminals: [{ terminalId: "t1", status: "running", lastActiveAt: 1 }],
    labels: new Map([["t1", "Terminal 1"]]),
    cwds: new Map(),
    canOperate: true,
    canRead: true,
    select: (next) => (next === "chat" ? showLensChat(key) : showLensTerminal(key, "t1", ["t1"], 2)),
    showTerminal: (id) => showLensTerminal(key, id ?? "t1", ["t1"], 2),
    createTerminal: () => {},
  };
  return (
    <WindowHingeContext value={mocks.hinge}>
      <ThreadTerminalLensHost lens={lens}>
        <Chat />
      </ThreadTerminalLensHost>
    </WindowHingeContext>
  );
}

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(async () => {
  mocks.terminalMounts.clear();
  mocks.terminalUnmounts.clear();
  mocks.visible.clear();
  mocks.chatMounts = 0;
  mocks.close.mockClear();
  mocks.hinge = null;
  layoutCallbacks.length = 0;
  container = document.createElement("div");
  root = createRoot(container);
  await act(() => root.render(<Harness />));
});

afterEach(async () => {
  await act(() => root.unmount());
  resetThreadLensStoreForTests();
});

async function layout(width: number) {
  const callback = layoutCallbacks[layoutCallbacks.length - 1];
  await act(() => callback?.({ nativeEvent: { layout: { width, height: 800 } } }));
}

const chatPane = () => container.querySelector("[data-chat]")?.parentElement;
const segment = (lens: "chat" | "terminal") => container.querySelector("[data-testid=thread-lens-" + lens + "]") as HTMLButtonElement;

describe("thread lens host (<= 768pt)", () => {
  it("toggles chat and terminal without unmounting either, and never closes the terminal", async () => {
    await layout(390);
    expect(container.querySelector("[role=tablist]")).not.toBeNull();
    await act(() => segment("terminal").click());
    expect(mocks.terminalMounts.get("t1")).toBe(1);
    expect(mocks.visible.get("t1")).toBe(true);
    expect(chatPane()?.getAttribute("data-display")).toBe("none");
    expect(segment("terminal").getAttribute("aria-selected")).toBe("true");

    await act(() => segment("chat").click());
    expect(mocks.terminalUnmounts.get("t1") ?? 0).toBe(0);
    expect(mocks.visible.get("t1")).toBe(false);
    expect(chatPane()?.getAttribute("data-display")).toBe("flex");

    await act(() => segment("terminal").click());
    expect(mocks.terminalMounts.get("t1")).toBe(1);
    expect(mocks.chatMounts).toBe(1);
    expect(mocks.close).not.toHaveBeenCalled();
  });

  it("shows the terminal count with tabular figures in the segment", async () => {
    await layout(390);
    expect(container.querySelector("[data-testid=thread-lens-count]")?.textContent).toBe("1");
  });
});

describe("foldable (>= 769pt)", () => {
  it("puts an open terminal beside the chat; unfolding and folding keep both views mounted", async () => {
    await layout(390);
    await act(() => segment("terminal").click());
    await layout(1000);
    expect(chatPane()?.getAttribute("data-display")).toBe("flex");
    expect(chatPane()?.getAttribute("data-width")).toBe("500");
    expect(mocks.visible.get("t1")).toBe(true);
    await layout(390);
    expect(chatPane()?.getAttribute("data-display")).toBe("none");
    expect(mocks.terminalMounts.get("t1")).toBe(1);
    expect(mocks.terminalUnmounts.get("t1") ?? 0).toBe(0);
    expect(mocks.chatMounts).toBe(1);
  });

  it("snaps the split to the hinge", async () => {
    mocks.hinge = { x: 438, width: 8 };
    await act(() => root.render(<Harness />));
    await act(() => segment("terminal").click());
    await layout(884);
    expect(chatPane()?.getAttribute("data-width")).toBe("438");
    expect(container.querySelector("[data-left=\"446\"]")).not.toBeNull();
  });
});
