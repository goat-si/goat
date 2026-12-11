// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { VcsRef } from "@goat2/contracts";
import type { ClientFrame, HostFrame, Project } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { openCommandPalette } from "../commandPaletteBus";
import { Combobox, ComboboxPopup } from "../components/ui/combobox";
import { toastManager } from "../components/ui/toast";
import { V1Boundary } from "../V1Boundary.tsx";
import { setGoat2HostProjects } from "../newThreadDraft";
import { setGoat2RefsClient } from "../state/vcs";
import { BranchPickerDeletableItem, useCommandPaletteDeleteBranchItem } from "./branchDelete";
import { clearPalettePortStateForTests } from "./palettePort";
import { V1CommandPalette, type V1CommandPaletteProps } from "./V1CommandPalette";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SAMPLE_PROJECT: Project = {
  id: "proj-1",
  title: "goat-app",
  workspaceRoot: "/repo",
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-11-28T00:00:00.000Z",
  updatedAt: "2026-11-28T00:00:00.000Z",
  deletedAt: null,
};

function makeRef(
  name: string,
  overrides: Partial<VcsRef> = {},
): VcsRef {
  return {
    name: name as VcsRef["name"],
    current: false,
    isDefault: false,
    isRemote: false,
    worktreePath: null,
    ...overrides,
  };
}

function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame: ClientFrame) {
      sent.push(frame);
    },
    onFrame(cb: Parameters<Transport["onFrame"]>[0]) {
      frameCb = cb;
      return () => {
        frameCb = null;
      };
    },
    onState(cb: Parameters<Transport["onState"]>[0]) {
      stateCb = cb;
      return () => {
        stateCb = null;
      };
    },
    close() {},
  } as unknown as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}

