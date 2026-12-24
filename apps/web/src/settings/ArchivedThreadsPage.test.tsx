// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ProjectCardPager } from "@goat2/client";
import type { ProjectCardRequest } from "@goat2/contracts-rs";
import type { ThreadCard, ThreadDeleteReceipt } from "../host/wire.ts";
import { ArchivedThreadsMain } from "./ArchivedThreadsPage.tsx";
import { threadKey } from "../host/threadIdentity.ts";

const mocked = vi.hoisted(() => {
  const command = vi.fn();
  const softDeleteReceipts = vi.fn((): boolean | null => true);
  return {
    command,
    softDeleteReceipts,
    client: { command, softDeleteReceipts, projectPages: undefined as unknown },
    toastAdd: vi.fn(() => "toast-1"),
    toastClose: vi.fn(),
    cards: {} as Record<string, ThreadCard>,
    connection: "open" as "open" | "closed" | "connecting" | undefined,
    projects: [] as Array<{ id: string; title: string }>,
  };
});

vi.mock("../host/HostProvider.tsx", () => ({
  useClient: () => mocked.client,
  useHostSelector: (selector: (s: { connection?: "open" | "closed" | "connecting"; state: { cards: Record<string, ThreadCard> } }) => unknown) =>
    selector({ connection: mocked.connection, state: { cards: mocked.cards } }),
}));

vi.mock("../host/useHostProjects.ts", () => ({
  useHostProjects: () => ({ projects: mocked.projects, unavailable: null }),
}));

vi.mock("../components/ui/toast.tsx", () => ({
  toastManager: {
    add: mocked.toastAdd,
    close: mocked.toastClose,
  },
  stackedThreadToast: (input: unknown) => input,
}));

function makeArchivedCard(id: string, title: string, archivedAt: string): ThreadCard {
  return {
    id,
    kind: "user",
    title,
    projectId: "p1",
    archivedAt,
    engine: { cwd: "/workspace/app" },
  } as unknown as ThreadCard;
}

function makeReceipt(overrides: Partial<ThreadDeleteReceipt> = {}): ThreadDeleteReceipt {
  return {
    receiptId: "del_1",
    threadId: "t-del-1",
    title: "Recoverable thread",
    projectId: "p1",
    deletedAt: "2026-12-03T06:00:00Z",
    expiresAt: new Date(Date.now() + 5 * 24 * 60 * 60 * 1000).toISOString(),
    ...overrides,
  };
}

function mountPage(props?: { readonly onDeleted?: (threadId: string) => void }) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(<ArchivedThreadsMain {...props} />);
  });
  return {
    container,
    unmount: () => {
      act(() => {
        root.unmount();
      });
      container.remove();
    },
  };
}

beforeEach(() => {
  mocked.command.mockReset();
  mocked.toastAdd.mockClear();
  mocked.toastClose.mockClear();
  mocked.command.mockImplementation(async (body: { type: string }) => {
    if (body.type === "list_delete_receipts") {
      return { ok: true, value: { deleteReceipts: [] } };
    }
    return { ok: true, value: {} };
  });
  mocked.projects = [{ id: "p1", title: "GOAT Web" }];
  mocked.connection = "open";
  mocked.client.projectPages = undefined;
  mocked.cards = {
    "t-1": makeArchivedCard("t-1", "Old refactor thread", "2026-11-30T03:00:00Z"),
    "t-2": makeArchivedCard("t-2", "Legacy build fix", "2026-11-30T01:00:00Z"),
  };
});

afterEach(() => {
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ArchivedThreadsMain on a host that pages archived threads", () => {
  it("reads the newest page when it opens, then more, and retries a page that failed", async () => {
    // The archived side chat of a live thread is listed here, but no page counts it.
    mocked.cards = { "t-side": { ...makeArchivedCard("t-side", "Side chat", "2026-11-01T00:00:00Z"), sideChatOf: "t-live" } };
    const requests: ProjectCardRequest[] = [];
    let fail = false;
    const pager = new ProjectCardPager(async (request) => {
      requests.push(request);
      if (fail) throw new Error("busy");
      const first = requests.length === 1;
      return {
        cards: [first ? makeArchivedCard("t-new", "Newest", "2026-12-02T00:00:00Z") : makeArchivedCard("t-old", "Oldest", "2026-12-01T00:00:00Z")],
        pages: [{ projectId: null, archived: true, totalCount: 2, remaining: first ? 1 : 0, before: first ? "next" : null }],
      };
    }, (cards) => { mocked.cards = { ...mocked.cards, ...Object.fromEntries(cards.map((card) => [card.id, card])) }; });
    pager.replace([{ projectId: null, archived: true, totalCount: 2, remaining: 2, before: null }]);
    pager.archived.setSupport(true);
    mocked.client.projectPages = pager;
    const { container, unmount } = mountPage();
    const more = () => container.querySelector<HTMLButtonElement>("[data-archived-more]");
    // It says that it is loading, never that there are no archived threads.
    expect(container.querySelector("[data-archived-empty]")).toBeNull();
    expect(more()?.disabled).toBe(true);
    await act(async () => { await Promise.resolve(); });
    expect(requests).toEqual([{ kind: "archived", limit: 50, sort: "archived_at" }]);
    expect(container.textContent).toContain("Newest");
    expect(container.textContent).not.toContain("Oldest");
    expect(more()?.textContent).toBe("Show 1 more");
    fail = true;
    await act(async () => { more()?.click(); });
    expect(more()?.textContent).toBe("Retry");
    fail = false;
    await act(async () => { more()?.click(); });
    expect(container.textContent).toContain("Oldest");
    expect(more()).toBeNull();
    unmount();
  });
});

