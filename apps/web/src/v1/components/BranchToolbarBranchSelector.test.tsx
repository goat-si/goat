// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { ThreadId } from "@goat/contracts";
import { HostClient } from "../../host/client";
import { HostProvider } from "../../host/HostProvider";
import { memoryStorage } from "../../host/outbox";
import { OfflineTransport } from "../../host/transport";
import { V1Boundary } from "../seam/V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../seam/goat2/environment";
import { __resetNewThreadDraftForTests, GOAT2_NEW_THREAD_DRAFT_ID, setGoat2HostProjects, setNewThreadWorkspace, readNewThreadDraft } from "../seam/goat2/newThreadDraft";
import { BranchToolbarBranchSelector } from "./BranchToolbarBranchSelector";

const commands = vi.hoisted(() => vi.fn(async () => ({ _tag: "Success", value: { refName: "feature" } })));
vi.mock("../state/use-atom-command", () => ({ useAtomCommand: () => commands }));
vi.mock("../state/queries", () => ({ usePaginatedBranches: () => ({
  refs: [{ name: "feature", current: false, isDefault: false, isRemote: false, worktreePath: null }],
  data: { nextCursor: null, totalCount: 1 }, isPending: false, isFetchingNextPage: false, refresh: vi.fn(), loadNext: vi.fn(),
}) }));
vi.mock("./BranchPicker", () => ({
  BranchPicker: ({ onSelectItem, notice, items, renderItem, onQueryChange }: { onSelectItem: (item: string) => void; notice: string | null; items: string[]; renderItem: (item: string, index: number) => ReactNode; onQueryChange: (query: string) => void }) => <div><span>{notice}</span><button onClick={() => onSelectItem("feature")}>Choose feature</button><button onClick={() => onQueryChange("new-branch")}>Search</button>{items.map(renderItem)}</div>,
  BranchPickerRefItem: () => <span>Read-only branch</span>,
}));

it("selects a new-worktree base without checking out the project even when locked", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  __resetNewThreadDraftForTests();
  setGoat2HostProjects([{ id: "repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-11-01T00:00:00.000Z", updatedAt: "2026-11-01T00:00:00.000Z" }]);
  setNewThreadWorkspace({ envMode: "worktree", worktreePath: null });
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null });
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  try {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary>
      <BranchToolbarBranchSelector environmentId={GOAT2_ENVIRONMENT_ID} threadId={ThreadId.make(GOAT2_NEW_THREAD_DRAFT_ID)} draftId={GOAT2_NEW_THREAD_DRAFT_ID as never} envLocked startFromOrigin={false} onStartFromOriginChange={() => {}} />
    </V1Boundary></HostProvider>));
    commands.mockClear();
    await act(async () => { node.querySelector("button")?.click(); });
    expect(commands).not.toHaveBeenCalled();
    expect(node.textContent).toContain("Start the worktree thread before changing Git.");
    expect(readNewThreadDraft().workspace.branch).toBe("feature");
    expect(node.querySelector('[data-branch-actions-trigger="feature"]')).toBeNull();
    await act(async () => { [...node.querySelectorAll("button")].find((button) => button.textContent === "Search")?.click(); });
    expect(node.textContent).not.toContain("Create new ref");
    expect(commands).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    client.close(); node.remove(); __resetNewThreadDraftForTests();
  }
});
