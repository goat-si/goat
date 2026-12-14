import type { PullRequestDetail } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  error: null as string | null,
  refresh: vi.fn(),
  write: vi.fn(),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => true,
  useAtomRefresh: () => state.refresh,
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: { files: [{ path: "a", state: "viewed" }] },
    error: state.error,
  }),
}));
vi.mock("../../state/pull-requests", () => ({
  composerPullRequests: { filesViewed: () => null, setFilesViewed: { permissionAtom: () => null } },
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => state.write }));
vi.mock("./usePullRequestConnected", () => ({ usePullRequestConnected: () => true }));
vi.mock("./usePullRequestDiff", () => ({
  pullRequestTarget: () => ({ environmentId: "env", input: {} }),
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  squashAtomCommandFailure: (result: { error: Error }) => result.error,
}));
import { usePullRequestFilesViewed } from "./usePullRequestFilesViewed";

it("removes stale checkmarks, toggles and the Files error only for unsupported viewed methods", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  function Files() {
    const viewed = usePullRequestFilesViewed(
      { environmentId: "env", projectId: "p", repository: "a/b", number: 1 },
      { capabilities: { viewedFiles: "host" } } as PullRequestDetail,
    );
    return (
      <button disabled={!viewed.canToggle} onClick={() => void viewed.toggle("a")}>
        {viewed.isViewed("a") ? "checked" : null}
        {viewed.error}
      </button>
    );
  }
  try {
    state.error =
      'SocketReadError: Method "pullRequests.filesViewed" is not supported by this host';
    await act(() => root.render(<Files />));
    expect(container.textContent).toBe("");
    expect(container.querySelector("button")?.disabled).toBe(true);
    state.error = "Could not reach the forge";
    await act(() => root.render(<Files />));
    expect(container.textContent).toContain(state.error);
    state.error = null;
    await act(() => root.render(<Files />));
    state.write.mockResolvedValue({
      _tag: "Failure",
      error: new Error('Method "pullRequests.setFilesViewed" is not supported by this host'),
    });
    await act(async () => container.querySelector("button")?.click());
    expect(state.write).toHaveBeenCalledOnce();
    expect(container.querySelector("button")?.disabled).toBe(true);
    expect(container.textContent).toBe("");
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