function setupJsdom(): void {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn(() => ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  const measureHeight = (el: Element) =>
    typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36;
  Object.defineProperty(HTMLElement.prototype, "clientHeight", {
    configurable: true,
    get() {
      return measureHeight(this);
    },
  });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 520 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
    configurable: true,
    get() {
      return measureHeight(this);
    },
  });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 520 });
  HTMLElement.prototype.getBoundingClientRect = function () {
    const h = measureHeight(this);
    return {
      width: 520,
      height: h,
      top: 0,
      left: 0,
      right: 520,
      bottom: h,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    } as DOMRect;
  };
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) {
      this.cb = cb;
    }
    observe(target: Element) {
      const h = measureHeight(target);
      this.cb(
        [
          {
            target,
            contentRect: { width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) },
            borderBoxSize: [{ blockSize: h, inlineSize: 520 }],
            contentBoxSize: [{ blockSize: h, inlineSize: 520 }],
            devicePixelContentBoxSize: [{ blockSize: h, inlineSize: 520 }],
          } as unknown as ResizeObserverEntry,
        ],
        this as unknown as ResizeObserver,
      );
    }
    unobserve() {}
    disconnect() {}
  };
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("Branch Delete UI (BranchPickerDeletableItem + Command Palette Delete branch)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    setupJsdom();
    clearPalettePortStateForTests();
    setGoat2HostProjects([SAMPLE_PROJECT], null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    setGoat2RefsClient(null);
    clearPalettePortStateForTests();
    vi.restoreAllMocks();
  });

  it("hides the ⋯ menu on current, default (main/master/isDefault), and remote refs; deletes merged branches with Undo restore via deletedSha", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);
    const onDeleted = vi.fn();
    const toastAddSpy = vi.spyOn(toastManager, "add");

    const refs = [
      makeRef("feat/current", { current: true }),
      makeRef("main", { isDefault: true }),
      makeRef("master"),
      makeRef("origin/feat/remote", { isRemote: true }),
      makeRef("feat/merged"),
    ];

    await act(async () => {
      root.render(
        <V1Boundary>
          <Combobox items={refs.map((r) => r.name)} open value="feat/current">
            <ComboboxPopup>
              {refs.map((branch, index) => (
                <BranchPickerDeletableItem
                  key={branch.name}
                  branch={branch}
                  projectCwd="/repo"
                  branchCwd="/repo"
                  currentBranch="feat/current"
                  canWriteSourceControl
                  index={index}
                  onClick={() => {}}
                  onDeleted={onDeleted}
                />
              ))}
            </ComboboxPopup>
          </Combobox>
        </V1Boundary>,
      );
    });
    await flush();

    // Never renders delete menu trigger on current, default, main, master, or remote branches.
    expect(document.body.querySelector('[data-branch-actions-trigger="feat/current"]')).toBeNull();
    expect(document.body.querySelector('[data-branch-actions-trigger="main"]')).toBeNull();
    expect(document.body.querySelector('[data-branch-actions-trigger="master"]')).toBeNull();
    expect(document.body.querySelector('[data-branch-actions-trigger="origin/feat/remote"]')).toBeNull();

    // Renders hover/focus ⋯ menu trigger (never a direct trash button) on eligible local branch.
    const trigger = document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/merged"]');
    expect(trigger).not.toBeNull();
    expect(document.body.querySelector('[data-branch-delete-action="feat/merged"]')).toBeNull();

    // Click ⋯ -> opens menu with "Delete branch".
    await act(async () => {
      trigger?.click();
    });
    const deleteItem = document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/merged"]');
    expect(deleteItem?.textContent).toContain("Delete branch");

    // Click "Delete branch" -> sends git_delete_branch(force: false).
    await act(async () => {
      deleteItem?.click();
    });
    const deleteFrame = h.sent.find((f) => f.type === "git_delete_branch");
    expect(deleteFrame).toMatchObject({
      type: "git_delete_branch",
      cwd: "/repo",
      branch: "feat/merged",
      force: false,
      cwdOnlyIntent: "project",
    });
    if (deleteFrame?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: deleteFrame.reqId,
          ok: true,
          value: {
            gitDeleteBranch: {
              branch: "feat/merged",
              forced: false,
              deletedSha: "deadbeef9876543210",
            },
          },
        });
      });
    }
    await flush();

    expect(onDeleted).toHaveBeenCalledTimes(1);
    const undoToastCall = toastAddSpy.mock.calls.find(
      (call) => typeof call[0]?.title === "string" && call[0].title.includes("Deleted branch feat/merged"),
    );
    expect(undoToastCall).toBeDefined();
    expect(undoToastCall?.[0]?.actionProps?.children).toBe("Undo");

    // Trigger Undo action -> sends git_create_branch with startPoint: deletedSha, checkout: false.
    await act(async () => {
      undoToastCall?.[0]?.actionProps?.onClick?.({} as never);
    });
    const restoreFrame = h.sent.find((f) => f.type === "git_create_branch");
    expect(restoreFrame).toMatchObject({
      type: "git_create_branch",
      cwd: "/repo",
      branch: "feat/merged",
      startPoint: "deadbeef9876543210",
      checkout: false,
      cwdOnlyIntent: "project",
    });
  });

  it("shows inline confirmation row for unmerged branches with Cancel and Force delete", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);
    const onDeleted = vi.fn();

    const ref = makeRef("feat/unmerged");
    await act(async () => {
      root.render(
        <V1Boundary>
          <Combobox items={[ref.name]} open value="main">
            <ComboboxPopup>
              <BranchPickerDeletableItem
                branch={ref}
                projectCwd="/repo"
                branchCwd="/repo"
                currentBranch="main"
                canWriteSourceControl
                index={0}
                onClick={() => {}}
                onDeleted={onDeleted}
              />
            </ComboboxPopup>
          </Combobox>
        </V1Boundary>,
      );
    });
    await flush();

    // Open ⋯ -> Delete branch -> host refuses as unmerged (with count 3).
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/unmerged"]')?.click();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/unmerged"]')?.click();
    });
    const firstDelete = h.sent.find((f) => f.type === "git_delete_branch");
    expect(firstDelete).toMatchObject({ type: "git_delete_branch", branch: "feat/unmerged", force: false });
    if (firstDelete?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: firstDelete.reqId,
          ok: false,
          error: {
            code: "precondition",
            message: "Branch 'feat/unmerged' has 3 unmerged commits and is not fully merged.",
            retryable: false,
          } as unknown as import("@goat2/contracts-rs").CommandError,
        });
      });
    }
    await flush();

    // Inline confirmation row appears with "3 unmerged commits", Cancel, and Force delete.
    const confirmRow = document.body.querySelector('[data-branch-delete-confirm="feat/unmerged"]');
    expect(confirmRow).not.toBeNull();
    expect(confirmRow?.textContent).toContain("3 unmerged commits");
    expect(confirmRow?.textContent).toContain("Cancel");
    expect(confirmRow?.textContent).toContain("Force delete");

    // Cancel dismisses inline row without calling force delete.
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-delete-cancel="feat/unmerged"]')?.click();
    });
    expect(document.body.querySelector('[data-branch-delete-confirm="feat/unmerged"]')).toBeNull();
    expect(h.sent.filter((f) => f.type === "git_delete_branch")).toHaveLength(1);

    // Retry delete -> host refuses -> click Force delete -> calls git_delete_branch(force: true).
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/unmerged"]')?.click();
    });
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/unmerged"]')?.click();
    });
    const secondDelete = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    if (secondDelete?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: secondDelete.reqId,
          ok: false,
          error: {
            code: "precondition",
            message: "Branch 'feat/unmerged' is not fully merged. Pass force: true to delete it anyway.",
            retryable: false,
          } as unknown as import("@goat2/contracts-rs").CommandError,
        });
      });
    }
    await flush();

    expect(document.body.querySelector('[data-branch-delete-confirm="feat/unmerged"]')?.textContent).toContain("Unmerged commits");
    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-delete-force="feat/unmerged"]')?.click();
    });
    const forceFrame = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    expect(forceFrame).toMatchObject({
      type: "git_delete_branch",
      cwd: "/repo",
      branch: "feat/unmerged",
      force: true,
    });
    if (forceFrame?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: forceFrame.reqId,
          ok: true,
          value: {
            gitDeleteBranch: {
              branch: "feat/unmerged",
              forced: true,
              deletedSha: "feedface12345678",
            },
          },
        });
      });
    }
    await flush();
    expect(onDeleted).toHaveBeenCalledTimes(1);
  });

  it("exposes Delete branch… in Command Palette for eligible local branches with unmerged force confirm and Undo toast", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);
    const toastAddSpy = vi.spyOn(toastManager, "add");

    const paletteProps: V1CommandPaletteProps = {
      browse: async () => ({ entries: [], root: "/repo" } as never),
      openProjectFolder: async () => ({ project: SAMPLE_PROJECT, created: false }),
      cards: () => ({}),
      openThread: () => {},
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      searcher: null,
      connected: true,
      bots: [],
      cwd: "/repo",
      activeThreadId: "t1",
    };

    await act(async () => {
      root.render(createElement(V1CommandPalette, paletteProps));
    });
    await act(async () => {
      openCommandPalette();
    });
    await flush();

    // Answer list_refs with current, default, and one eligible branch.
    const listRefsFrame = h.sent.find((f) => f.type === "list_refs");
    expect(listRefsFrame).toBeDefined();
    if (listRefsFrame?.type === "list_refs") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: listRefsFrame.reqId,
          ok: true,
          value: {
            listRefs: {
              isRepo: true,
              hasPrimaryRemote: true,
              nextCursor: null,
              totalCount: 3,
              refs: [
                makeRef("main", { isDefault: true }),
                makeRef("feat/active", { current: true }),
                makeRef("feat/cleanup"),
              ],
            },
          } as never,
        });
      });
    }
    await flush();

    // Find and click "Delete branch…" submenu action.
    const deleteBranchRow = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].find(
      (el) => el.textContent?.includes("Delete branch…"),
    );
    expect(deleteBranchRow).toBeDefined();
    await act(async () => {
      deleteBranchRow?.click();
    });
    await flush();

    // Submenu lists ONLY feat/cleanup (never main or feat/active).
    const optionTexts = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].map(
      (el) => el.textContent ?? "",
    );
    expect(optionTexts.some((text) => text.includes("feat/cleanup"))).toBe(true);
    expect(optionTexts.some((text) => text.includes("main"))).toBe(false);
    expect(optionTexts.some((text) => text.includes("feat/active"))).toBe(false);

    // Click feat/cleanup -> host refuses as unmerged -> Command Palette transitions to Force delete / Cancel confirmation!
    const cleanupOption = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].find(
      (el) => el.textContent?.includes("feat/cleanup"),
    );
    expect(cleanupOption).toBeDefined();
    await act(async () => {
      cleanupOption?.click();
    });
    const firstDelete = h.sent.find((f) => f.type === "git_delete_branch");
    expect(firstDelete).toMatchObject({ type: "git_delete_branch", branch: "feat/cleanup", force: false });
    if (firstDelete?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: firstDelete.reqId,
          ok: false,
          error: {
            code: "precondition",
            message: "Branch 'feat/cleanup' is not fully merged. Pass force: true to delete it anyway.",
            retryable: false,
          } as unknown as import("@goat2/contracts-rs").CommandError,
        });
      });
    }
    await flush();

    const confirmOptions = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(confirmOptions.length).toBeGreaterThanOrEqual(2);
    // Cancel MUST be first (default focused) — never Force delete!
    expect(confirmOptions[0]?.textContent).toContain("Cancel");
    expect(confirmOptions[1]?.textContent).toContain("Force delete feat/cleanup");

    const forceOption = confirmOptions.find(
      (el) => el.textContent?.includes("Force delete feat/cleanup"),
    );
    expect(forceOption).toBeDefined();
    await act(async () => {
      forceOption?.click();
    });
    const forceDelete = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    expect(forceDelete).toMatchObject({ type: "git_delete_branch", branch: "feat/cleanup", force: true });
    if (forceDelete?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: forceDelete.reqId,
          ok: true,
          value: {
            gitDeleteBranch: {
              branch: "feat/cleanup",
              forced: true,
              deletedSha: "1234567890abcdef",
            },
          },
        });
      });
    }
    await flush();

    expect(
      toastAddSpy.mock.calls.some(
        (call) =>
          typeof call[0]?.title === "string" &&
          call[0].title.includes("Deleted branch feat/cleanup") &&
          call[0].actionProps?.children === "Undo",
      ),
    ).toBe(true);
  });

  it("focuses Cancel on inline unmerged confirm, restores focus on dismiss, supports Shift+F10/Escape/outside-click on ⋯ menu, and avoids micro-text or border+shadow-md stacking", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const ref = makeRef("feat/focus-safe", { worktreePath: "/repo-wt" });
    await act(async () => {
      root.render(
        <V1Boundary>
          <Combobox items={[ref.name]} open value="main">
            <ComboboxPopup>
              <BranchPickerDeletableItem
                branch={ref}
                projectCwd="/repo"
                branchCwd="/repo"
                currentBranch="main"
                canWriteSourceControl
                index={0}
                onClick={() => {}}
              />
            </ComboboxPopup>
          </Combobox>
        </V1Boundary>,
      );
    });
    await flush();

    const trigger = document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/focus-safe"]');
    expect(trigger).not.toBeNull();

    // No micro-text classes (text-2xs / text-3xs) on row or worktree badge.
    expect(document.body.innerHTML).not.toContain("text-2xs");
    expect(document.body.innerHTML).not.toContain("text-3xs");

    // Shift+F10 on the trigger opens the ⋯ menu and moves focus to the menuitem.
    act(() => {
      trigger?.focus();
      trigger?.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true }));
    });
    const menu = document.body.querySelector<HTMLElement>('[data-branch-actions-menu="feat/focus-safe"]');
    expect(menu).not.toBeNull();
    // Menu must not stack border + shadow-md.
    expect(menu?.className).not.toContain("shadow-md");
    const deleteAction = document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/focus-safe"]');
    expect(document.activeElement).toBe(deleteAction);

    // Escape closes the ⋯ menu and reliably restores focus to the trigger button.
    act(() => {
      deleteAction?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(document.body.querySelector('[data-branch-actions-menu="feat/focus-safe"]')).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Outside click closes the ⋯ menu.
    act(() => {
      trigger?.click();
    });
    expect(document.body.querySelector('[data-branch-actions-menu="feat/focus-safe"]')).not.toBeNull();
    act(() => {
      document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(document.body.querySelector('[data-branch-actions-menu="feat/focus-safe"]')).toBeNull();

    // Entering inline unmerged confirm moves focus to Cancel (never Force delete or document.body).
    act(() => {
      trigger?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/focus-safe"]')?.click();
    });
    // While delete is in-flight, focus must return to the trigger instead of dropping to document.body.
    expect(document.activeElement).toBe(trigger);
    expect(document.activeElement).not.toBe(document.body);
    const req = h.sent.find((f) => f.type === "git_delete_branch");
    if (req?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: req.reqId,
          ok: false,
          error: {
            code: "precondition",
            message: "Branch 'feat/focus-safe' has 2 unmerged commits and is not fully merged.",
            retryable: false,
          } as unknown as import("@goat2/contracts-rs").CommandError,
        });
      });
    }
    await flush();

    const confirmRow = document.body.querySelector<HTMLElement>('[data-branch-delete-confirm="feat/focus-safe"]');
    expect(confirmRow).not.toBeNull();
    expect(confirmRow?.innerHTML).not.toContain("text-2xs");
    expect(confirmRow?.innerHTML).not.toContain("text-3xs");
    const cancelBtn = document.body.querySelector<HTMLButtonElement>('[data-branch-delete-cancel="feat/focus-safe"]');
    expect(cancelBtn).not.toBeNull();
    expect(document.activeElement).toBe(cancelBtn);
    expect(document.activeElement).not.toBe(document.body);

    // Cancelling inline confirm restores focus cleanly to the ⋯ trigger button.
    act(() => {
      cancelBtn?.click();
    });
    await flush();
    expect(document.body.querySelector('[data-branch-delete-confirm="feat/focus-safe"]')).toBeNull();
    const restoredTrigger = document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/focus-safe"]');
    expect(document.activeElement).toBe(restoredTrigger);
  });

  it("opens the ⋯ menu via Shift+F10 from the combobox search input and moves focus to search input after delete succeeds", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);
    const ref = makeRef("feat/highlighted");
    let mounted = true;
    const renderPicker = () => (
      <V1Boundary>
        <div data-slot="combobox-popup">
          <input data-slot="combobox-input" aria-label="Search refs" />
          <Combobox items={[ref.name]} open value="main">
            {mounted ? (
              <BranchPickerDeletableItem
                branch={ref}
                projectCwd="/repo"
                branchCwd="/repo"
                currentBranch="main"
                canWriteSourceControl
                index={0}
                onClick={() => {}}
                onDeleted={() => {
                  mounted = false;
                  root.render(renderPicker());
                }}
              />
            ) : null}
          </Combobox>
        </div>
      </V1Boundary>
    );

    await act(async () => {
      root.render(renderPicker());
    });
    await flush();

    const searchInput = document.body.querySelector<HTMLInputElement>('[data-slot="combobox-input"]');
    const comboboxItem = document.body.querySelector<HTMLElement>('[data-slot="combobox-item"]');
    expect(searchInput).not.toBeNull();
    expect(comboboxItem).not.toBeNull();
    // Base UI Combobox marks the highlighted row with data-highlighted while focus stays in the search input.
    comboboxItem?.setAttribute("data-highlighted", "");

    act(() => {
      searchInput?.focus();
      searchInput?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    const deleteAction = document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/highlighted"]');
    expect(deleteAction).not.toBeNull();
    expect(document.activeElement).toBe(deleteAction);

    act(() => {
      deleteAction?.click();
    });
    const req = h.sent.find((f) => f.type === "git_delete_branch");
    expect(req).toBeDefined();
    if (req?.type === "git_delete_branch") {
      await act(async () => {
        h.emit({
          type: "command_result",
          reqId: req.reqId,
          ok: true,
          value: {
            gitDeleteBranch: {
              branch: "feat/highlighted",
              forced: false,
              deletedSha: "deadbeef1234567890",
            },
          },
        });
      });
    }
    await flush();
    expect(document.activeElement).toBe(searchInput);
  });

  it("F-1: forwards remote threadId to list_refs when loading Command Palette Delete branch items", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);
    function Probe() {
      useCommandPaletteDeleteBranchItem({ open: true, cwd: "/srv/repo", threadId: "studio-node::thr_r1" } as unknown as Parameters<typeof useCommandPaletteDeleteBranchItem>[0]);
      return null;
    }
    await act(async () => {
      root.render(
        <V1Boundary>
          <Probe />
        </V1Boundary>,
      );
    });
    await flush();
    const listReq = h.sent.find((f) => f.type === "list_refs");
    expect(listReq).toMatchObject({
      type: "list_refs",
      cwd: "/srv/repo",
      threadId: "studio-node::thr_r1",
      refKind: "local",
    });
  });
});
