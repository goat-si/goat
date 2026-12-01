// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import { ArchivedThreadsMain } from "./ArchivedThreadsPage.tsx";

const mocked = vi.hoisted(() => ({
  command: vi.fn(),
  cards: {} as Record<string, ThreadCard>,
  projects: [] as Array<{ id: string; title: string }>,
}));

vi.mock("../host/HostProvider.tsx", () => ({
  useClient: () => ({ command: mocked.command }),
  useHostSelector: (selector: (s: { state: { cards: Record<string, ThreadCard> } }) => unknown) =>
    selector({ state: { cards: mocked.cards } }),
}));

vi.mock("../host/useHostProjects.ts", () => ({
  useHostProjects: () => ({ projects: mocked.projects, unavailable: null }),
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
  mocked.projects = [{ id: "p1", title: "GOAT Web" }];
  mocked.cards = {
    "t-1": makeArchivedCard("t-1", "Old refactor thread", "2026-11-30T03:00:00Z"),
    "t-2": makeArchivedCard("t-2", "Legacy build fix", "2026-11-30T01:00:00Z"),
  };
});

afterEach(() => {
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ArchivedThreadsMain delete & unarchive actions", () => {
  it("requires inline confirmation before sending delete_thread and supports Cancel", async () => {
    const view = mountPage();
    const deleteBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Delete Old refactor thread"]');
    expect(deleteBtn).not.toBeNull();

    act(() => {
      deleteBtn?.click();
    });
    expect(mocked.command).not.toHaveBeenCalled();

    const confirmBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Confirm delete Old refactor thread"]');
    const cancelBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Cancel delete Old refactor thread"]');
    expect(confirmBtn).not.toBeNull();
    expect(cancelBtn).not.toBeNull();

    act(() => {
      cancelBtn?.click();
    });
    expect(mocked.command).not.toHaveBeenCalled();
    expect(view.container.querySelector('button[aria-label="Confirm delete Old refactor thread"]')).toBeNull();
    expect(view.container.querySelector('button[aria-label="Delete Old refactor thread"]')).not.toBeNull();

    view.unmount();
  });

  it("sends delete_thread on Confirm delete, invokes onDeleted, and clears confirmation on success", async () => {
    mocked.command.mockResolvedValue({ ok: true });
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

    expect(mocked.command).toHaveBeenCalledTimes(1);
    expect(mocked.command).toHaveBeenCalledWith({ type: "delete_thread", threadId: "t-1" });
    expect(onDeleted).toHaveBeenCalledWith("t-1");
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    expect(view.container.querySelector('button[aria-label="Confirm delete Old refactor thread"]')).toBeNull();

    view.unmount();
  });

  it("keeps the first row disabled while a second delete is started concurrently", async () => {
    let resolveFirst!: (v: { ok: boolean }) => void;
    let resolveSecond!: (v: { ok: boolean }) => void;
    mocked.command
      .mockImplementationOnce(() => new Promise((r) => { resolveFirst = r; }))
      .mockImplementationOnce(() => new Promise((r) => { resolveSecond = r; }));

    const view = mountPage();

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
    mocked.command.mockResolvedValue({ ok: false, error: { message: "Host refused delete" } });
    const view = mountPage();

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
    mocked.command.mockResolvedValue({ ok: true });
    const view = mountPage();

    const unarchiveBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Unarchive Legacy build fix"]');
    expect(unarchiveBtn).not.toBeNull();

    await act(async () => {
      unarchiveBtn?.click();
      await Promise.resolve();
    });

    expect(mocked.command).toHaveBeenCalledTimes(1);
    expect(mocked.command).toHaveBeenCalledWith({ type: "archive_thread", threadId: "t-2", archived: false });

    view.unmount();
  });
});
