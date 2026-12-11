// GOAT 2 seam: safe local Git branch deletion with hover/focus `⋯` menu, inline unmerged
// confirmation (`N unmerged commits · Cancel / Force delete`), Command Palette submenu,
// and Undo toast restoring the branch at `deletedSha`.
import {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentProps,
  type KeyboardEvent,
  type SyntheticEvent,
} from "react";
import type { VcsRef } from "@goat2/contracts";
import {
  ADDON_ICON_CLASS,
  ITEM_ICON_CLASS,
  type CommandPaletteActionItem,
  type CommandPaletteGroup,
  type CommandPaletteSubmenuItem,
  type CommandPaletteView,
} from "../../../components/CommandPalette.logic";
import { BranchPickerRefItem } from "../../../components/BranchPicker";
import { EllipsisIcon, GitBranchIcon, TrashIcon, XIcon } from "../../../components/solar";
import { ComboboxItem } from "../../../components/ui/combobox";
import { MiddleTruncate } from "../../../components/ui/middle-truncate";
import { stackedThreadToast, toastManager } from "../../../components/ui/toast";
import { cn } from "../../../lib/utils";
import { useWebT, webT } from "../../../../i18n/index.ts";
import {
  createGoat2Branch,
  deleteGoat2Branch,
  formatUnmergedDeletePrompt,
  goat2RefsRevision,
  isBranchEligibleForDelete,
  listGoat2Refs,
  parseUnmergedBranchError,
  resolveGoat2VcsClient,
  subscribeGoat2Refs,
} from "../../state/vcsOps.ts";
import { GOAT2_SCRATCH_ROOT } from "../newThreadDraft.ts";
import { usePalettePort } from "./palettePort.ts";

export interface ShowBranchDeletedUndoToastInput {
  readonly cwd: string;
  readonly branch: string;
  readonly deletedSha: string;
  readonly threadId?: string | null | undefined;
  readonly cwdOnlyIntent?: "local_draft" | "project" | undefined;
  readonly onRestored?: (() => void) | undefined;
}

/** Shows a toast with an Undo action that recreates the deleted branch at `deletedSha`. */
export function showBranchDeletedUndoToast({
  cwd,
  branch,
  deletedSha,
  threadId,
  cwdOnlyIntent = "project",
  onRestored,
}: ShowBranchDeletedUndoToastInput): void {
  const shortSha = deletedSha.slice(0, 7);
  const toastId = toastManager.add({
    type: "success",
    title: webT("branchDelete.deletedTitle", { branch }),
    description: shortSha ? webT("branchDelete.commitShort", { sha: shortSha }) : undefined,
    timeout: 8000,
    actionProps: {
      children: webT("branchDelete.undo"),
      onClick: () => {
        toastManager.close(toastId);
        void createGoat2Branch({
          cwd,
          branch,
          startPoint: deletedSha,
          checkout: false,
          ...(threadId ? { threadId } : { cwdOnlyIntent }),
        }).then(
          () => {
            onRestored?.();
            toastManager.add({
              type: "success",
              title: webT("branchDelete.restoredTitle", { branch }),
              description: shortSha ? webT("branchDelete.recreatedAt", { sha: shortSha }) : undefined,
            });
          },
          (error: unknown) => {
            toastManager.add(
              stackedThreadToast({
                type: "error",
                title: webT("branchDelete.restoreFailedTitle", { branch }),
                description: error instanceof Error ? error.message : webT("branchDelete.genericError"),
              }),
            );
          },
        );
      },
    },
  });
}

function stopEvent(event: SyntheticEvent): void {
  event.preventDefault();
  event.stopPropagation();
}

