import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ select: vi.fn(), preferred: undefined as string | undefined }));
vi.mock("react-native", () => ({
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigationState: (select: (state: object) => unknown) =>
    select({ index: 0, routes: [{ name: "Home" }] }),
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: (preferred?: string) => {
    state.preferred = preferred;
    return state.select;
  },
}));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotModeWithOfflineSummary: () => ({ known: true, mode: "bot", setMode: vi.fn() }),
}));
vi.mock("./MobileBotRosterView", () => ({ MobileHomeSegments: () => <div>Bots | Threads</div> }));
vi.mock("./MobileBotRosterPanel", () => ({
  MobileBotRoster: (props: { onOpenBot: (bot: object) => void }) => (
    <div>
      <button onClick={() => props.onOpenBot({ kind: "main", profile: null })}>GOAT Bot</button>
      <button onClick={() => props.onOpenBot({ kind: "member", profile: { botId: "research", sessionThreadId: "thr-1", environmentId: "env-1" } })}>
        Research
      </button>
      <button onClick={() => props.onOpenBot({ kind: "member", profile: { botId: "pending-bot", environmentId: "env-1" } })}>
        Pending
      </button>
    </div>
  ),
}));
import { MobileBotList } from "./MobileBotList";

it("opens the main bot and members (forwarding rosterEnvironmentId when sessionThreadId is absent) with GoatBot route preload", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  state.select.mockClear();
  state.preferred = undefined;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<MobileBotList />));
    expect(state.preferred).toBe("GoatBot");
    expect(container.textContent).toContain("GOAT Bot");
    for (const button of container.querySelectorAll("button")) await act(async () => button.click());
    expect(state.select.mock.calls).toEqual([
      [{ name: "GoatBot", params: {} }],
      [{ name: "GoatBot", params: { botId: "research" } }],
      [{ name: "GoatBot", params: { botId: "pending-bot", rosterEnvironmentId: "env-1" } }],
    ]);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
