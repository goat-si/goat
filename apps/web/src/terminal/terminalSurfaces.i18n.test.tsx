// @vitest-environment jsdom
// The terminal drawer in the interface language. The move and TUI buttons join the drawer's action group, which they
// must find in every language.
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { act, createElement, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import ThreadTerminalDrawer from "../components/ThreadTerminalDrawer";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { terminalDisplayLabel } from "./terminalLabels";
import { TerminalMoveAction } from "./terminalMove";
import { TuiHandoffAction } from "./tuiHandoff";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("~/terminal/ghostty/surface", () => ({ GhosttyTerminalSurface: { create: () => new Promise(() => undefined) } }));
vi.mock("../host/HostProvider.tsx", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useClient: () => ({}),
  useHostSelector: (select: (snapshot: unknown) => unknown) => select({ connection: "closed", state: { cards: {} } }),
  useCardsSelector: (select: (snapshot: unknown) => unknown) => select({ connection: "closed", state: { cards: {} } }),
}));

const threadId = ThreadId.make("t1");
const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadId);

function Drawer({ ids }: { readonly ids: string[] }) {
  const [host, setHost] = useState<HTMLElement | null>(null);
  return createElement("div", { ref: setHost },
    createElement(ThreadTerminalDrawer, {
      threadRef, threadId, cwd: "/w", height: 300, terminalIds: ids, activeTerminalId: ids[0] ?? "",
      terminalGroups: ids.length > 0 ? [{ id: "g", terminalIds: ids }] : [], activeTerminalGroupId: "g",
      onSplitTerminal: () => undefined, onSplitTerminalVertical: () => undefined, onNewTerminal: () => undefined, onActiveTerminalChange: () => undefined,
      onCloseTerminal: () => undefined, onHeightChange: () => undefined, keybindings: [], closeShortcutLabel: "⌘W", newShortcutLabel: "⌘N",
    }),
    createElement(TerminalMoveAction, { root: host, sidebar: ids.length > 1, to: "panel", onMove: () => undefined }),
    createElement(TuiHandoffAction, { root: host, sidebar: ids.length > 1, threadId }),
  );
}

let root: Root | null = null;
function mount(node: ReactElement): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root?.render(createElement(AppAtomRegistryProvider, null, node)));
  return host;
}
const names = (host: HTMLElement) => [...host.querySelectorAll("[aria-label]")].map((node) => node.getAttribute("aria-label"));

beforeAll(() => loadWebLocale("ko"));
beforeEach(() => setWebLocaleForTest("ko"));
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

it("shows the empty drawer in Korean", () => {
  const host = mount(createElement(Drawer, { ids: [] }));
  expect(host.textContent).toContain("이 스레드에는 아직 터미널 세션이 없어요.");
  expect(host.textContent).toContain("새 터미널 (⌘N)");
});

it("keeps the move and TUI buttons in the action group in Korean", () => {
  const host = mount(createElement(Drawer, { ids: ["term-1"] }));
  const group = host.querySelector("[data-drawer-action-anchor]")?.parentElement as HTMLElement;
  expect(names(group)).toEqual(expect.arrayContaining([
    "터미널 좌우로 분할", "터미널 위아래로 분할", "새 터미널 (⌘N)", "터미널 닫기 (⌘W)", "터미널을 오른쪽 패널로 이동", "터미널 UI에서 세션 열기",
  ]));
  expect(host.querySelector("[data-tui-handoff]")?.getAttribute("aria-description")).toBe("GOAT 호스트에 연결되지 않았어요");
});

it("names split terminals and their close buttons in Korean", () => {
  const host = mount(createElement(Drawer, { ids: ["term-1", "term-2"] }));
  expect(host.textContent).toContain("나란히");
  expect(host.textContent).toContain("터미널 1");
  expect(names(host)).toEqual(expect.arrayContaining(["터미널 1 닫기 (⌘W)", "터미널 2 닫기", "터미널을 오른쪽 패널로 이동"]));
  expect(host.querySelectorAll("[data-drawer-action-anchor]")).toHaveLength(1);
});

it("translates only the default terminal names", () => {
  expect(terminalDisplayLabel("Terminal 12", webT)).toBe("터미널 12");
  expect(terminalDisplayLabel("Terminal", webT)).toBe("터미널");
  expect(terminalDisplayLabel("Terminal logs", webT)).toBe("Terminal logs");
});
