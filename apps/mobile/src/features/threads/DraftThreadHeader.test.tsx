import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ run: vi.fn(), pull: vi.fn(), controls: null as any }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "action-id" }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({ useAppearancePreferences: () => ({ themeVariables: {} }) }));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: () => ({ data: null }) }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/use-vcs-action-state", () => ({ useVcsActionState: () => ({ currentLabel: null }) }));
vi.mock("../../state/vcs", () => ({ vcsActionManager: { runStackedAction: () => "run" }, vcsEnvironment: { status: () => ({}), pull: "pull" } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: (command: string) => command === "run" ? mocks.run : mocks.pull }));
vi.mock("./ThreadHeader", () => ({ ThreadHeader: (props: any) => { mocks.controls = props.gitControls; return null; } }));
import { DraftThreadHeader } from "./DraftThreadHeader";

it.each(["worktree", "local"] as const)("handles Git writes for a %s draft", async (workspaceMode) => {
  mocks.run.mockReset().mockResolvedValue({ _tag: "Success", value: {} });
  mocks.pull.mockReset();
  const root = createRoot(document.createElement("div"));
  await act(() => root.render(<DraftThreadHeader thread={{ id: "draft", environmentId: "env", branch: "feature" } as any} project={{ id: "project", title: "Project", workspaceRoot: "/repo" } as any} cwd="/repo" {...{ workspaceMode }} />));
  if (workspaceMode === "worktree") {
    expect(mocks.controls.gitWriteDisabledReason).toBe("Start the worktree thread before changing Git");
    await act(async () => { await mocks.controls.onRunAction({ action: "commit" }); await mocks.controls.onPull(); });
    expect(mocks.run).not.toHaveBeenCalled();
    expect(mocks.pull).not.toHaveBeenCalled();
  } else {
    expect(mocks.controls.gitWriteDisabledReason).toBeUndefined();
    await act(async () => { await mocks.controls.onRunAction({ action: "commit" }); });
    expect(mocks.run).toHaveBeenCalledWith(expect.objectContaining({ projectId: "project", cwdOnlyIntent: "local_draft" }));
  }
  await act(() => root.unmount());
});
