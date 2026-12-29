// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { ClientFrame, CommandError, HostFrame, Project, VcsRef } from "@goat2/contracts-rs";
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

function makeRef(name: string, overrides: Partial<VcsRef> = {}): VcsRef {
  return {
    name,
    current: false,
    isDefault: false,
    isRemote: false,
    worktreePath: null,
    ...overrides,
  };
}

type DeleteRequest = Extract<ClientFrame, { type: "git_delete_branch" }>;

function connectRefsClient() {
  const sent: ClientFrame[] = [];
  const listeners: { frame?: (frame: HostFrame) => void; state?: (state: ConnectionState) => void } = {};
  const transport: Transport = {
    send(frame: ClientFrame) {
      sent.push(frame);
    },
    onFrame(cb: Parameters<Transport["onFrame"]>[0]) {
      listeners.frame = cb;
      return () => {
        delete listeners.frame;
      };
    },
    onState(cb: Parameters<Transport["onState"]>[0]) {
      listeners.state = cb;
      return () => {
        delete listeners.state;
      };
    },
    close() {},
  } as unknown as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  listeners.state?.("open");
  setGoat2RefsClient(client);

  async function reply(frame: HostFrame) {
    await act(async () => {
      listeners.frame?.(frame);
    });
    await flush();
  }

  return {
    sent,
    reply,
    refuseDelete(request: DeleteRequest | undefined, message: string) {
      if (!request) throw new Error("Missing git_delete_branch request");
      return reply({
        type: "command_result",
        reqId: request.reqId,
        ok: false,
        // Preserve the legacy precondition response without a reason.
        error: { code: "precondition", message, retryable: false } as unknown as CommandError,
      });
    },
    finishDelete(request: DeleteRequest | undefined, branch: string, forced: boolean, deletedSha: string) {
      if (!request) throw new Error("Missing git_delete_branch request");
      return reply({
        type: "command_result",
        reqId: request.reqId,
        ok: true,
        value: { gitDeleteBranch: { branch, forced, deletedSha } },
      });
    },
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
  for (const prefix of ["client", "offset"]) {
    Object.defineProperty(HTMLElement.prototype, `${prefix}Height`, {
      configurable: true,
      get() {
        return measureHeight(this);
      },
    });
    Object.defineProperty(HTMLElement.prototype, `${prefix}Width`, { configurable: true, value: 520 });
  }
  const rect = (height: number) => ({
    width: 520, height, top: 0, left: 0, right: 520, bottom: height, x: 0, y: 0, toJSON: () => ({}),
  });
  HTMLElement.prototype.getBoundingClientRect = function () {
    return rect(measureHeight(this));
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
            contentRect: rect(h),
            borderBoxSize: [{ blockSize: h, inlineSize: 520 }],
            contentBoxSize: [{ blockSize: h, inlineSize: 520 }],
            devicePixelContentBoxSize: [{ blockSize: h, inlineSize: 520 }],
          },
        ],
        this,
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

function pickerProps(branch: VcsRef, index = 0, currentBranch = "main") {
  return {
    branch,
    projectCwd: "/repo",
    branchCwd: "/repo",
    currentBranch,
    canWriteSourceControl: true,
    index,
    onClick: () => {},
  };
}

function openMenuByKeyboard(target: HTMLElement | null) {
  act(() => {
    target?.focus();
    target?.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true }));
  });
}

function clickControl(button: HTMLElement | null | undefined) {
  return act(async () => button?.click());
}