export interface BranchPickerDeletableItemProps {
  readonly branch: VcsRef;
  readonly projectCwd: string | null;
  readonly branchCwd: string | null;
  readonly currentBranch: string | null;
  readonly threadId?: string | null | undefined;
  readonly cwdOnlyIntent?: "local_draft" | "project" | undefined;
  readonly canWriteSourceControl: boolean;
  readonly index: number;
  readonly value?: string | undefined;
  readonly disabled?: boolean | undefined;
  readonly onClick: ComponentProps<typeof ComboboxItem>["onClick"];
  readonly onContextMenu?: ComponentProps<typeof ComboboxItem>["onContextMenu"];
  readonly onDeleted?: (() => void) | undefined;
}

export function BranchPickerDeletableItem({
  branch: refName,
  projectCwd,
  branchCwd,
  currentBranch,
  threadId,
  cwdOnlyIntent = "project",
  canWriteSourceControl,
  index,
  value,
  disabled,
  onClick,
  onContextMenu,
  onDeleted,
}: BranchPickerDeletableItemProps) {
  const t = useWebT();
  const [menuOpen, setMenuOpen] = useState(false);
  const [unmergedPrompt, setUnmergedPrompt] = useState<{
    readonly unmergedCount: number | null;
  } | null>(null);
  const [deleting, setDeleting] = useState(false);
  const rowRef = useRef<HTMLDivElement | null>(null);
  const menuContainerRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const deleteActionRef = useRef<HTMLButtonElement | null>(null);
  const cancelButtonRef = useRef<HTMLButtonElement | null>(null);
  const restoreTriggerFocusRef = useRef(false);

  const canDelete =
    canWriteSourceControl &&
    branchCwd !== null &&
    isBranchEligibleForDelete(refName, currentBranch);

  // ratchet-allow react-effect-hooks -- manages popup Shift+F10/ContextMenu opening, focus entry, Escape dismissal, and outside-click dismissal for the branch actions menu
  useEffect(() => {
    if (!canDelete) return;
    if (!menuOpen) {
      const popup = rowRef.current?.closest('[data-slot="combobox-popup"]');
      if (!popup) return;
      const handlePopupKeyDown = (event: Event) => {
        if (!(event instanceof globalThis.KeyboardEvent) || deleting) return;
        const isContextShortcut =
          (event.shiftKey && event.key === "F10") || event.key === "ContextMenu";
        if (!isContextShortcut) return;
        const row = rowRef.current;
        if (!row) return;
        const isHighlighted =
          row.querySelector('[data-slot="combobox-item"][data-highlighted], [data-highlighted]') !==
            null ||
          (document.activeElement instanceof Node && row.contains(document.activeElement));
        if (!isHighlighted) return;
        event.preventDefault();
        event.stopPropagation();
        setMenuOpen(true);
      };
      popup.addEventListener("keydown", handlePopupKeyDown, true);
      return () => {
        popup.removeEventListener("keydown", handlePopupKeyDown, true);
      };
    }
    deleteActionRef.current?.focus();
    const handleOutsidePointer = (event: MouseEvent | PointerEvent) => {
      const target = event.target;
      if (target instanceof Node && menuContainerRef.current?.contains(target)) return;
      setMenuOpen(false);
    };
    const handleDocumentKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      restoreTriggerFocusRef.current = true;
      setMenuOpen(false);
    };
    document.addEventListener("pointerdown", handleOutsidePointer, true);
    document.addEventListener("mousedown", handleOutsidePointer, true);
    document.addEventListener("keydown", handleDocumentKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", handleOutsidePointer, true);
      document.removeEventListener("mousedown", handleOutsidePointer, true);
      document.removeEventListener("keydown", handleDocumentKeyDown, true);
    };
  }, [canDelete, menuOpen, deleting]);

  // ratchet-allow react-effect-hooks -- focuses Cancel on inline unmerged confirm and restores focus to the trigger on cancel or menu close
  useEffect(() => {
    if (!canDelete) return;
    if (unmergedPrompt !== null) {
      restoreTriggerFocusRef.current = false;
      cancelButtonRef.current?.focus();
      return;
    }
    if (!menuOpen && restoreTriggerFocusRef.current) {
      restoreTriggerFocusRef.current = false;
      triggerRef.current?.focus();
    }
  }, [canDelete, unmergedPrompt, menuOpen]);

  if (!canDelete) {
    return (
      <BranchPickerRefItem
        branch={refName}
        projectCwd={projectCwd}
        index={index}
        {...(value !== undefined ? { value } : {})}
        {...(disabled !== undefined ? { disabled } : {})}
        onClick={onClick}
        {...(onContextMenu !== undefined ? { onContextMenu } : {})}
      />
    );
  }

  const itemValue = refName.name;
  const hasSecondaryWorktree =
    refName.worktreePath && projectCwd && refName.worktreePath !== projectCwd;
  const badge = hasSecondaryWorktree ? t("branchDelete.worktreeBadge") : null;

  const dismissUnmergedConfirm = () => {
    restoreTriggerFocusRef.current = true;
    setUnmergedPrompt(null);
  };

  const handleRowKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (((event.shiftKey && event.key === "F10") || event.key === "ContextMenu") && !deleting) {
      stopEvent(event);
      setMenuOpen(true);
    }
  };

  const executeDelete = (force: boolean) => {
    if (deleting) return;
    const searchInput =
      rowRef.current
        ?.closest('[data-slot="combobox-popup"]')
        ?.querySelector<HTMLElement>('[data-slot="combobox-input"], input, [role="combobox"]') ??
      null;
    setDeleting(true);
    restoreTriggerFocusRef.current = true;
    setMenuOpen(false);
    void deleteGoat2Branch({
      cwd: branchCwd,
      branch: itemValue,
      force,
      ...(threadId ? { threadId } : { cwdOnlyIntent }),
    })
      .then((deleted) => {
        restoreTriggerFocusRef.current = false;
        setUnmergedPrompt(null);
        if (searchInput && searchInput.isConnected) {
          searchInput.focus();
        }
        onDeleted?.();
        showBranchDeletedUndoToast({
          cwd: branchCwd,
          branch: deleted.branch,
          deletedSha: deleted.deletedSha,
          threadId,
          cwdOnlyIntent,
          ...(onDeleted ? { onRestored: onDeleted } : {}),
        });
      })
      .catch((error: unknown) => {
        if (!force) {
          const parsed = parseUnmergedBranchError(error);
          if (parsed.isUnmerged) {
            setUnmergedPrompt({ unmergedCount: parsed.unmergedCount });
            return;
          }
        }
        restoreTriggerFocusRef.current = true;
        setUnmergedPrompt(null);
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: t("branchDelete.deleteFailedTitle", { branch: itemValue }),
            description: error instanceof Error ? error.message : t("branchDelete.genericError"),
          }),
        );
      })
      .finally(() => {
        setDeleting(false);
      });
  };

  if (unmergedPrompt !== null) {
    return (
      <div
        ref={rowRef}
        data-branch-delete-confirm={itemValue}
        onPointerDown={stopEvent}
        onMouseDown={stopEvent}
        onClick={stopEvent}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            stopEvent(event);
            dismissUnmergedConfirm();
          }
        }}
        className="mx-1 my-0.5 flex flex-col gap-1 rounded-md border border-border/70 bg-muted/50 px-2 py-1.5 text-xs"
      >
        <div className="flex items-center justify-between gap-2">
          <MiddleTruncate value={itemValue} className="min-w-0 flex-1 font-medium text-foreground" />
        </div>
        <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
          <span>{formatUnmergedDeletePrompt(unmergedPrompt.unmergedCount)}</span>
          <span aria-hidden="true">·</span>
          <button
            ref={cancelButtonRef}
            type="button"
            data-branch-delete-cancel={itemValue}
            disabled={deleting}
            onPointerDown={stopEvent}
            onMouseDown={stopEvent}
            onClick={(event) => {
              stopEvent(event);
              dismissUnmergedConfirm();
            }}
            className="cursor-pointer rounded px-1 py-0.5 font-medium text-foreground hover:bg-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            {t("branchDelete.cancel")}
          </button>
          <span aria-hidden="true">/</span>
          <button
            type="button"
            data-branch-delete-force={itemValue}
            disabled={deleting}
            onPointerDown={stopEvent}
            onMouseDown={stopEvent}
            onClick={(event) => {
              stopEvent(event);
              executeDelete(true);
            }}
            className="cursor-pointer rounded px-1 py-0.5 font-medium text-destructive hover:bg-destructive/10 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            {t("branchDelete.forceDelete")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div
      ref={rowRef}
      className="group/branch-row relative flex w-full items-center"
      onKeyDown={handleRowKeyDown}
    >
      <ComboboxItem
        disabled={disabled}
        hideIndicator
        key={itemValue}
        index={index}
        value={value ?? itemValue}
        onClick={onClick}
        onContextMenu={onContextMenu}
        className="w-full pe-7"
      >
        <div className="flex w-full min-w-0 items-center justify-between gap-2">
          <MiddleTruncate value={itemValue} className="flex-1" />
          {badge ? (
            <span className="shrink-0 text-xs text-muted-foreground/60 dark:text-muted-foreground/75">
              {badge}
            </span>
          ) : null}
        </div>
      </ComboboxItem>

      <div
        ref={menuContainerRef}
        className="absolute right-1.5 top-1/2 -translate-y-1/2"
        onPointerDown={stopEvent}
        onMouseDown={stopEvent}
        onClick={stopEvent}
      >
        <button
          ref={triggerRef}
          type="button"
          data-branch-actions-trigger={itemValue}
          aria-label={t("branchDelete.actionsAria", { branch: itemValue })}
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          aria-disabled={deleting || undefined}
          onPointerDown={stopEvent}
          onMouseDown={stopEvent}
          onClick={(event) => {
            stopEvent(event);
            if (deleting) return;
            setMenuOpen((prev) => {
              if (prev) restoreTriggerFocusRef.current = true;
              return !prev;
            });
          }}
          className={cn(
            "inline-flex size-5 cursor-pointer items-center justify-center rounded text-muted-foreground transition-opacity hover:bg-accent hover:text-foreground focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring",
            menuOpen
              ? "opacity-100 bg-accent text-foreground"
              : "opacity-0 group-hover/branch-row:opacity-100 group-focus-within/branch-row:opacity-100",
          )}
        >
          <EllipsisIcon aria-hidden className="size-3.5" />
        </button>

        {menuOpen ? (
          <div
            role="menu"
            data-branch-actions-menu={itemValue}
            aria-label={t("branchDelete.menuAria", { branch: itemValue })}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                stopEvent(event);
                restoreTriggerFocusRef.current = true;
                setMenuOpen(false);
              }
            }}
            className="absolute right-0 top-full z-20 mt-1 min-w-32 rounded-md bg-popover p-1 ring-1 ring-border"
          >
            <button
              ref={deleteActionRef}
              type="button"
              role="menuitem"
              data-branch-delete-action={itemValue}
              disabled={deleting}
              onPointerDown={stopEvent}
              onMouseDown={stopEvent}
              onClick={(event) => {
                stopEvent(event);
                executeDelete(false);
              }}
              className="flex w-full cursor-pointer items-center gap-1.5 rounded-sm px-2 py-1 text-left text-xs text-destructive hover:bg-destructive/10 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <TrashIcon aria-hidden className="size-3.5 shrink-0" />
              <span>{t("branchDelete.deleteBranch")}</span>
            </button>
          </div>
        ) : null}
      </div>
    </div>
  );
}

