// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { HostClient } from "../host/client";
import { HostProvider } from "../host/HostProvider";
import { memoryStorage } from "../host/outbox";
import { OfflineTransport } from "../host/transport";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { __resetNewThreadDraftForTests, GOAT2_NEW_THREAD_DRAFT_ID, setGoat2HostProjects, setNewThreadWorkspace, readNewThreadDraft, newThreadWorkspaceStrategy } from "../newThreadDraft";
import { BranchToolbarBranchSelector } from "./BranchToolbarBranchSelector";
import { useComposerDraftStore } from "../composerDraftStore";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

const commands = vi.hoisted(() => vi.fn(async () => ({ _tag: "Success", value: { refName: "feature" } })));
vi.mock("../state/use-atom-command", () => ({ useAtomCommand: () => commands }));
vi.mock("../state/queries", () => ({ usePaginatedBranches: () => ({
  refs: [{ name: "feature", current: true, isDefault: false, isRemote: false, worktreePath: null }, { name: "main", current: false, isDefault: true, isRemote: false, worktreePath: null }],
  data: { nextCursor: null, totalCount: 2 }, isPending: false, isFetchingNextPage: false, refresh: vi.fn(), loadNext: vi.fn(),
}) }));
vi.mock("./BranchPicker", () => ({
  BranchPicker: ({ onSelectItem, notice, items, renderItem, onQueryChange, value }: { onSelectItem: (item: string) => void; notice: string | null; items: string[]; renderItem: (item: string, index: number) => ReactNode; onQueryChange: (query: string) => void; value: string | null }) => <div><span data-selected-base={value}>{notice}</span><button onClick={() => onSelectItem("feature")}>Choose feature</button><button onClick={() => onQueryChange("new-branch")}>Search</button>{items.map(renderItem)}</div>,
  BranchPickerRefItem: () => <span>Read-only branch</span>,
}));

function DraftObserver() {
  const branch = useComposerDraftStore((store) => store.getDraftSession(GOAT2_NEW_THREAD_DRAFT_ID as never)?.branch);
  return <span data-observed-base={branch} />;
}

it("selects a new-worktree base without checking out the project even when locked", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  __resetNewThreadDraftForTests();
  setGoat2HostProjects([{ id: "repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-11-01T00:00:00.000Z", updatedAt: "2026-11-01T00:00:00.000Z" } as unknown as Parameters<typeof setGoat2HostProjects>[0][number]]);
  setNewThreadWorkspace({ envMode: "worktree", worktreePath: null });
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  try {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary>
      <BranchToolbarBranchSelector environmentId={GOAT2_ENVIRONMENT_ID} threadId={ThreadId.make(GOAT2_NEW_THREAD_DRAFT_ID)} draftId={GOAT2_NEW_THREAD_DRAFT_ID as never} envLocked startFromOrigin={false} onStartFromOriginChange={() => {}} />
      <DraftObserver />
    </V1Boundary></HostProvider>));
    // D39a: the default and a reselected checkout branch must be the value the picker displays and sends.
    expect(node.querySelector("[data-selected-base]")?.getAttribute("data-selected-base")).toBe("main");
    expect(newThreadWorkspaceStrategy()).toMatchObject({ type: "worktree", baseRef: "main" });
    expect(node.querySelector("[data-observed-base]")?.getAttribute("data-observed-base")).toBe("main");
    commands.mockClear();
    await act(async () => { node.querySelector("button")?.click(); });
    expect(commands).not.toHaveBeenCalled();
    expect(node.textContent).toContain("Start the worktree thread before changing Git.");
    expect(readNewThreadDraft().workspace.branch).toBe("feature");
    expect(node.querySelector("[data-selected-base]")?.getAttribute("data-selected-base")).toBe("feature");
    expect(newThreadWorkspaceStrategy()).toMatchObject({ type: "worktree", baseRef: "feature" });
    expect(node.querySelector("[data-observed-base]")?.getAttribute("data-observed-base")).toBe("feature");
    expect(node.querySelector('[data-branch-actions-trigger="feature"]')).toBeNull();
    await act(async () => { [...node.querySelectorAll("button")].find((button) => button.textContent === "Search")?.click(); });
    expect(node.textContent).not.toContain("Create new ref");
    expect(commands).not.toHaveBeenCalled();
    await act(async () => { await loadWebLocale("ko"); setWebLocaleForTest("ko"); });
    expect(node.textContent).toContain("Git을 변경하기 전에 워크트리 스레드를 시작해 주세요.");
  } finally {
    await act(async () => { setWebLocaleForTest(null); root.unmount(); });
    client.close(); node.remove(); __resetNewThreadDraftForTests();
  }
});