async function requestUnmergedDelete() {
  await clickControl(document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/unmerged"]'));
  await clickControl(document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/unmerged"]'));
}

function paletteOptions() {
  return [...document.body.querySelectorAll<HTMLElement>('[role="option"]')];
}

function chooseOption(text: string, options = paletteOptions()) {
  const option = options.find((el) => el.textContent?.includes(text));
  expect(option, text).toBeDefined();
  return clickControl(option);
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

  async function renderPicker(refs: VcsRef[], currentBranch: string, onDeleted?: () => void) {
    await act(async () => {
      root.render(
        <V1Boundary>
          <Combobox items={refs.map((r) => r.name)} open value={currentBranch}>
            <ComboboxPopup>
              {refs.map((branch, index) => (
                <BranchPickerDeletableItem
                  key={branch.name}
                  {...pickerProps(branch, index, currentBranch)}
                  {...(onDeleted && { onDeleted })}
                />
              ))}
            </ComboboxPopup>
          </Combobox>
        </V1Boundary>,
      );
    });
    await flush();
  }

  it("hides the ⋯ menu on current, default (main/master/isDefault), and remote refs; deletes merged branches with Undo restore via deletedSha", async () => {
    const h = connectRefsClient();
    const onDeleted = vi.fn();
    const toastAddSpy = vi.spyOn(toastManager, "add");

    const refs = [
      makeRef("feat/current", { current: true }),
      makeRef("main", { isDefault: true }),
      makeRef("master"),
      makeRef("origin/feat/remote", { isRemote: true }),
      makeRef("feat/merged"),
    ];

    await renderPicker(refs, "feat/current", onDeleted);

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
    await clickControl(trigger);
    const deleteItem = document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/merged"]');
    expect(deleteItem?.textContent).toContain("Delete branch");

    // Click "Delete branch" -> sends git_delete_branch(force: false).
    await clickControl(deleteItem);
    const deleteFrame = h.sent.find((f) => f.type === "git_delete_branch");
    expect(deleteFrame).toMatchObject({
      type: "git_delete_branch",
      cwd: "/repo",
      branch: "feat/merged",
      force: false,
      cwdOnlyIntent: "project",
    });
    await h.finishDelete(deleteFrame, "feat/merged", false, "deadbeef9876543210");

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
    const h = connectRefsClient();
    const onDeleted = vi.fn();

    await renderPicker([makeRef("feat/unmerged")], "main", onDeleted);

    // Open ⋯ -> Delete branch -> host refuses as unmerged (with count 3).
    await requestUnmergedDelete();
    const firstDelete = h.sent.find((f) => f.type === "git_delete_branch");
    expect(firstDelete).toMatchObject({ type: "git_delete_branch", branch: "feat/unmerged", force: false });
    await h.refuseDelete(firstDelete, "Branch 'feat/unmerged' has 3 unmerged commits and is not fully merged.");

    // Inline confirmation row appears with "3 unmerged commits", Cancel, and Force delete.
    const confirmRow = document.body.querySelector('[data-branch-delete-confirm="feat/unmerged"]');
    expect(confirmRow).not.toBeNull();
    expect(confirmRow?.textContent).toContain("3 unmerged commits");
    expect(confirmRow?.textContent).toContain("Cancel");
    expect(confirmRow?.textContent).toContain("Force delete");

    // Cancel dismisses inline row without calling force delete.
    await clickControl(document.body.querySelector<HTMLButtonElement>('[data-branch-delete-cancel="feat/unmerged"]'));
    expect(document.body.querySelector('[data-branch-delete-confirm="feat/unmerged"]')).toBeNull();
    expect(h.sent.filter((f) => f.type === "git_delete_branch")).toHaveLength(1);

    // Retry delete -> host refuses -> click Force delete -> calls git_delete_branch(force: true).
    await requestUnmergedDelete();
    const secondDelete = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    await h.refuseDelete(secondDelete, "Branch 'feat/unmerged' is not fully merged. Pass force: true to delete it anyway.");

    expect(document.body.querySelector('[data-branch-delete-confirm="feat/unmerged"]')?.textContent).toContain("Unmerged commits");
    await clickControl(document.body.querySelector<HTMLButtonElement>('[data-branch-delete-force="feat/unmerged"]'));
    const forceFrame = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    expect(forceFrame).toMatchObject({
      type: "git_delete_branch",
      cwd: "/repo",
      branch: "feat/unmerged",
      force: true,
    });
    await h.finishDelete(forceFrame, "feat/unmerged", true, "feedface12345678");
    expect(onDeleted).toHaveBeenCalledTimes(1);
  });

  it("exposes Delete branch… in Command Palette for eligible local branches with unmerged force confirm and Undo toast", async () => {
    const h = connectRefsClient();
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
    await h.reply({
      type: "command_result",
      reqId: listRefsFrame!.reqId,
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
      },
    });

    // Find and click "Delete branch…" submenu action.
    await chooseOption("Delete branch…");
    await flush();

    // Submenu lists ONLY feat/cleanup (never main or feat/active).
    const optionTexts = paletteOptions().map((el) => el.textContent ?? "");
    expect(optionTexts.some((text) => text.includes("feat/cleanup"))).toBe(true);
    expect(optionTexts.some((text) => text.includes("main"))).toBe(false);
    expect(optionTexts.some((text) => text.includes("feat/active"))).toBe(false);

    // Click feat/cleanup -> host refuses as unmerged -> Command Palette transitions to Force delete / Cancel confirmation!
    await chooseOption("feat/cleanup");
    const firstDelete = h.sent.find((f) => f.type === "git_delete_branch");
    expect(firstDelete).toMatchObject({ type: "git_delete_branch", branch: "feat/cleanup", force: false });
    await h.refuseDelete(firstDelete, "Branch 'feat/cleanup' is not fully merged. Pass force: true to delete it anyway.");

    const confirmOptions = paletteOptions();
    expect(confirmOptions.length).toBeGreaterThanOrEqual(2);
    // Cancel MUST be first (default focused) — never Force delete!
    expect(confirmOptions[0]?.textContent).toContain("Cancel");
    expect(confirmOptions[1]?.textContent).toContain("Force delete feat/cleanup");

    await chooseOption("Force delete feat/cleanup", confirmOptions);
    const forceDelete = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    expect(forceDelete).toMatchObject({ type: "git_delete_branch", branch: "feat/cleanup", force: true });
    await h.finishDelete(forceDelete, "feat/cleanup", true, "1234567890abcdef");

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
    const h = connectRefsClient();

    await renderPicker([makeRef("feat/focus-safe", { worktreePath: "/repo-wt" })], "main");

    const trigger = document.body.querySelector<HTMLButtonElement>('[data-branch-actions-trigger="feat/focus-safe"]');
    expect(trigger).not.toBeNull();

    // No micro-text classes (text-2xs / text-3xs) on row or worktree badge.
    expect(document.body.innerHTML).not.toContain("text-2xs");
    expect(document.body.innerHTML).not.toContain("text-3xs");

    // Shift+F10 on the trigger opens the ⋯ menu and moves focus to the menuitem.
    openMenuByKeyboard(trigger);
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
    await h.refuseDelete(req, "Branch 'feat/focus-safe' has 2 unmerged commits and is not fully merged.");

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
    const h = connectRefsClient();
    const ref = makeRef("feat/highlighted");
    let mounted = true;
    const renderPicker = () => (
      <V1Boundary>
        <div data-slot="combobox-popup">
          <input data-slot="combobox-input" aria-label="Search refs" />
          <Combobox items={[ref.name]} open value="main">
            {mounted ? (
              <BranchPickerDeletableItem
                {...pickerProps(ref)}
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

    openMenuByKeyboard(searchInput);
    const deleteAction = document.body.querySelector<HTMLButtonElement>('[data-branch-delete-action="feat/highlighted"]');
    expect(deleteAction).not.toBeNull();
    expect(document.activeElement).toBe(deleteAction);

    act(() => {
      deleteAction?.click();
    });
    const req = h.sent.find((f) => f.type === "git_delete_branch");
    expect(req).toBeDefined();
    await h.finishDelete(req, "feat/highlighted", false, "deadbeef1234567890");
    expect(document.activeElement).toBe(searchInput);
  });

  it("F-1: forwards remote threadId to list_refs when loading Command Palette Delete branch items", async () => {
    const h = connectRefsClient();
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