describe("ArchivedThreadsMain delete wording", () => {
  it("says Delete permanently only when this host deletes for good, and never for another machine's row", async () => {
    const remote = { ...makeArchivedCard("t-remote", "Remote thread", "2026-11-30T05:00:00Z"), machine: { nodeId: "studio-node", name: "Studio" } } as ThreadCard;
    mocked.cards = { ...mocked.cards, [threadKey("t-remote", remote.machine)]: remote };
    const label = (softDeleteReceipts: boolean | null, title: string) => {
      mocked.softDeleteReceipts.mockReturnValue(softDeleteReceipts);
      const view = mountPage();
      const open = view.container.querySelector<HTMLButtonElement>(`button[aria-label="Delete ${title}"]`);
      act(() => open?.click());
      const text = view.container.querySelector<HTMLButtonElement>(`button[aria-label="Confirm delete ${title}"]`)?.textContent;
      view.unmount();
      return text;
    };
    expect(label(false, "Old refactor thread")).toBe("Delete permanently");
    expect(label(true, "Old refactor thread")).toBe("Delete");
    expect(label(null, "Old refactor thread")).toBe("Delete");
    expect(label(false, "Remote thread")).toBe("Delete");
  });
});

describe("ArchivedThreadsMain rows of another machine", () => {
  it("deletes and unarchives the row's own thread when a local and a remote thread share an id", async () => {
    const machine = { nodeId: "studio-node", name: "Studio" };
    const local = makeArchivedCard("t-same", "Local twin", "2026-11-30T03:00:00Z");
    const remote = { ...makeArchivedCard("t-same", "Remote twin", "2026-11-30T04:00:00Z"), machine } as ThreadCard;
    mocked.cards = { "t-same": local, [threadKey("t-same", machine)]: remote };
    const deleted: string[] = [];
    const view = mountPage({ onDeleted: (key) => deleted.push(key) });
    await act(async () => {
      await Promise.resolve();
    });
    const click = (label: string) => {
      const button = view.container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
      expect(button, label).not.toBeNull();
      act(() => button?.click());
    };
    // Only the remote row asks for confirmation; the local twin keeps its plain Delete button.
    click("Delete Remote twin");
    expect(view.container.querySelector('button[aria-label="Confirm delete Local twin"]')).toBeNull();
    click("Confirm delete Remote twin");
    await act(async () => {
      await Promise.resolve();
    });
    click("Unarchive Local twin");
    const sent = mocked.command.mock.calls.map(([body]) => body as { type: string }).filter((b) => b.type !== "list_delete_receipts");
    expect(sent).toEqual([
      { type: "delete_thread", threadId: "t-same", machine },
      { type: "archive_thread", threadId: "t-same", archived: false },
    ]);
    expect(deleted).toEqual([threadKey("t-same", machine)]);
    view.unmount();
  });
});

