// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat2/contracts";

type AlertButton = { text: string; style?: string; onPress?: () => void };
type JoinResult = { ok: true } | { ok: false; code: string; message: string };
const mock = vi.hoisted(() => ({
  alerts: [] as Array<{ title: string; buttons: AlertButton[] }>,
  summary: { readOnly: false, tombstoned: false } as { readOnly: boolean; tombstoned: boolean },
  joinThread: null as unknown as (threadId: string) => Promise<JoinResult>,
  retry: () => {},
}));
vi.mock("./useMobileBoard", () => ({
  useMobileBoardPeek: () => ({
    status: "ready",
    summary: mock.summary,
    plan: { goal: { title: "Ship", line: "" }, outcomes: [] },
    members: [],
    retry: mock.retry,
    joinThread: (threadId: string) => mock.joinThread(threadId),
  }),
}));
vi.mock("../../state/entities", () => ({ useQuietThreadShells: () => [] }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, options?: Record<string, unknown>) =>
    text.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? "")),
}));
vi.mock("react-native", () => ({
  Alert: {
    alert: (title: string, _message: unknown, buttons: AlertButton[]) => mock.alerts.push({ title, buttons }),
  },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children, onPress, disabled }: { children?: ReactNode; onPress?: () => void; disabled?: boolean }) => (
    <button type="button" disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
}));
import { MobileBoardHandoff } from "./MobileBoardHandoff";

function mount() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = () => act(() =>
    root.render(
      <MobileBoardHandoff
        environmentId={EnvironmentId.make("env")}
        boardThreadId={ThreadId.make("owner")}
        boardTitle="Release"
        threadId={ThreadId.make("worker")}
        canOperate
        onBack={() => {}}
        onOpenThread={() => {}}
      />,
    ),
  );
  render();
  const joinButton = () =>
    Array.from(container.querySelectorAll("button")).find((item) => item.textContent === "Join board");
  return { container, joinButton, rerender: render, unmount: () => act(() => root.unmount()) };
}
const choose = async (alert: { buttons: AlertButton[] } | undefined, text: string) => {
  const button = alert?.buttons.find((item) => item.text === text);
  if (!button) throw new Error(`Missing alert button ${text}`);
  await act(async () => button.onPress?.());
};

afterEach(() => {
  mock.alerts = [];
  mock.summary = { readOnly: false, tombstoned: false };
  vi.unstubAllGlobals();
});

describe("MobileBoardHandoff join", () => {
  it("asks before joining and offers an explicit cancel that does not join", async () => {
    const joinThread = vi.fn(async (_threadId: string): Promise<JoinResult> => ({ ok: true }));
    mock.joinThread = joinThread;
    const view = mount();
    await act(async () => view.joinButton()!.click());
    expect(mock.alerts[0]?.title).toBe("Join the board for Release?");
    expect(mock.alerts[0]?.buttons.find((button) => button.style === "cancel")?.text).toBe("Cancel");
    await choose(mock.alerts[0], "Cancel");
    expect(joinThread).not.toHaveBeenCalled();
    await choose(mock.alerts[0], "Join board");
    expect(joinThread).toHaveBeenCalledExactlyOnceWith("worker");
    view.unmount();
  });

  it("retries with the board's current state: no join once it became read-only", async () => {
    const joinThread = vi.fn(async (_threadId: string): Promise<JoinResult> => ({ ok: false, code: "unavailable", message: "Board is unavailable." }));
    mock.joinThread = joinThread;
    const view = mount();
    await act(async () => view.joinButton()!.click());
    await choose(mock.alerts[0], "Join board");
    expect(view.container.textContent).toContain("Board is unavailable.");
    mock.summary = { readOnly: true, tombstoned: false };
    view.rerender();
    expect(Array.from(view.container.querySelectorAll("button")).some((item) => item.textContent === "Try again")).toBe(false);
    expect(joinThread).toHaveBeenCalledOnce();
    view.unmount();
  });

  it("offers no join on a read-only or closed board", () => {
    for (const summary of [
      { readOnly: true, tombstoned: false },
      { readOnly: false, tombstoned: true },
    ]) {
      mock.summary = summary;
      mock.joinThread = vi.fn();
      const view = mount();
      expect(view.joinButton()).toBeUndefined();
      expect(view.container.textContent).toContain("This board is read-only.");
      view.unmount();
    }
  });

  it("joins once while a join is pending and retries the join itself after a failure", async () => {
    const answers: Array<(result: JoinResult) => void> = [];
    const joinThread = vi.fn((_threadId: string) => new Promise<JoinResult>((resolve) => answers.push(resolve)));
    const retry = vi.fn();
    mock.joinThread = joinThread;
    mock.retry = retry;
    const view = mount();
    await act(async () => view.joinButton()!.click());
    await choose(mock.alerts[0], "Join board");
    await choose(mock.alerts[0], "Join board");
    expect(joinThread).toHaveBeenCalledOnce();
    expect(view.joinButton()?.disabled).toBe(true);
    await act(async () => answers[0]!({ ok: false, code: "unavailable", message: "Board is unavailable." }));
    expect(view.container.textContent).toContain("Board is unavailable.");
    const tryAgain = Array.from(view.container.querySelectorAll("button")).find((item) => item.textContent === "Try again");
    await act(async () => tryAgain!.click());
    expect(joinThread).toHaveBeenCalledTimes(2);
    expect(retry).not.toHaveBeenCalled();
    await act(async () => answers[1]!({ ok: true }));
    expect(view.container.textContent).not.toContain("Board is unavailable.");
    view.unmount();
  });
});