export const DELETE_BRANCH_GROUP_VALUE = "git-delete-branch";

export interface UseCommandPaletteDeleteBranchItemInput {
  readonly open: boolean;
  readonly cwd: string | null;
  readonly threadId?: string | null | undefined;
  readonly isInDeleteBranchSubmenu: boolean;
  readonly onClose: () => void;
  readonly onEnterDeleteBranchSubmenu: (view: CommandPaletteView) => void;
}

/** Command Palette `"Delete branch…"` submenu with safe delete, unmerged force confirm, and Undo toast. */
export function useCommandPaletteDeleteBranchItem({
  open,
  cwd,
  threadId,
  isInDeleteBranchSubmenu,
  onClose,
  onEnterDeleteBranchSubmenu,
}: UseCommandPaletteDeleteBranchItemInput): CommandPaletteSubmenuItem | null {
  const t = useWebT();
  const palettePort = usePalettePort();
  const refsRev = useSyncExternalStore(subscribeGoat2Refs, goat2RefsRevision, () => 0);
  const [refsState, setRefsState] = useState<{
    readonly scope: string | null;
    readonly refs: ReadonlyArray<VcsRef>;
  }>({ scope: null, refs: [] });
  const [pendingForce, setPendingForce] = useState<{
    readonly branch: string;
    readonly unmergedCount: number | null;
  } | null>(null);
  const resolvedCwd = cwd && cwd !== GOAT2_SCRATCH_ROOT ? cwd : (palettePort?.cwd ?? null);
  const effectiveCwd = resolvedCwd && resolvedCwd !== GOAT2_SCRATCH_ROOT ? resolvedCwd : null;
  const effectiveThreadId = threadId ?? palettePort?.activeThreadId ?? null;
  const effectiveScope = effectiveCwd ? `${effectiveThreadId ?? ""}\u0000${effectiveCwd}` : null;

  // ratchet-allow react-effect-hooks -- loads local Git branches while Command Palette is open for the Delete branch submenu
  useEffect(() => {
    if (!open || !effectiveCwd || !effectiveScope) {
      setPendingForce(null);
      return;
    }
    if (resolveGoat2VcsClient() === null) {
      setRefsState({ scope: effectiveScope, refs: [] });
      return;
    }
    let cancelled = false;
    void listGoat2Refs({
      cwd: effectiveCwd,
      ...(effectiveThreadId ? { threadId: effectiveThreadId } : {}),
      refKind: "local",
      limit: 100,
    })
      .then((result) => {
        if (!cancelled) {
          setRefsState({ scope: effectiveScope, refs: result.refs });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setRefsState({ scope: effectiveScope, refs: [] });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, effectiveCwd, effectiveThreadId, effectiveScope, refsRev]);

  const activeRefs = refsState.scope === effectiveScope ? refsState.refs : [];
  const currentBranch = activeRefs.find((branch) => branch.current)?.name ?? null;
  const eligibleRefs = activeRefs.filter((ref) => isBranchEligibleForDelete(ref, currentBranch));

  if (!effectiveCwd || eligibleRefs.length === 0) {
    return null;
  }

  const addonIcon = <GitBranchIcon className={ADDON_ICON_CLASS} />;

  const buildForceConfirmGroups = (
    branch: string,
    unmergedCount: number | null,
  ): CommandPaletteGroup[] => {
    const prompt = formatUnmergedDeletePrompt(unmergedCount);
    const forceItem: CommandPaletteActionItem = {
      kind: "action",
      value: `git-delete-branch-force:${branch}`,
      searchTerms: ["force delete", "delete anyway", branch],
      title: t("branchDelete.forceDeleteBranch", { branch }),
      description: `${prompt} · ${t("branchDelete.forceDelete")}`,
      icon: <TrashIcon className={ITEM_ICON_CLASS} />,
      keepOpen: true,
      run: async () => {
        try {
          const deleted = await deleteGoat2Branch({
            cwd: effectiveCwd,
            branch,
            force: true,
            ...(effectiveThreadId ? { threadId: effectiveThreadId } : { cwdOnlyIntent: "project" as const }),
          });
          setPendingForce(null);
          onClose();
          showBranchDeletedUndoToast({
            cwd: effectiveCwd,
            branch: deleted.branch,
            deletedSha: deleted.deletedSha,
            threadId: effectiveThreadId,
          });
        } catch (error: unknown) {
          setPendingForce(null);
          toastManager.add(
            stackedThreadToast({
              type: "error",
              title: t("branchDelete.deleteFailedTitle", { branch }),
              description: error instanceof Error ? error.message : t("branchDelete.genericError"),
            }),
          );
        }
      },
    };
    const cancelItem: CommandPaletteActionItem = {
      kind: "action",
      value: `git-delete-branch-cancel:${branch}`,
      searchTerms: ["cancel", "keep", branch],
      title: t("branchDelete.cancel"),
      description: t("branchDelete.keepBranch", { branch }),
      icon: <XIcon className={ITEM_ICON_CLASS} />,
      keepOpen: true,
      run: async () => {
        setPendingForce(null);
      },
    };
    return [
      {
        value: DELETE_BRANCH_GROUP_VALUE,
        label: t("branchDelete.deleteBranch"),
        note: t("branchDelete.unmergedConfirmHeader", { prompt }),
        items: [cancelItem, forceItem],
      },
    ];
  };

  const groups: CommandPaletteGroup[] =
    pendingForce !== null
      ? buildForceConfirmGroups(pendingForce.branch, pendingForce.unmergedCount)
      : [
          {
            value: DELETE_BRANCH_GROUP_VALUE,
            label: t("branchDelete.deleteBranch"),
            items: eligibleRefs.map(
              (ref): CommandPaletteActionItem => ({
                kind: "action",
                value: `git-delete-branch:${ref.name}`,
                searchTerms: [ref.name, "delete branch", "git delete branch"],
                title: ref.name,
                description: t("branchDelete.deleteBranch"),
                icon: <GitBranchIcon className={ITEM_ICON_CLASS} />,
                keepOpen: true,
                run: async () => {
                  try {
                    const deleted = await deleteGoat2Branch({
                      cwd: effectiveCwd,
                      branch: ref.name,
                      force: false,
                      ...(effectiveThreadId ? { threadId: effectiveThreadId } : { cwdOnlyIntent: "project" as const }),
                    });
                    setPendingForce(null);
                    onClose();
                    showBranchDeletedUndoToast({
                      cwd: effectiveCwd,
                      branch: deleted.branch,
                      deletedSha: deleted.deletedSha,
                      threadId: effectiveThreadId,
                    });
                  } catch (error: unknown) {
                    const parsed = parseUnmergedBranchError(error);
                    if (parsed.isUnmerged) {
                      setPendingForce({
                        branch: ref.name,
                        unmergedCount: parsed.unmergedCount,
                      });
                      if (!isInDeleteBranchSubmenu) {
                        onEnterDeleteBranchSubmenu({
                          addonIcon,
                          groups: buildForceConfirmGroups(ref.name, parsed.unmergedCount),
                        });
                      }
                      return;
                    }
                    toastManager.add(
                      stackedThreadToast({
                        type: "error",
                        title: t("branchDelete.deleteFailedTitle", { branch: ref.name }),
                        description:
                          error instanceof Error ? error.message : t("branchDelete.genericError"),
                      }),
                    );
                  }
                },
              }),
            ),
          },
        ];

  return {
    kind: "submenu",
    value: "action:git-delete-branch",
    searchTerms: ["delete branch", "git delete branch", "remove branch", "prune branch", "GitDeleteBranch"],
    title: t("branchDelete.deleteBranchEllipsis"),
    icon: <GitBranchIcon className={ITEM_ICON_CLASS} />,
    addonIcon,
    groups,
  };
}