describe("ArchivedThreadsMain delete & unarchive actions", () => {
  it("requires inline confirmation before sending delete_thread and supports Cancel", async () => {
    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });
    const deleteBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Delete Old refactor thread"]');
    expect(deleteBtn).not.toBeNull();

    act(() => {
      deleteBtn?.click();
    });
    expect(mocked.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "delete_thread" }));

    const confirmBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Confirm delete Old refactor thread"]');
    const cancelBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Cancel delete Old refactor thread"]');
    expect(confirmBtn).not.toBeNull();
    expect(cancelBtn).not.toBeNull();

    act(() => {
      cancelBtn?.click();
    });
    expect(mocked.command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "delete_thread" }));
    expect(view.container.querySelector('button[aria-label="Confirm delete Old refactor thread"]')).toBeNull();
    expect(view.container.querySelector('button[aria-label="Delete Old refactor thread"]')).not.toBeNull();

    view.unmount();
  });

  it("sends delete_thread on Confirm delete, invokes onDeleted, shows Undo toast, and clears confirmation on success", async () => {
    const receipt = makeReceipt({ receiptId: "del_t1", threadId: "t-1", title: "Old refactor thread" });
    mocked.command.mockImplementation(async (body: { type: string }) => {
      if (body.type === "delete_thread") return { ok: true, value: { threadId: "t-1", deleteReceipt: receipt } };
      if (body.type === "list_delete_receipts") return { ok: true, value: { deleteReceipts: [] } };
      return { ok: true, value: {} };
    });
    const onDeleted = vi.fn();
    const view = mountPage({ onDeleted });

    const deleteBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Delete Old refactor thread"]');
    act(() => {
      deleteBtn?.click();
    });

    const confirmBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Confirm delete Old refactor thread"]');
    await act(async () => {
      confirmBtn?.click();
      await Promise.resolve();
    });

    expect(mocked.command).toHaveBeenCalledWith({ type: "delete_thread", threadId: "t-1" });
    expect(onDeleted).toHaveBeenCalledWith("t-1");
    expect(mocked.toastAdd).toHaveBeenCalledWith(
      expect.objectContaining({
        title: "Deleted Old refactor thread",
        timeout: 5000,
      }),
    );
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    expect(view.container.querySelector('button[aria-label="Confirm delete Old refactor thread"]')).toBeNull();

    view.unmount();
  });

  it("keeps the first row disabled while a second delete is started concurrently", async () => {
    let resolveFirst!: (v: { ok: boolean }) => void;
    let resolveSecond!: (v: { ok: boolean }) => void;
    let deleteCall = 0;
    mocked.command.mockImplementation((body: { type: string }) => {
      if (body.type === "list_delete_receipts") {
        return Promise.resolve({ ok: true, value: { deleteReceipts: [] } });
      }
      deleteCall += 1;
      return new Promise((r) => {
        if (deleteCall === 1) resolveFirst = r;
        else resolveSecond = r;
      });
    });

    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });

    act(() => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Delete Old refactor thread"]')?.click();
    });
    act(() => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Confirm delete Old refactor thread"]')?.click();
    });
    act(() => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Delete Legacy build fix"]')?.click();
    });
    act(() => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Confirm delete Legacy build fix"]')?.click();
    });

    expect(view.container.querySelector<HTMLButtonElement>('button[aria-label="Unarchive Old refactor thread"]')?.disabled).toBe(true);
    expect(view.container.querySelector<HTMLButtonElement>('button[aria-label="Unarchive Legacy build fix"]')?.disabled).toBe(true);

    await act(async () => {
      resolveFirst({ ok: true });
      resolveSecond({ ok: true });
      await Promise.resolve();
    });

    expect(view.container.querySelector<HTMLButtonElement>('button[aria-label="Unarchive Old refactor thread"]')?.disabled).toBe(false);
    expect(view.container.querySelector<HTMLButtonElement>('button[aria-label="Unarchive Legacy build fix"]')?.disabled).toBe(false);
    view.unmount();
  });

  it("shows an error alert banner when delete_thread fails", async () => {
    mocked.command.mockImplementation(async (body: { type: string }) => {
      if (body.type === "list_delete_receipts") return { ok: true, value: { deleteReceipts: [] } };
      return { ok: false, error: { message: "Host refused delete" } };
    });
    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });

    const deleteBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Delete Old refactor thread"]');
    act(() => {
      deleteBtn?.click();
    });

    const confirmBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Confirm delete Old refactor thread"]');
    await act(async () => {
      confirmBtn?.click();
      await Promise.resolve();
    });

    const alert = view.container.querySelector('[role="alert"]');
    expect(alert?.textContent).toBe("Failed to delete thread: Host refused delete");

    view.unmount();
  });

  it("sends archive_thread { archived: false } when clicking Unarchive", async () => {
    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });

    const unarchiveBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Unarchive Legacy build fix"]');
    expect(unarchiveBtn).not.toBeNull();

    await act(async () => {
      unarchiveBtn?.click();
      await Promise.resolve();
    });

    expect(mocked.command).toHaveBeenCalledWith({ type: "archive_thread", threadId: "t-2", archived: false });
    view.unmount();
  });
});

