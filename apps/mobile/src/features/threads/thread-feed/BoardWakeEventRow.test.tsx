// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat2/contracts";

vi.mock("../../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("expo-haptics", () => ({ selectionAsync: async () => {} }));
vi.mock("../../../i18n/safeGT", () => ({ useSafeGT: () => (value: string) => value }));
vi.mock("../work-log-layout", () => ({
  WorkLogIconSlot: ({ children }: { children?: ReactNode }) => <i>{children}</i>,
  WorkLogLabel: ({ children }: { children?: ReactNode }) => <b>{children}</b>,
  WorkLogPressable: (props: {
    children: ReactNode;
    accessibilityLabel?: string;
    accessibilityRole?: string;
    disabled?: boolean;
    onPress: () => void;
  }) => (
    <button aria-label={props.accessibilityLabel} data-role={props.accessibilityRole} disabled={props.disabled} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("react-native", () => ({ View: ({ children }: { children?: ReactNode }) => <div>{children}</div> }));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
import { BoardWakeEventRow } from "./BoardWakeEventRow";
import { publishBoardEntry } from "../../../lib/threadBoardEntry";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("BoardWakeEventRow", () => {
  const own = "[board wake] Board brd_thread has event ev_1 for you. Read it with board.read.";
  const joined = "[board wake] Your board.wait on board brd_owner has a matching event after seq 4. Read it with board.read.";
  it.each([
    [own, true],
    [joined, false],
  ])("is one quiet line that opens only this thread's own Board (%s)", (text, opens) => {
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() =>
      root.render(
        <BoardWakeEventRow
          environmentId={EnvironmentId.make("env")}
          threadId={ThreadId.make("thread")}
          text={text}
          timestampLabel="9:41 AM"
          iconSubtleColor="#888"
        />,
      ),
    );
    const button = container.querySelector("button")!;
    expect(button.textContent).toBe("Board update9:41 AM");
    expect(button.disabled).toBe(true);
    expect(button.dataset.role).toBe("text");
    const open = vi.fn();
    let unpublish = () => {};
    act(() => {
      unpublish = publishBoardEntry("env:thread", { boardId: "brd_thread", needsYou: 0, active: 1, open });
    });
    expect(button.disabled).toBe(!opens);
    expect(button.getAttribute("aria-label")).toBe(opens ? "Open board" : "Board update");
    act(() => button.click());
    expect(open).toHaveBeenCalledTimes(opens ? 1 : 0);
    act(() => unpublish());
    act(() => root.unmount());
  });
});
