import "./goatBotScreenTestHarness";
import { expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ input: null as null | { runtimeMode: string | null; onUpdateRuntimeMode: (mode: "auto") => void }, send: vi.fn(async () => ({ _tag: "Success" })) }));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: (input: NonNullable<typeof state.input>) => { state.input = input; return undefined; } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => state.send }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));

import { GoatBotScreen } from "./GoatBotScreen";
import { render, screenSession, setupComposer } from "./goatBotScreenTestHarness";

it("changes the displayed bot session's runtime mode", async () => {
  setupComposer();
  screenSession.environmentId = "env";
  screenSession.threadId = "bot-thread";
  screenSession.chatShell = { runtimeMode: "full-access" };
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(state.input?.runtimeMode).toBe("full-access");
    state.input?.onUpdateRuntimeMode("auto");
    expect(state.send).toHaveBeenCalledWith(expect.objectContaining({
      environmentId: "env", input: expect.objectContaining({ threadId: "bot-thread", runtimeMode: "auto" }),
    }));
  } finally {
    await view.unmount();
  }
});