describe("ArchivedThreadsMain Recently deleted restore list", () => {
  it("loads soft-delete receipts on mount, shows days left and project title, and restores by receiptId", async () => {
    const receipt = makeReceipt({ receiptId: "del_restore_1", threadId: "t-gone", title: "Deleted feature" });
    let activeReceipts: ThreadDeleteReceipt[] = [receipt];
    mocked.command.mockImplementation(async (body: { type: string; receiptId?: string }) => {
      if (body.type === "list_delete_receipts") {
        return { ok: true, value: { deleteReceipts: [...activeReceipts] } };
      }
      if (body.type === "restore_deleted_thread") {
        activeReceipts = activeReceipts.filter((r) => r.receiptId !== body.receiptId);
        return { ok: true, value: { threadId: "t-gone" } };
      }
      return { ok: true, value: {} };
    });

    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });

    expect(mocked.command).toHaveBeenCalledWith({ type: "list_delete_receipts" });
    expect(view.container.querySelector('[data-soft-deleted-item="del_restore_1"]')?.textContent).toContain("Deleted feature");
    expect(view.container.querySelector('[data-soft-deleted-retention="del_restore_1"]')?.textContent).toContain("GOAT Web");
    expect(view.container.querySelector('[data-soft-deleted-retention="del_restore_1"]')?.textContent).toContain("days left");

    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="del_restore_1"]')?.click();
      await Promise.resolve();
    });

    expect(mocked.command).toHaveBeenCalledWith({
      type: "restore_deleted_thread",
      receiptId: "del_restore_1",
    });
    expect(view.container.querySelector('[data-soft-deleted-item="del_restore_1"]')).toBeNull();
    view.unmount();
  });

  it("permanently removes a receipt via purge_delete_receipt after inline confirmation", async () => {
    const receipt = makeReceipt({ receiptId: "del_purge_1", threadId: "t-purge", title: "Throwaway thread" });
    let activeReceipts: ThreadDeleteReceipt[] = [receipt];
    mocked.command.mockImplementation(async (body: { type: string; receiptId?: string }) => {
      if (body.type === "list_delete_receipts") {
        return { ok: true, value: { deleteReceipts: [...activeReceipts] } };
      }
      if (body.type === "purge_delete_receipt") {
        activeReceipts = activeReceipts.filter((r) => r.receiptId !== body.receiptId);
        return { ok: true, value: { purgedDeleteReceiptId: body.receiptId } };
      }
      return { ok: true, value: {} };
    });

    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });

    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="del_purge_1"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-soft-deleted-confirm-delete="del_purge_1"]')?.click();
      await Promise.resolve();
    });

    expect(mocked.command).toHaveBeenCalledWith({
      type: "purge_delete_receipt",
      receiptId: "del_purge_1",
    });
    expect(view.container.querySelector('[data-soft-deleted-item="del_purge_1"]')).toBeNull();
    view.unmount();
  });

  it("ignores stale overlapping list_delete_receipts responses so a restored row is never reintroduced", async () => {
    const receipt = makeReceipt({ receiptId: "del_race_1", threadId: "t-race", title: "Race thread" });
    let resolveStaleList!: (value: { ok: true; value: { deleteReceipts: ThreadDeleteReceipt[] } }) => void;
    let listCalls = 0;
    mocked.command.mockImplementation((body: { type: string; receiptId?: string }) => {
      if (body.type === "list_delete_receipts") {
        listCalls += 1;
        if (listCalls === 1) {
          return Promise.resolve({ ok: true, value: { deleteReceipts: [receipt] } });
        }
        if (listCalls === 2) {
          return new Promise((resolve) => {
            resolveStaleList = resolve;
          });
        }
        return Promise.resolve({ ok: true, value: { deleteReceipts: [] } });
      }
      if (body.type === "restore_deleted_thread") {
        return Promise.resolve({ ok: true, value: { threadId: "t-race" } });
      }
      return Promise.resolve({ ok: true, value: {} });
    });

    const view = mountPage();
    await act(async () => {
      await Promise.resolve();
    });
    expect(view.container.querySelector('[data-soft-deleted-item="del_race_1"]')).not.toBeNull();

    // Trigger an overlapping refresh (call #2) that hangs while user restores the row.
    const { notifyDeleteReceiptsChanged } = await import("../surfaces.ts");
    act(() => {
      notifyDeleteReceiptsChanged();
    });

    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="del_race_1"]')?.click();
      await Promise.resolve();
    });
    expect(view.container.querySelector('[data-soft-deleted-item="del_race_1"]')).toBeNull();

    // Now the stale call #2 resolves with the old list containing del_race_1: it MUST be ignored.
    await act(async () => {
      resolveStaleList({ ok: true, value: { deleteReceipts: [receipt] } });
      await Promise.resolve();
    });
    expect(view.container.querySelector('[data-soft-deleted-item="del_race_1"]')).toBeNull();
    view.unmount();
  });

  it("clears the deleted-threads loading state instead of spinning forever when offline", () => {
    mocked.connection = "closed";
    const view = mountPage();
    expect(view.container.querySelector("[data-soft-deleted-loading]")).toBeNull();
    expect(view.container.querySelector("[data-soft-deleted-error]")).not.toBeNull();
    view.unmount();
  });
});
